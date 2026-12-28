# Forking and publishing

You can fork Mest and publish your version. The rules are the same as for Rust.

## The code

Mest is available under the [MIT license](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE). Pick either one. Both let you:

- use, change and copy Mest, also commercially,
- publish your changed version, with or without its source,
- include parts of it in something else.

In return, keep `LICENSE-MIT`, `LICENSE-APACHE`, `COPYRIGHT` and the `LICENSES` folder with your copy. If you choose the Apache license, also say in the files you changed that you changed them. LLVM and a few other parts have licenses of their own, listed in `COPYRIGHT` and `LICENSES`.

Programs you build with Mest are yours. They don't have to mention Mest.

## The name Mest

The licenses cover only the code. For the name there is a separate rule, so that people who download Mest 0.4 all get the same thing.

| You want to | Name |
|---|---|
| Share an unchanged build, package it, mirror it | Call it Mest |
| Fix the build for a platform or packaging system | Call it Mest, and mention the change |
| Ship a compiler or `mest` command that behaves differently | Give it another name. "Based on Mest" is fine |
| Write a tutorial, plugin or library for Mest | Use the name freely, don't imply it is official |

For anything else, [open an issue](https://github.com/Meslanaa/mest/issues) and ask.

## The name Rust

Mest is not a product of the Rust Project or the Rust Foundation. A changed compiler may not be shipped under the name Rust without the Foundation's written permission, and that goes for forks of Mest too. See the [Rust trademark policy](https://rustfoundation.org/policy/rust-trademark-policy/).

## Sending changes

Pull requests to Mest are welcome. By opening one you agree to license it under both licenses, as in Rust.

Do not send Mest's own changes to `rust-lang/rust` or `rust-lang/cargo`. They were written with the help of an LLM, and the Rust Project [does not accept](https://forge.rust-lang.org/policies/llm-usage.html) such code. If you find a bug that Rust has too, report it there in your own words.
