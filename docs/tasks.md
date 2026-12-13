# Tasks

A **task** is work the host does somewhere else, whose result arrives
later: loading a texture or reading a file on the host's own thread. A
script holds the task, asks whether it is ready, and takes its value.

```tl
extern func texture_load(path str) task sprite

const tex = texture_load("hero.png")

if ready tex {
	g.hero.sprite = get tex
}
```

Script threads, where a script starts its own work on another thread, are
planned but not built.

## Rules

1. **A failure anywhere stops everything.** A task that fails is a program
   failure. There is no failed task to inspect and no way to carry on past
   one.
2. **`ready` and `get` are the whole interface.** A script asks whether a
   task is done, and takes its value.
3. **The author decides when to wait.** The runtime never joins tasks behind
   the script's back at the end of a call.

## The Type

`task T` is a task that produces a `T`. A bare `task` produces nothing and
only finishes. The spelling follows function types: `func(vec2) float` and
`func(vec2)`.

- A task is a **reference**, like a sig or a list. It can be stored in a
  field, kept in a list (`g.loading << texture_load(path)`) and passed to
  functions.
- A task is either **running** or **done**. It only ever goes from running
  to done.
- An unassigned `task T` field is a task that is already done, holding `T`'s
  default. This is the same idea as an unassigned function value being a
  callback that does nothing: there is no null task. If `T` has no default
  (an opaque, or a sig with a required field), the field has none either
  and must be given when constructing.
- Task types match **exactly**, like function types: a `task vec3` is not a
  `task vec2`, and a task type can't use a type name (`T body`).
- `==` and `!=` compare tasks by identity.
- A constant can't hold a task.

## `ready` and `get`

```tl
if ready tex { ... } // bool; never blocks
const s = get tex    // the sprite; blocks until the task is done
get save             // a bare task: a statement, with no value
```

- `ready t` is a `bool`. It is true once the task is done and stays true.
- `get t` blocks the calling thread until the task is done and gives its
  value. On a bare `task` it is a statement.
- `get` can be repeated. It gives the same value each time, and for a sig or
  a list that is the same object. The task holds its result until the task
  itself is freed.
- `get t` binds like `#xs`: `get g.loading[0]` gets the task in the list,
  and `(get t).x` reads a field of the result.
- `get` on a bare `task` used as a value is a type error: there is nothing
  to get.
- `if ready t { get t }` never blocks. A task can't go back to running, so
  there is nothing to race against and no need for a "try" form.

Both are prefix keywords, like `#xs`. They are not functions: rule 2 of the
language says nothing that gets special treatment may look like a call.

## Host Tasks

A native returns a task by handing back one half of a pair and keeping the
other.

```rust
pub fn texture_load(host: &mut Host, path: &str) -> tlang::Task<Sprite> {
	let (task, done) = tlang::Task::new();
	let path = path.to_owned();
	std::thread::spawn(move || {
		let _ = done.complete(decode(&path));
	});
	task
}
```

- `tlang::Task<T>` is `task T` in the generated prelude; `tlang::Task` (or
  `Task<()>`) is a bare `task`. `T` is any type a native can return that
  can also be sent to another thread.
- The other half is a `tlang::Completer<T>`. `complete(value)` and
  `fail(message)` consume it, so a task can't be finished twice.
- The completer takes a **Rust** value. The runtime turns it into a T value
  on the script's thread, the first time a script looks. Host threads never
  allocate in the VM or touch a reference count.
- Sigs and lists already cross between Rust and scripts as copies, so the
  host's thread works on its own data. A `#[derive(tlang::Script)]` value
  (a real reference to a script's sig) can't be sent to another thread, so
  it can't be what a task produces.
- A native can't take a task as a parameter: tasks go from the host to
  scripts.

## Failure

- A native returning `Err` stops the script. A completer does the same:
  `done.fail("no such file")`, or a completer dropped without completing,
  is a runtime error and stops everything.
- A script that is looking (`ready` or `get`) gets the error there, with
  its stack trace. Otherwise the host may not be inside a script call when
  the task fails, and the error is delivered on its next call into the
  runtime: that call doesn't run and returns the error.
- A failure is reported once. After it the task is cancelled, like every
  other task that wasn't done.
- An outcome the program expects is a value, not a failure. A save file that
  might not exist is `task load_result`, with the status in the result.
- **When the script stops with a runtime error, the host's threads carry
  on.** They run no T code, and the work may matter on its own (a save
  half written). Their results no longer go to the runtime: `complete`
  returns `Err(value)`, handing the value back to the host, which deals
  with it as it sees fit. To scripts, a task that wasn't done when the
  error happened is cancelled. One that was done stays done, even if no
  script had looked yet.

## Cancelled Tasks

Only the runtime cancels a task: on a restart, on shutdown, and for tasks
still running when a runtime error stops the script. Scripts have no cancel
operation.

- A cancelled task is `ready`, and `get` on it is a runtime error. A default
  value in its place would feed wrong data into the program.
- A script only meets one when its state outlives the event: a program
  resumed by a hot reload after an error. After a restart the old state is gone.
- **Dropping a task never cancels it.** When the last reference goes, the
  work still finishes and its result is discarded.
- The host's thread can ask its completer whether the task was cancelled
  (`done.is_cancelled()`), to stop early.

## Restart, Reload and Shutdown

| `Runtime` call | Does |
|---|---|
| `tasks_running()` | how many tasks are still running, counting those no script holds any more |
| `wait_tasks()` | blocks until none is; a task that failed is the runtime error it returns |
| `cancel_tasks()` | cancels every task still running |

- **Restart**: a host that starts over from a fresh `init` calls
  `cancel_tasks()` first.
- **Shutdown**: dropping the runtime cancels every task.
- **Waiting for everything**: a host that wants a quiet state before a
  reload or on exit calls `wait_tasks()`.

## Hot Reload

A reload happens between frames, so no script function is running and no
local variable holds a task. The only tasks are the ones in the state.

The host's thread never notices a reload. It keeps working and completes
its task as usual. What the reload decides is whether anything can still
see the result:

| The field holding the task | Result |
|---|---|
| kept, with the same type | the same task, still linked to its completer; the new code sees it become `ready` |
| removed by the new code | the last reference is dropped; the work finishes and the result is discarded |
| changed type (`task sprite` → `task image`) | keeps the fresh value from `init`; the old task is dropped as above |

- A task that was already done carries over with its value.
- The completer holds a Rust value until a script looks, so a result that
  arrives after the reload is built as a value of the new program.
- The reload runs the new `init`. If `init` starts host tasks, the fresh
  state's tasks are replaced by the old state's and dropped, so that work is
  done twice. This is the existing rule that `init`'s effects on the host
  happen again on reload.

## Keywords

`task`, `ready` and `get` are keywords. `get` is a name an author might pick
for a function, so using it as one says so:

```
error: expected a function name, found `get`
  = note: `get` is a keyword, so it can't be used as a name
```
