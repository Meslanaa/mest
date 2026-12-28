# Mest guide (for AI agents and developers)

Mest 0.4.0 is a fork of Rust 1.101.0. The language, the standard library API and
crates.io packages are the same as in Rust 1.101.0. Every `.rs` file is ordinary
Rust. The only addition to the language is the short form of the main file below.

## The short form: `.mest`

A program's main file can be `src/main.mest` instead of `src/main.rs`:

    let name = input("What is your name? ")?;
    println!("Hello, {name}!");

- Statements outside functions are the body of `main`. Semicolons are needed as usual.
- `?` works there with any error. A failed program prints `error: ...` and exits with 1.
- Functions, structs, `impl`, `use` and `mod` go anywhere in the file. As in Rust,
  functions cannot see variables of the main part: pass them as arguments.
- Do not write `fn main` together with statements outside functions.
- Available without `use`: `HashMap`, `HashSet`, `BTreeMap`, `BTreeSet`, `VecDeque`,
  `fs`, `File`, `io`, `env`, `Path`, `PathBuf`, `Rc`, `Arc`, `Mutex`, `mpsc`,
  `Cell`, `RefCell`, `thread`, `Duration`, `Instant`, and the `Read`, `Write` and
  `BufRead` methods. Your own names win over these.
- `Result<T>` is a `Result` with any error, so `fn load() -> Result<Config>` is enough.
- `read_lines(path)?` gives the lines of a file one at a time, each as `io::Result<String>`.
- `input("question")?` asks on the terminal. `args()` returns the program's arguments.
- Only the main file has this form. Other modules (`mod helper;`) are `.rs` files,
  and these names need a `use` there.

One file is enough, without a project: `mest run words.mest input.txt`.
`mest build words.mest` writes the optimized program to the current folder.
Packages from crates.io need a project.

## Workflow

    mest new app        # create a project with src/main.mest (--rs for main.rs)
    cd app
    mest add serde      # add a package from crates.io
    mest check          # find errors quickly
    mest run            # build and run
    mest test           # run tests
    mest report         # list unused code, unused packages and build leftovers
    mest build          # final program: target/release/
    mest profile        # run it and show processor time, memory, disk use and energy
    mest compare        # build with Rust as well and compare (projects with main.rs)

Use `mest` where you would use `cargo`. Any other Cargo command works too.
`mest build --profile dev` gives a faster build with debug checks.

## What differs from Rust

- `mest build` and `mest run` make release builds by default.
- Release builds use `lto = "std"` and `codegen-units = 1` with `opt-level = 3`.
  `"std"` is a value that only Mest knows: the program is optimized together with the
  standard library, packages are built side by side, and big ones use several cores.
  Programs are smaller and just as fast. Building takes somewhat longer than with Rust.
- Release builds use a smaller standard library without the backtrace printer.
  Panic messages, line numbers and `catch_unwind` work as usual; `RUST_BACKTRACE`
  shows nothing. Debug builds (`--profile dev`) keep full backtraces.
- `MEST_STD=full` as an environment variable selects the regular library.
- Memory comes from Mest's own allocator. It is made for many small blocks and for lists
  that grow, and needs no change in your code. `std::alloc::System` is still the Windows
  heap. To use that for everything, as Rust does, add this to the program:

      #[global_allocator]
      static HEAP: std::alloc::System = std::alloc::System;

To build with Rust's own release settings, put this in `Cargo.toml`. The program gets bigger:

    [profile.release]
    lto = false
    codegen-units = 16

`lto = true` merges all packages as well, as in Rust. It took three times as long for
ripgrep and saved less than 1%.

## Memory warnings

The compiler warns while building when code certainly uses more memory than needed:

- `needless_collect`: a `Vec` collected only to be counted or summed.
- `large_stack_array`: an array of 512 KiB or more on the stack, which can crash.

`mest report` also shows `whole_file_read`: a file read as a whole but used only line
by line. Ignore it for files that are always small. Turn a warning off with
`#[allow(needless_collect)]`, or for the project in `Cargo.toml`:

    [lints.rust]
    mest_memory = "allow"

## Keeping a program small

- Run `mest report` before finishing, and remove what it lists as unused.
- Prefer the standard library over a package for small jobs. Turn off package
  features you do not need with `default-features = false`.
- `panic = "abort"` saves a little more, but `catch_unwind` stops working.
- For desktop apps, the UI toolkit and assets usually outweigh the language:
  avoid bundling a browser engine, and compress images.
- `opt-level = "s"` in `[profile.release]` saves a little more. Use it for desktop
  apps and small tools; it slows text-heavy or compute-heavy programs.

## Measuring

`mest profile` runs the project, or any program: `mest profile --runs 10 app.exe input.txt`.
It shows the middle value of all runs. Energy is the whole processor's, and only newer
computers report it. Both commands warn if other programs were busy, because that spoils the
result. `--json <file>` saves every run. `mest compare --matched` also builds with Rust using
Mest's kind of settings, to show what comes from the settings alone.

## Using less memory

- Read large input piece by piece (`read_lines`, `BufRead::read_line`, `Read::read`
  with a buffer) instead of `read_to_string` on the whole file. It is slower, but in
  one test it used 9 MB instead of 26 MB.
- In a desktop app, run rare heavy work such as updating or importing in a
  short-lived helper process. All of its memory returns to the system when it ends.
- Load images when they are shown, and drop them when they are hidden.
- Never trim the working set (`SetProcessWorkingSetSize`, `EmptyWorkingSet`) in a
  game or a busy program. In a 60 fps test it caused 52 ms stalls. It only suits
  a program that sits idle.
