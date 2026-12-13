# The T Programming Language

T is a small, statically typed scripting language for Rust applications. A
host program loads a directory of `.tl` scripts, type checks all of it before
anything runs, and calls into it. The scripts run on a VM, and can be edited
while the program runs without losing its state.

Its types are structural: a function that asks for a `mover` takes any value
with a mover's fields, and types never declare what they conform to. It has
records, enums, lists and maps, exhaustive `match`, `defer`, functions as
values, tasks for work the host finishes later, and tests written in the
language, with no null. A host's natives are ordinary Rust functions, and the
scripts' declarations of them are generated. The [guide](docs/guide.md)
covers the language.

T began as a language for games, but nothing in it is specific to them. It is
young: the language and its API may still change, and it isn't on crates.io
yet. Its tools and crates are named `tlang`.

## Example

The scripts, in `scripts/main.tl`:

```tl
sig vec2 {
	x float
	y float
}

// Anything with a position and a velocity can move.
sig mover {
	pos vec2
	vel vec2
}

sig ball {
	pos   vec2
	vel   vec2 = vec2(x: 90.0, y: 40.0)
	color str = "red"
}

sig world {
	balls [ball]
}

func init() world {
	return world(balls: [ball(), ball(vel: vec2(x: -30.0))])
}

func step(m mover, dt float) {
	m.pos.x += m.vel.x * dt
	m.pos.y += m.vel.y * dt
}

func update(w world, dt float) {
	for b in w.balls {
		step(b, dt) // a ball is a mover: it has the fields
		if b.pos.y > 100.0 {
			b.pos.y = 0.0
			play_sound("bounce.wav")
		}
	}
}
```

The host, in Rust. Its natives also generate `scripts/prelude.tl`, which
declares `play_sound` to the scripts:

```rust
#[tlang::host_api(Host)]
mod api {
    use super::Host;

    /// Play a sound from the app's sound folder.
    pub fn play_sound(host: &mut Host, name: &str) {
        host.play(name);
    }
}

const ENTRY: tlang::Entry = tlang::Entry {
    init: "init",
    calls: &[tlang::Call { name: "update", args: &["float"] }],
};

let script = tlang::load("scripts")?; // parse and type check; nothing runs yet
script.check_entry(&ENTRY)?;
let mut runtime = script.start(api::natives())?;
let world = runtime.call(&mut host, "init", vec![])?;
while host.running() {
    let dt = tlang::Value::Float(host.frame_seconds());
    runtime.call(&mut host, "update", vec![world.clone(), dt])?;
}
```

Icicles: Rebirth, in its own repository, is a complete host: a whole game
in T, with hot reload.

## The `tlang` Command

A script directory is a program: every `.tl` file in it is loaded together.
The command works on one without a host.

| Command | What It Does |
| --- | --- |
| `tlang check <dir>` | Type checks the program and reports every error |
| `tlang run <dir>` | Calls `func main()`, with `print` as the only native |
| `tlang test <dir> [filter]` | Runs the `test` blocks, or those whose names contain `filter` |
| `tlang fmt <path>...` | Formats `.tl` files, and the `tl` blocks in a `.md` file |
| `tlang bench <dir> [filter]` | Times each benchmark against a Lua twin; see [bench](bench) |

It installs from a clone of this repository:

```sh
cargo install --path crates/tlang-cli
tlang check scripts
```
