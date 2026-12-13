//! Tasks the host finishes (`docs/tasks.md`): a native returns a
//! `tlang::Task` and completes it later, here from other threads.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use tlang::{Completer, SourceMap, Task, Value, Vm};

#[derive(Clone, Copy, PartialEq, Debug, tlang::Opaque)]
pub struct Sprite(u32);

#[derive(Clone, PartialEq, Debug, tlang::Sig)]
pub struct Loaded {
    name: String,
    sizes: Vec<i64>,
}

/// The host's half of each task the scripts started, for the test to
/// finish when it likes.
#[derive(Default)]
pub struct Host {
    sprites: Vec<Completer<Sprite>>,
    files: Vec<Completer<Loaded>>,
    saves: Vec<Completer>,
    log: Vec<String>,
    /// Told when a script calls `mark`: it is running, about to wait.
    marks: Option<Sender<()>>,
}

/// Test API.
#[tlang::host_api(Host)]
pub mod api {
    use super::{Host, Loaded, Sprite};
    use tlang::Task;

    /// Load a sprite in the background.
    pub fn sprite_load(host: &mut Host, _path: &str) -> Task<Sprite> {
        let (task, done) = Task::new();
        host.sprites.push(done);
        task
    }

    pub fn file_load(host: &mut Host) -> Task<Loaded> {
        let (task, done) = Task::new();
        host.files.push(done);
        task
    }

    /// Write the save file.
    pub fn save_write(host: &mut Host, _data: &str) -> Task {
        let (task, done) = Task::new();
        host.saves.push(done);
        task
    }

    pub fn sprite_id(s: Sprite) -> i64 {
        s.0 as i64
    }

    pub fn mark(host: &mut Host) {
        if let Some(marks) = &host.marks {
            marks.send(()).unwrap();
        }
    }

    pub fn log(host: &mut Host, line: &str) {
        host.log.push(line.to_string());
    }
}

const SCRIPT: &str = r#"
sig game {
    tex    task sprite
    file   task loaded
    save   task
    extras [task sprite]
}

func init() game {
    return game(tex: sprite_load("hero.png"))
}

func start_file(g game) {
    g.file = file_load()
}

func start_save(g game) {
    g.save = save_write("state")
}

func start_and_drop() {
    save_write("dropped")
}

func poll(g game) {
    log("tex " + str(ready g.tex) + ", file " + str(ready g.file) + ", save " + str(ready g.save))
}

func take_tex(g game) {
    mark()
    log("sprite " + str(sprite_id(get g.tex)))
}

