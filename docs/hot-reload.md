# Hot reload

A host can swap a running program for an edited one without losing its
state: save a `.tl` file and the program carries on with the new code. In
a game, the hero stays where it was and the icicles keep falling.

Only scripts reload. The host is Rust: a change to its natives (and so to
the prelude) needs a rebuild.

## When

Between frames, never inside a call: no script function is running, so
there is no stack to carry over. The only state is the value the host
holds, which `init` returned.

Whether reloading is on is the host's choice. A typical host watches its
scripts while developing, and leaves reloading off in a release build.

## How

`Runtime::reload(dir, natives, host, entry, state)`:

1. Loads the directory again: parse, check, and the entry points the host
   calls (`Entry`: `init` returns a sig, and each of `calls` takes that sig
   first, then the arguments the host declares for it).
2. Binds the natives and evaluates constants.
3. Calls the new `init`, building a fresh state.
4. Copies the old state onto it (below), and switches to the new program.

If any step fails (a syntax or type error, a missing entry point, a
runtime error in `init`) nothing changes. The old program keeps running and
the host shows the errors. A broken save never stops the game.

`tlang::Watcher` reports when `.tl` files in a directory change, once an
editor's burst of writes has settled. It never blocks: hosts call
`changed()` once a frame.

Reloading runs the new `init`, with its effects on the host. A host whose
natives register things (`every_tick(f)`) should clear those registrations
before reloading, or register idempotently. Callbacks the host already holds
keep working: they call the new code's function of the same name.

Functions the old state holds stay callable even if the code that stored
them is gone: the reload tells the checker which functions are held in which
sig fields, and it treats them as stored there, giving calls through those
fields a version of each.

## Hosts That Hold More Than One Value

`init` and the functions in `Entry` are a convenience for the common game:
one state, built once, passed to every call. Nothing in the language
depends on them. There are no globals, so a program's state is exactly the
script values the host holds, its **roots**, however it calls them.

A host that holds several, or calls functions of other shapes
(`on_hit(g, enemy)`), reloads with `Runtime::reload_roots`:

```rust
let roots = vec![game, hud];
let reloaded = runtime.reload_roots(dir, natives(), &mut host, &roots, |next, host| {
	// Check the new program has what the host calls, then build one fresh
	// value per root, in the same order.
	Ok(vec![
		next.call(host, "init", vec![])?,
		next.vm.new_sig("hud").expect("a hud sig"),
	])
})?;
let [game, hud] = <[Value; 2]>::try_from(reloaded.roots).unwrap();
```

`reload` is this with one root built by `entry.init`.

- **Every script value the host holds is a root.** A sig the host keeps
  (a `#[derive(tlang::Script)]` value, say) and leaves out still belongs to
  the old program, and the new one refuses it.
- **Roots migrate together.** An object two roots reach is still one
  object afterwards. The host holding the game and, separately, the game's
  hud gets back a hud that is the new game's hud.
- **All or nothing.** If any root can't be carried over (its sig was
  renamed), the host gets every fresh value. Roots can share objects, so
  keeping some and restarting others would mix two worlds.
- **Not kept isn't always untouched.** A renamed root is caught before
  anything is copied, so the fresh values come back as built. A root that
  fails partway (a field its sig requires ends up with no value) is caught
  while copying, and the fresh values may already hold some of the old
  state. They're still well typed, and the host has no other copy to
  restart from without running `init` again. This only happens when a
  fresh value is built without its required fields (`new_sig` on a sig
  with fields that have no default), or when a root sits in a list another
  root holds and its sig gains a required field.
- **The fresh values are the host's to build.** Calling `init`,
  `Vm::new_sig` for a sig's defaults, anything. An error there (`?` on a
  script call, or the host's own check) refuses the reload like a type
  error does, and nothing changes. So does building the wrong number.

## Carrying the State Over

The old state is copied onto the fresh one by **name**, the way structural
typing matches values:

| Old → new | Result |
|---|---|
| a field kept with the same type | copied |
| a field the new code adds | keeps the fresh value from `init` or its default |
| a field the new code removes | dropped |
| a field whose type changed (`int` → `float`) | keeps the fresh value |
| an enum value | matched by variant name; reordering is safe, a removed variant keeps the fresh value |
| a list | element by element, each built from the new sig's defaults; if one can't be, the list keeps the fresh value |
| an opaque value (an image) | kept: the host still owns it |
| a function value | rebound to the new code's function of the same name; if it's gone, the fresh value; an unassigned one stays unassigned |
| a task still running | kept, with the host still attached: the new code sees it finish |
| a task that is done | kept, its value carried over like any other |
| two references to one object | still one object |

Starting from `init`'s state is what makes new fields with no default work:
add an `image` to the game's `images` sig and `init` loads it, while
everything already in play carries over.

A task whose field is removed, or now holds another type of task, is
dropped, not cancelled: the host's work still finishes and its result is
discarded. [tasks.md](tasks.md) has more.

A field the new sig requires (no default) that ends up with no value makes
its object unmigratable, and the field holding it keeps the fresh value.

Names are qualified: moving a sig into a namespace (`ui::button` for
`button`) renames it, so values of it start fresh.

**If the state itself can't be carried over** (its sig was renamed, say
`game` to `world`), the host restarts from the fresh state and says so.

The reload reports what didn't carry over as it was:

```
reloaded: state kept, except: reset play.hero.speed (int → float); dropped cave.timer
```

A state from before a reload can't be passed to the new program: every
sig knows which VM made it, and calling an entry point with another
program's sig is refused.

## A Typical Host

- Saving a script reloads it, and the host shows whether it worked.
- A restart key starts over from a fresh `init`.
- After a runtime error the host stops calling the scripts and shows the
  error. Fixing and saving resumes from the state before the failing call
  (which that call may have half-updated); a restart starts over.
- A reload runs `init` again, so what `init` asks of the host should do
  nothing when asked twice: playing the track already playing, for one.
