# Getting started

Install [`just`](https://github.com/casey/just), [Nushell](https://www.nushell.sh), [Bun](https://bun.sh) and Rust (on a Mac: `brew install just nushell oven-sh/bun/bun` plus [rustup](https://rustup.rs)), then run `just demo`. It installs Quint with Bun if it's missing and runs it on Bun (without Bun it falls back to npm and Node.js), builds the tool and runs the checks. It then generates the Quint model, runs every property and confirms each result matches the table in [Properties and results](../quint/properties.md). `just` on its own lists the smaller recipes.

```
just test                                    # 116 tests; plain `cargo test` skips the Quint ones
cargo run --release -- check samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar
cargo run --release -- quint samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar -o model.qnt
```
