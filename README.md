<picture>
  <source media="(prefers-color-scheme: dark)" srcset="src/tools/mest/media/hero-dark.svg">
  <img src="src/tools/mest/media/hero-light.svg" alt="The same program drawn in tiles of 1 KB: 155 tiles built with Rust, 97 tiles built with Mest.">
</picture>

# Mest

Mest is an open-source programming language, made as a fork of the [Rust](https://www.rust-lang.org) compiler. It uses the same code and packages as Rust and builds smaller programs. Those that handle a lot of small data also run faster and need less memory. The compiler also warns about wasted memory, and small programs need no `fn main`.

There is a [website](https://meslanaa.github.io/mest/) ([Türkçe](https://meslanaa.github.io/mest/tr/)), a [guide](src/tools/mest/GUIDE.md) and a [download page](https://github.com/Meslanaa/mest/releases/latest). If you want to publish your own version, read [FORKING.md](FORKING.md).

## Install

On 64-bit Windows, download [mest-init.exe](https://github.com/Meslanaa/mest/releases/latest/download/mest-init.exe), open it and press Enter. It installs Mest into your user folder and adds it to your path. If the C++ build tools are missing, which Rust needs too, it offers to open Microsoft's installer for them. Run it again to update.

The file is not signed yet, so Windows may show a warning. To go on, choose "More info", then "Run anyway". Or use PowerShell instead:

```powershell
irm https://meslanaa.github.io/mest/install.ps1 | iex
```

Then open a new terminal:

```sh
mest new hello
cd hello
mest run
```

You can also unpack the [zip](https://github.com/Meslanaa/mest/releases/latest) anywhere and add its `bin` folder to your path.

## Smaller programs

Release builds use a standard library without the backtrace printer, and the program is optimized together with it. The packages are built side by side, as in Rust, so large projects don't have to wait for one long final step. Rust has an even smaller library mode, but it made sorting six times slower in our test, so Mest keeps the fast versions.

## The short form

If your main file is called `main.mest`, you can leave out `fn main` and the usual imports, and use `?` anywhere. This program prints the ten most common words in the files you give it:

```rust
let mut counts = HashMap::new();

for file in args() {
    for line in read_lines(file)? {
        for word in line?.split_whitespace() {
            *counts.entry(word.to_string()).or_insert(0) += 1;
        }
    }
}

let mut words: Vec<_> = counts.into_iter().collect();
words.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

for (word, count) in words.iter().take(10) {
    println!("{count:>6} {word}");
}
```

It reads one line at a time, so memory use depends on how many different words there are and not on the file size. You can run it without a project: `mest run words.mest notes.txt`. Your `.rs` files are ordinary Rust.

## Less memory and processor time

Rust asks Windows for every piece of memory. Mest has its own allocator, made for the way Rust programs use memory:

- Rust knows the size of a block when it frees it, so small blocks need no extra bytes next to them.
- Every thread has its own supply of blocks and rarely waits for another thread.
- A long list grows in place. It is not copied to a new buffer each time it is full.

Your code stays the same. `std::alloc::System` is still the Windows heap, and `#[global_allocator]` works as in Rust.

`mest profile` runs your program and shows its processor time, memory, disk use and, on newer computers, energy. `mest compare` builds the same project with Rust and with Mest and measures both.

## Memory warnings

The compiler tells you when a list is built only to be counted, and when an array is big enough to crash the program.

```text
warning: this builds a whole `Vec` only to get one number from it
 --> main.mest:2:12
  |
2 | let long = words.filter(|w| w.len() > 3).collect::<Vec<_>>().len();
  |            -------------------------------------------------^^^^^^
  |            |
  |            every item is stored in memory here
  |
  = help: use `count()` on the iterator itself, without `collect`
```

`mest report` adds unused code, unused packages, files that could be read line by line, and the size of your build folder. `mest clean` empties that folder.

## Working with AI agents

AI agents don't know Mest yet. Tell yours to run `mest guide` first. It prints what differs from Rust and how to use it.

## Mest and Rust

We built the same source with official Rust 1.101.0 and with Mest 0.4.0, using the default release settings of each, on Windows 11 with 12 cores and 32 GB of memory. The programs printed the same results in every test.

| | Rust | Mest |
|---|---:|---:|
| Size of a small program, word counter | 155 KB | **97 KB** |
| Size of a real project, ripgrep 14.1 | 4.73 MB | **3.94 MB** |
| Counting words, 18 MB of text | 133 ms | 137 ms |
| Text formatting and parsing, 5 million lines | 1.52 s | **1.35 s** |
| Many small pieces of data, documents like parsed JSON files | 0.91 s | **0.46 s** |
| Sorting, 20 million numbers, 2 million strings | 1.72 s | **1.46 s** |
| Large data, 2 GB list and a map with 10 million inserts | 2.29 s | **1.66 s** |
| Threads, 1000 at once, 2 million messages | **217 ms** | 317 ms |
| Typical frame of a game loop, 60 frames per second, 600 MB world | 2.48 ms | **1.36 ms** |
| Slow frame of a game loop, one in a hundred is slower | 6.12 ms | 3.95 ms |
| Searching source code, ripgrep, Rust's compiler and library | 572 ms | 568 ms |
| Peak memory, counting words | 42 MB | **26 MB** |
| Peak memory, small pieces of data | 65 MB | **51 MB** |
| Peak memory, searching source code | **13 MB** | 16 MB |
| Peak memory, large data test | 2153 MB | **2005 MB** |
| Peak memory, game loop | 670 MB | 665 MB |
| Building a small program, word counter | **1.02 s** | 2.57 s |
| Building a real project, ripgrep, all packages | **16 s** | 23 s |

A result in bold is better by more than 4%. Smaller differences are within normal variation. The slow frame of the game loop changes by more than 10% from run to run, so neither result is in bold.

Building still takes longer with Mest. ripgrep needs 30 to 40% more time than with Rust, where Mest 0.2.0 needed more than four times as long. Small programs take two to five times as long, up to seven seconds in our tests. The [guide](src/tools/mest/GUIDE.md) shows how to use Rust's own settings, which build faster and give a bigger program.

Part of the size difference comes from settings you can also turn on in Rust, and in ripgrep they account for most of it. The speed and memory come from Mest's own allocator. When many threads do nothing but send tiny messages through one channel, Mest is slower than Rust.

The website shows [how each version did](https://meslanaa.github.io/mest/#versions). To repeat the measurements, use [`src/tools/mest/bench/run.py`](src/tools/mest/bench/run.py).

| | Rust | Mest |
|---|---|---|
| Language, standard library, crates.io | Yes | The same |
| Main file without `fn main` | No | `main.mest` |
| Run a single file without a project | Experimental | `mest run file.mest` |
| Memory warnings in the compiler | No | Yes |
| Backtrace in release builds | Yes | With `MEST_STD=full`; debug builds always |
| Platforms | Nearly all | 64-bit Windows for now |
| rustfmt, Clippy, editor support | Yes | Not included. They work on your `.rs` files |

All 6,509 tests of Rust's core, alloc and std pass with the small library. Of 22,095 compiler tests, 22,094 pass, and the last one also fails with official Rust on the same computer. Of the 4,071 Cargo tests that ran, 3,958 pass. 5 fail because Mest has different default settings, and the rest come from the test computer (Turkish Windows messages, no permission for symlinks) or from parts that Mest leaves out. ripgrep's own 406 tests pass.

## Build it yourself

You need Python 3, CMake, Ninja, Git, the C++ build tools and about 25 GB of space. It takes half an hour or more.

```powershell
git clone --depth 1 https://github.com/Meslanaa/mest
cd mest
powershell -ExecutionPolicy Bypass -File src\tools\mest\package.ps1
```

The result is in `build\mest`. To see what Mest changes, look at the [`mest` command](src/tools/mest), the [memory warnings](compiler/rustc_lint/src/mest_memory.rs), the [short form](compiler/rustc_parse/src/parser/mest.rs) and the release defaults in [its Cargo](https://github.com/Meslanaa/mest-cargo).

## Forking and license

Mest has the same licenses as Rust: [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), whichever you prefer. You can change it, publish it and sell it. Keep the license files, and give a changed compiler its own name. [FORKING.md](FORKING.md) has the details.

Mest is an independent project. It is not made or endorsed by the Rust Project or the Rust Foundation. Nearly all of the code here was written by the [Rust contributors](https://thanks.rust-lang.org).
