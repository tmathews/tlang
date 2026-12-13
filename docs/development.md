# Contributing to T

Contributions are welcome, from a fixed typo to a new language feature. This
page covers building T, running its tests, and the conventions a change
should follow.

## Building and Testing

T is a Cargo workspace, so the usual commands work from the repository's
root:

```sh
cargo build
cargo test --workspace
```

The `tlang` command runs from the workspace without installing it:

```sh
cargo run -p tlang-cli -- check bench/fields
```

Most of the language is tested by example. Each test is a `.tl` file next to
a `.out` file holding what T should produce for it: the error messages, the
formatted text, or the program's output. A test passes when the
output still matches. When a change alters output on purpose, regenerate the
`.out` files and review them like any other change:

```sh
BLESS=1 cargo test --workspace
git diff    # check that the new output is right
```

> [!WARNING]
> A bug in the VM can loop forever or exhaust memory. When working on it,
> cap a test run with `ulimit -v` and `timeout` so it can't take the machine
> down with it.

To try a change in a real program, build a host against a local checkout of
T. A host that depends on T by path picks up the change directly.

Benchmarks compare T with Lua, and need a release build to mean anything.
See [bench](../bench) for how to run and add them.

## Conventions

- Format Rust with `cargo fmt`, and scripts with `tlang fmt`.
- In `.tl` files, tabs indent and spaces align.
- Keep one way to do each thing; see the reference's design rules.
- A runtime failure stops the program; there are no recoverable errors.
- Update the guide and reference with any language change.
- Put plans and open questions in the tracker, not the docs.

## The Tracker

Open bugs and planned work live in the `.bugs` folder, one TOML file per
item, so they travel with the code. Each has a title, a description and a
thread of notes, and the larger plans (script threads, mods) are written up
there in full.