func take_file(g game) {
    const f = get g.file
    log(f.name + " " + str(#f.sizes))
    // The same object every time.
    assert f == get g.file
}

func wait_save(g game) {
    mark()
    get g.save
    log("saved")
}

func boom() {
    fail "boom"
}
"#;

fn vm() -> Vm<Host> {
    vm_of(SCRIPT)
}

fn vm_of(script: &str) -> Vm<Host> {
    let mut sources = SourceMap::default();
    let prelude = api::prelude();
    let files: Vec<_> = [("prelude.tl", prelude.as_str()), ("main.tl", script)]
        .into_iter()
        .map(|(name, text)| {
            let id = sources.add(name, text.to_string());
            let (ast, diags) = tlang_syntax::parse(id, &sources);
            assert!(diags.is_empty(), "{diags:?}");
            ast
        })
        .collect();
    let render = |d: Vec<tlang::Diagnostic>| {
        d.iter()
            .map(|d| tlang::render(d, &sources))
            .collect::<String>()
    };
    let program = tlang_check::check(&files).unwrap_or_else(|d| panic!("\n{}", render(d)));
    Vm::new(program, api::natives()).unwrap_or_else(|d| panic!("\n{}", render(d)))
}

/// A VM whose `init` has run: one sprite is loading.
fn started() -> (Vm<Host>, Host, Value) {
    let mut vm = vm();
    let mut host = Host::default();
    let game = vm.call(&mut host, "init", Vec::new()).unwrap();
    (vm, host, game)
}

fn call(vm: &mut Vm<Host>, host: &mut Host, name: &str, game: &Value) {
    vm.call(host, name, vec![game.clone()])
        .unwrap_or_else(|e| panic!("{name}: {}", e.message));
}

#[test]
fn the_prelude_declares_task_types() {
    let prelude = api::prelude();
    assert!(
        prelude.contains(
            "// Load a sprite in the background.\nextern func sprite_load(path str) task sprite"
        ),
        "{prelude}"
    );
    assert!(
        prelude.contains("extern func file_load() task loaded"),
        "{prelude}"
    );
    assert!(
        prelude.contains("// Write the save file.\nextern func save_write(data str) task\n"),
        "{prelude}"
    );
    // What a task produces is declared like any other type a native uses.
    assert!(prelude.contains("opaque sprite"), "{prelude}");
    assert!(prelude.contains("sig loaded {"), "{prelude}");
}

#[test]
fn ready_turns_true_once_the_host_completes() {
    let (mut vm, mut host, game) = started();
    call(&mut vm, &mut host, "start_file", &game);
    call(&mut vm, &mut host, "poll", &game);
    assert_eq!(vm.tasks_running(), 2);

    // An unassigned bare task (`save`) was done all along.
    assert_eq!(host.log, ["tex false, file false, save true"]);

    host.sprites.remove(0).complete(Sprite(7)).unwrap();
    call(&mut vm, &mut host, "poll", &game);
    assert_eq!(host.log[1], "tex true, file false, save true");
    assert_eq!(vm.tasks_running(), 1);

    call(&mut vm, &mut host, "take_tex", &game);
    assert_eq!(host.log[2], "sprite 7");
    // Still there to get again.
    call(&mut vm, &mut host, "take_tex", &game);
    assert_eq!(host.log[3], "sprite 7");
}

#[test]
fn a_sig_crosses_as_a_value_of_the_running_program() {
    let (mut vm, mut host, game) = started();
    call(&mut vm, &mut host, "start_file", &game);
    host.files
        .remove(0)
        .complete(Loaded {
            name: "level".to_string(),
            sizes: vec![3, 4, 5],
        })
        .unwrap();
    call(&mut vm, &mut host, "take_file", &game);
    assert_eq!(host.log, ["level 3"]);
}

#[test]
fn get_blocks_until_another_thread_completes() {
    let (mut vm, mut host, game) = started();
    call(&mut vm, &mut host, "start_save", &game);
    let (sprite, save) = (host.sprites.remove(0), host.saves.remove(0));

    // The worker finishes each only once a script is running and about
    // to wait for it.
    let (marks, marked): (Sender<()>, Receiver<()>) = channel();
    host.marks = Some(marks);
    let worker = thread::spawn(move || {
        marked.recv().unwrap();
        sprite.complete(Sprite(3)).unwrap();
        marked.recv().unwrap();
        save.complete(()).unwrap();
    });
    call(&mut vm, &mut host, "poll", &game);
    assert_eq!(host.log, ["tex false, file true, save false"]);

    call(&mut vm, &mut host, "take_tex", &game);
    call(&mut vm, &mut host, "wait_save", &game);
    worker.join().unwrap();
    assert_eq!(host.log[1..], ["sprite 3", "saved"]);
    assert_eq!(vm.tasks_running(), 0);
}

#[test]
fn wait_tasks_waits_for_dropped_tasks_too() {
    let (mut vm, mut host, _game) = started();
    vm.call(&mut host, "start_and_drop", Vec::new()).unwrap();
    // No script holds the save's task, and its work still counts.
    assert_eq!(vm.tasks_running(), 2);

    let (sprite, save) = (host.sprites.remove(0), host.saves.remove(0));
    let worker = thread::spawn(move || {
        sprite.complete(Sprite(1)).unwrap();
        save.complete(()).unwrap();
    });
    vm.wait_tasks().unwrap();
    assert_eq!(vm.tasks_running(), 0);
    worker.join().unwrap();
}

#[test]
fn a_failed_task_stops_the_script_that_looks() {
    let (mut vm, mut host, game) = started();
    // It fails while the script is running, on its way to `get`.
    let sprite = host.sprites.remove(0);
    let (marks, marked): (Sender<()>, Receiver<()>) = channel();
    host.marks = Some(marks);
    let worker = thread::spawn(move || {
        marked.recv().unwrap();
        sprite.fail("no such file: hero.png");
    });
    let error = vm
        .call(&mut host, "take_tex", vec![game.clone()])
        .unwrap_err();
    worker.join().unwrap();
    host.marks = None;
    assert_eq!(error.message, "a task failed: no such file: hero.png");
    assert_eq!(error.trace[0].0, "take_tex");

    // Reported once. After it the task is cancelled, like any that wasn't
    // done when the scripts stopped.
    let error = vm
        .call(&mut host, "take_tex", vec![game.clone()])
        .unwrap_err();
    assert!(
        error.message.starts_with("this task was cancelled"),
        "{}",
        error.message
    );
}

#[test]
fn a_failed_task_nobody_looks_at_stops_the_next_call() {
    let (mut vm, mut host, game) = started();
    call(&mut vm, &mut host, "start_save", &game);
    // Dropping the completer without completing is a failure too.
    drop(host.sprites.remove(0));
    let save = host.saves.remove(0);
    assert!(!save.is_cancelled());

    let error = vm
        .call(&mut host, "start_file", vec![game.clone()])
        .unwrap_err();
    assert_eq!(
        error.message,
        "a task failed: the host dropped it without completing it"
    );
    assert!(host.files.is_empty(), "the call never ran");

    // A failure stops everything: the save is cancelled, and its result is
    // handed back to the host.
    assert!(save.is_cancelled());
    assert_eq!(save.complete(()), Err(()));
    assert_eq!(vm.tasks_running(), 0);

    // The error was delivered; later calls run.
    call(&mut vm, &mut host, "start_file", &game);
    assert_eq!(host.files.len(), 1);
}

#[test]
fn wait_tasks_reports_a_failure() {
    let (mut vm, mut host, _game) = started();
    host.sprites.remove(0).fail("disk on fire");
    let error = vm.wait_tasks().unwrap_err();
    assert_eq!(error.message, "a task failed: disk on fire");
    assert!(vm.wait_tasks().is_ok());
}

#[test]
fn a_runtime_error_cancels_what_was_not_done() {
    let (mut vm, mut host, game) = started();
    call(&mut vm, &mut host, "start_file", &game);
    call(&mut vm, &mut host, "start_save", &game);
    // The file is done before the error, though no script has looked.
    host.files
        .remove(0)
        .complete(Loaded {
            name: "kept".to_string(),
            sizes: Vec::new(),
        })
        .unwrap();

    let error = vm.call(&mut host, "boom", Vec::new()).unwrap_err();
    assert_eq!(error.message, "boom");

    // The host's work carries on; its results come back to the host.
    let sprite = host.sprites.remove(0);
    assert!(sprite.is_cancelled());
    assert_eq!(sprite.complete(Sprite(9)), Err(Sprite(9)));
    assert_eq!(host.saves.remove(0).complete(()), Err(()));

    // A game resumed after the error: cancelled tasks are ready, and
    // `get` on one is a runtime error. What was done stays done.
    call(&mut vm, &mut host, "poll", &game);
    assert_eq!(host.log, ["tex true, file true, save true"]);
    call(&mut vm, &mut host, "take_file", &game);
    assert_eq!(host.log[1], "kept 0");
    let error = vm
        .call(&mut host, "take_tex", vec![game.clone()])
        .unwrap_err();
    assert!(
        error.message.starts_with("this task was cancelled"),
        "{}",
        error.message
    );
    let error = vm
        .call(&mut host, "wait_save", vec![game.clone()])
        .unwrap_err();
    assert!(error.message.starts_with("this task was cancelled"));
}

#[test]
fn a_restart_or_shutdown_cancels_tasks() {
    let (mut vm, mut host, _game) = started();
    let first = host.sprites.remove(0);
    vm.cancel_tasks();
    assert!(first.is_cancelled());
    assert_eq!(vm.tasks_running(), 0);

    // A fresh `init` starts over.
    let game = vm.call(&mut host, "init", Vec::new()).unwrap();
    let second = host.sprites.remove(0);
    assert!(!second.is_cancelled());
    assert_eq!(vm.tasks_running(), 1);
    drop(game);
    drop(vm);
    assert!(second.is_cancelled());
    // Late results are handed back, not lost in silence.
    assert_eq!(second.complete(Sprite(2)), Err(Sprite(2)));
}

#[test]
fn completers_can_cross_threads_and_tasks_cannot_be_completed_twice() {
    fn is_send<T: Send>() {}
    is_send::<Completer<Sprite>>();
    is_send::<Completer>();

    // `complete` and `fail` consume the completer, so a second call
    // doesn't compile; this checks the one that does.
    let (task, done): (Task<Sprite>, _) = Task::new();
    assert_eq!(done.complete(Sprite(1)), Ok(()));
    drop(task);
}

/// What `Runtime::reload` does with a state: migrate it onto the new
/// program's, hand the tasks over, and let go of the old program.
fn reload(old: Vm<Host>, host: &mut Host, state: &Value, script: &str) -> (Vm<Host>, Value) {
    let mut old = old;
    let mut new = vm_of(script);
    let fresh = new.call(host, "init", Vec::new()).unwrap();
    let migration = tlang::migrate(
        old.program(),
        &mut new,
        std::slice::from_ref(state),
        vec![fresh],
    );
    new.adopt_tasks(&mut old);
    drop(old);
    let roots = migration.roots.expect("the state carries over");
    (new, roots[0].clone())
}

#[test]
fn a_running_task_carries_on_across_a_reload() {
    let (mut vm, mut host, game) = started();
    call(&mut vm, &mut host, "start_file", &game);
    let (sprite, file) = (host.sprites.remove(0), host.files.remove(0));

    // The new code keeps both fields, and takes the file another way.
    let after = SCRIPT.replace(
        "log(f.name + \" \" + str(#f.sizes))",
        "log(\"new code: \" + f.name)",
    );
    let (mut vm, game) = reload(vm, &mut host, &game, &after);
    // The reload ran `init` again, which started the sprite again: that
    // one replaced by the old state's, its work is done twice.
    let again = host.sprites.remove(0);
    assert_eq!(vm.tasks_running(), 3);

    // The host's threads never noticed: their completers still work.
    assert!(!sprite.is_cancelled() && !file.is_cancelled());
    call(&mut vm, &mut host, "poll", &game);
    assert_eq!(host.log, ["tex false, file false, save true"]);
    sprite.complete(Sprite(5)).unwrap();
    file.complete(Loaded {
        name: "level".to_string(),
        sizes: vec![1],
    })
    .unwrap();
    again.complete(Sprite(6)).unwrap();

    call(&mut vm, &mut host, "take_tex", &game);
    // A sig that arrives after the reload is one of the new program's.
    call(&mut vm, &mut host, "take_file", &game);
    assert_eq!(host.log[1..], ["sprite 5", "new code: level"]);
    assert_eq!(vm.tasks_running(), 0);
}

#[test]
fn a_done_task_carries_its_value_across_a_reload() {
    let (mut vm, mut host, game) = started();
    call(&mut vm, &mut host, "start_file", &game);
    host.sprites.remove(0).complete(Sprite(4)).unwrap();
    host.files
        .remove(0)
        .complete(Loaded {
            name: "seen".to_string(),
            sizes: vec![1, 2],
        })
        .unwrap();
    // The old program has looked: the values are its own.
    call(&mut vm, &mut host, "take_tex", &game);
    call(&mut vm, &mut host, "take_file", &game);

    let (mut vm, game) = reload(vm, &mut host, &game, SCRIPT);
    host.sprites.remove(0).complete(Sprite(0)).unwrap();
    call(&mut vm, &mut host, "take_tex", &game);
    call(&mut vm, &mut host, "take_file", &game);
    assert_eq!(host.log[2..], ["sprite 4", "seen 2"]);
}

#[test]
fn a_task_whose_field_is_gone_or_changed_is_dropped_not_cancelled() {
    let (mut vm, mut host, game) = started();
    call(&mut vm, &mut host, "start_file", &game);
    call(&mut vm, &mut host, "start_save", &game);
    let (sprite, file, save) = (
        host.sprites.remove(0),
        host.files.remove(0),
        host.saves.remove(0),
    );

    // `tex` now holds another type, `file` is gone, `save` is kept.
    let after = "
sig game {
    tex  task loaded
    save task
}

func init() game {
    return game(tex: file_load())
}

func poll(g game) {
    log(\"tex \" + str(ready g.tex) + \", save \" + str(ready g.save))
}
";
    let (mut vm, game) = reload(vm, &mut host, &game, after);
    let fresh = host.files.remove(0);
    // All four are still the host's to finish.
    assert_eq!(vm.tasks_running(), 4);
    assert!(!sprite.is_cancelled() && !file.is_cancelled());

    save.complete(()).unwrap();
    call(&mut vm, &mut host, "poll", &game);
    // `tex` is the fresh state's task, not the old sprite.
    assert_eq!(host.log, ["tex false, save true"]);

    // Work nobody will look at still finishes, and its result is dropped.
    sprite.complete(Sprite(1)).unwrap();
    file.complete(Loaded {
        name: "unseen".to_string(),
        sizes: Vec::new(),
    })
    .unwrap();
    assert_eq!(vm.tasks_running(), 1);
    drop(fresh);
}
