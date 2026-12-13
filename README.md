# The T Scripting Language

T is a small, statically typed scripting language. It's original intent was a
replacement for Lua and has grown into a general-purpose scripting language. It
is highly experimental and used primarily in my own projects. It's explores
various ideas and borrows features from other langauges I enjoy.

T's main feature is structural typing. Data is built from records called sigs,
and a function that takes a sig accepts any data with that sig's fields. All
scripts are type checked before anything runs.

Being easy to read and write is a high priority of the language. It features
enums, list, maps, exhaustive match, defer, embedding, functions as values,
tasks, hot reloading, and no null values.

Read more about T's features in the [guide](docs/guide.md). See a real use case
in the small game [Icicles](https://github.com/tmathews/icicles-rebirth).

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
