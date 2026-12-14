//! Hot reload: carrying state from one program to the next (`migrate`),
//! and `Runtime::reload` from files on disk.

use std::time::{Duration, Instant};

use tlang::{Call, Entry, Natives, SourceMap, Value, Vm};

#[derive(Default)]
struct Host;

fn natives() -> Natives<Host> {
    let mut n = Natives::new();
    n.add("make", |_, _| Ok(Value::opaque(7u32)));
    n
}

fn vm(src: &str) -> Vm<Host> {
    vm_seeded(src, &[])
}

/// A program checked with the function values a reload carries over.
fn vm_seeded(src: &str, seeds: &[tlang_check::ValueSeed]) -> Vm<Host> {
    let mut sources = SourceMap::default();
    let id = sources.add("test.tl", src.to_string());
    let (ast, diags) = tlang_syntax::parse(id, &sources);
    let render = |d: &[tlang::Diagnostic]| {
        d.iter()
            .map(|d| tlang::render(d, &sources))
            .collect::<String>()
    };
    assert!(diags.is_empty(), "\n{}", render(&diags));
    let program = tlang_check::check_seeded(std::slice::from_ref(&ast), seeds)
        .unwrap_or_else(|d| panic!("\n{}", render(&d)));
    let mut natives = natives();
    // Every test program may or may not declare `make`; bind it either way.
    if !src.contains("extern func make") {
        natives = Natives::new();
    }
    Vm::new(program, natives).unwrap_or_else(|d| panic!("\n{}", render(&d)))
}

/// Run `before`'s `init` and `setup`, then migrate onto `after`'s `init`.
fn migrate(before: &str, after: &str) -> (Vm<Host>, tlang::Migration) {
    let mut old = vm(before);
    let state = old.call(&mut Host, "init", Vec::new()).unwrap();
    old.call(&mut Host, "setup", vec![state.clone()]).unwrap();
    // As a reload does: the old state's functions stay callable.
    let seeds = tlang::function_seeds(old.program(), &state);
    let mut new = vm_seeded(after, &seeds);
    let onto = new.call(&mut Host, "init", Vec::new()).unwrap();
    let migration = tlang::migrate(old.program(), &mut new, &[state], vec![onto]);
    (new, migration)
}

/// The one root a [`migrate`] carried over, if it did.
fn root(m: &tlang::Migration) -> Option<&Value> {
    m.roots.as_ref().map(|roots| &roots[0])
}

const VEC2: &str = "
sig vec2 {
    x float
    y float
}
";

#[test]
fn fields_kept_added_dropped_and_reset() {
    let before = format!(
        "{VEC2}
sig game {{
    pos   vec2
    score int
    speed int
    old   int
    tags  [str]
}}
func init() game {{ return game() }}
func setup(g game) {{
    g.pos.x = 5.0
    g.score = 42
    g.speed = 3
    g.old = 1
    g.tags << \"a\"
}}"
    );
    let after = format!(
        "{VEC2}
sig game {{
    tags  [str]
    speed float = 1.5
    combo int = 7
    pos   vec2
    score int
}}
func init() game {{ return game() }}"
    );
    let (new, m) = migrate(&before, &after);
    let state = root(&m).expect("kept");
    assert_eq!(
        new.describe(state),
        r#"game(tags: ["a"], speed: 1.5, combo: 7, pos: vec2(x: 5.0, y: 0.0), score: 42)"#
    );
    assert_eq!(
        m.notes,
        ["reset game.speed (int → float)", "dropped game.old"]
    );
    assert_eq!(
        m.to_string(),
        "state kept, except: reset game.speed (int → float); dropped game.old"
    );
}

#[test]
fn enums_match_by_variant_name() {
    let before = "
enum mode { title, play, credits }
sig game {
    a mode
    b mode
}
func init() game { return game() }
func setup(g game) {
    g.a = mode.play
    g.b = mode.credits
}";
    let after = "
enum mode { credits, play, title }
sig game {
    a mode
    b mode
}
func init() game { return game() }";
    let (new, m) = migrate(before, after);
    assert_eq!(
        new.describe(root(&m).unwrap()),
        "game(a: enum#1, b: enum#0)"
    );
    assert!(m.notes.is_empty(), "{:?}", m.notes);

    let removed = "
enum mode { title, play }
sig game {
    a mode
    b mode
}
func init() game { return game() }";
    let (new, m) = migrate(before, removed);
    assert_eq!(
        new.describe(root(&m).unwrap()),
        "game(a: enum#1, b: enum#0)"
    );
    assert_eq!(m.notes, ["reset game.b (variant credits removed)"]);
}

#[test]
fn union_values_keep_their_member_by_name() {
    let before = "
sig door {
    to str
}
sig slime {
    hp int = 3
}
union thing { door, slime }
sig game {
    things [thing]
    focus  thing
}
func init() game { return game(focus: door(to: \"x\")) }
func setup(g game) {
    g.things << slime(hp: 1)
    g.things << door(to: \"cave\")
    g.focus = slime(hp: 2)
}";
    // Members reordered, and one gains a field: each value keeps its own.
    let after = "
sig door {
    to   str
    open bool = true
}
sig slime {
    hp int = 3
}
union thing { slime, door }
sig game {
    things [thing]
    focus  thing
}
func init() game { return game() }";
    let (new, m) = migrate(before, after);
    assert_eq!(
        new.describe(root(&m).unwrap()),
        "game(things: [slime(hp: 1), door(to: \"cave\", open: true)], focus: slime(hp: 2))"
    );
    assert!(m.notes.is_empty(), "{:?}", m.notes);

    // A member that left the union: its value takes the field's default.
    let removed = "
sig door {
    to str
}
sig slime {
    hp int = 3
}
union thing { door }
sig game {
    things [thing]
    focus  thing
}
func init() game { return game(focus: door(to: \"start\")) }";
    let (new, m) = migrate(before, removed);
    assert_eq!(
        new.describe(root(&m).unwrap()),
        "game(things: [door(to: \"cave\")], focus: door(to: \"start\"))"
    );
    assert_eq!(
        m.notes,
        [
            "dropped game.things[0] (slime left the union)",
            "reset game.focus (slime left the union)"
        ]
    );
}

#[test]
fn shared_objects_stay_shared() {
    let src = format!(
        "{VEC2}
sig game {{
    a vec2
    b vec2
    all [vec2]
}}
func init() game {{ return game() }}
func setup(g game) {{
    g.b = g.a
    g.all << g.a
}}
func same(g game) bool {{
    return g.a == g.b && g.all[0] == g.a
}}"
    );
    let (mut new, m) = migrate(&src, &src);
    let state = root(&m).unwrap().clone();
    assert!(new.call(&mut Host, "same", vec![state]).unwrap().as_bool());
}

#[test]
fn new_required_fields_come_from_init() {
    let before = format!(
        "{VEC2}
sig item {{
    pos vec2
}}
sig game {{
    score int
    items [item]
}}
func init() game {{ return game() }}
func setup(g game) {{
    g.score = 9
    g.items << item()
}}"
    );
    // `handle` has no default: game's comes from init, and items can't
    // get one, so the list keeps init's (empty) value.
    let after = format!(
        "{VEC2}
opaque handle
extern func make() handle
sig item {{
    pos vec2
    h   handle
}}
sig game {{
    h     handle
    score int
    items [item]
}}
func init() game {{ return game(h: make()) }}"
    );
    let (new, m) = migrate(&before, &after);
    let state = root(&m).expect("kept");
    assert_eq!(
        new.describe(state),
        "game(h: <opaque>, score: 9, items: [])"
    );
    assert_eq!(m.notes, ["game.items[].h has no value", "reset game.items"]);
}

#[test]
fn maps_migrate_entry_by_entry() {
    let before = format!(
        "{VEC2}
enum team {{ red, blue }}
sig game {{
    scores [team: int]
    spots  [str: vec2]
}}
func init() game {{ return game() }}
func setup(g game) {{
    g.scores[team.blue] = 3
    g.scores[team.red] = 1
    g.spots[\"home\"] = vec2(x: 2.0)
}}"
    );
    // Enum keys follow their variant names; values gain a field.
    let after = "
enum team { blue, green, red }
sig vec2 {
    x float
    y float
    z float = 9.0
}
sig game {
    scores [team: int]
    spots  [str: vec2]
}
func init() game { return game() }";
    let (new, m) = migrate(&before, after);
    assert_eq!(
        new.describe(root(&m).expect("kept")),
        r#"game(scores: [enum#0: 3, enum#2: 1], spots: ["home": vec2(x: 2.0, y: 0.0, z: 9.0)])"#
    );
    assert!(m.notes.is_empty(), "{:?}", m.notes);
}

#[test]
fn function_values_rebind_by_name() {
    let before = "
sig game {
    score  int
    on_hit func(game)
    on_end func(game)
    spare  func(game)
}
func bump(g game) {
    g.score += 1
}
func gone(g game) {
}
func init() game { return game() }
func setup(g game) {
    g.on_hit = bump
    g.on_end = gone
}";
    // bump's code changed, gone was deleted, spare was never assigned.
    let after = "
sig game {
    score  int
    on_hit func(game)
    on_end func(game)
    spare  func(game)
}
func bump(g game) {
    g.score += 10
}
func init() game { return game() }
func hit(g game) {
    g.on_hit(g)
    g.on_end(g)
    g.spare(g)
}";
    let (mut new, m) = migrate(before, after);
    let state = root(&m).expect("kept").clone();
    assert_eq!(m.notes, ["reset game.on_end (function `gone` is gone)"]);
    new.call(&mut Host, "hit", vec![state.clone()]).unwrap();
    assert_eq!(
        new.field(&state, "score").unwrap().as_int(),
        10,
        "the new bump ran"
    );
}

#[test]
fn a_renamed_state_is_not_kept() {
    let before = "
sig game {
    n int
}
func init() game { return game() }
func setup(g game) {}";
    let after = "
sig world {
    n int
}
func init() world { return world() }";
    let (_, m) = migrate(before, after);
    assert!(!m.kept());
    assert_eq!(
        m.to_string(),
        "state not kept: the state was a `game` and is now a `world`"
    );
}

const ENTRY: Entry = Entry {
    init: "init",
    calls: &[Call {
        name: "tick",
        args: &[],
    }],
};

#[test]
fn reload_keeps_the_old_program_until_the_new_one_works() {
    let dir = std::env::temp_dir().join(format!("tlang-reload-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.tl");
    let write = |src: &str| std::fs::write(&file, src).unwrap();
    let mut watcher = tlang::Watcher::new(&dir).unwrap();

    write(
        "sig game {\n    n int\n}\nfunc init() game { return game() }\nfunc tick(g game) { g.n += 1 }\n",
    );
    let script = tlang::load(&dir).unwrap_or_else(|e| panic!("\n{}", e.render()));
    script
        .check_entry(&ENTRY)
        .unwrap_or_else(|e| panic!("\n{}", e.render()));
    let mut runtime = script
        .start(Natives::new())
        .unwrap_or_else(|e| panic!("\n{}", e.render()));
    let state = runtime.call(&mut Host, "init", Vec::new()).unwrap();
    runtime
        .call(&mut Host, "tick", vec![state.clone()])
        .unwrap();

    // A type error: refused, and the old program carries on.
    write(
        "sig game {\n    n int\n}\nfunc init() game { return game() }\nfunc tick(g game) { g.n += 1.0 }\n",
    );
    let err = match runtime.reload(&dir, Natives::new(), &mut Host, &ENTRY, &state) {
        Ok(_) => panic!("reloaded a program with a type error"),
        Err(e) => e.render(),
    };
    assert!(
        err.contains("can't use `+=`") || err.contains("mismatched types"),
        "{err}"
    );
    runtime
        .call(&mut Host, "tick", vec![state.clone()])
        .unwrap();

    // A missing entry point: also refused.
    write("sig game {\n    n int\n}\nfunc init() game { return game() }\nfunc step(g game) {}\n");
    let err = runtime
        .reload(&dir, Natives::new(), &mut Host, &ENTRY, &state)
        .err()
        .expect("refused")
        .render();
    assert!(err.contains("no `func tick`"), "{err}");

    // Fixed: the state carries over, ticks included.
    write(
        "sig game {\n    n int\n    m int = 5\n}\nfunc init() game { return game() }\nfunc tick(g game) { g.n += 10 }\n",
    );
    let reloaded = runtime
        .reload(&dir, Natives::new(), &mut Host, &ENTRY, &state)
        .unwrap_or_else(|e| panic!("\n{}", e.render()));
    runtime
        .call(&mut Host, "tick", vec![reloaded.state.clone()])
        .unwrap();
    assert_eq!(runtime.vm.describe(&reloaded.state), "game(n: 12, m: 5)");

    // The old state can't be passed to the new program.
    let err = runtime.call(&mut Host, "tick", vec![state]).unwrap_err();
    assert!(err.message.contains("the host passed"), "{}", err.message);

    // The watcher saw the edits, settled.
    let deadline = Instant::now() + Duration::from_secs(2);
    while !watcher.changed() {
        assert!(Instant::now() < deadline, "no change seen");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_dir_all(&dir).ok();
}

const HUD_GAME: &str = "
sig hud {
    score int
}
sig game {
    hud hud
    n   int
}
func init() game { return game() }
func hud_of(g game) hud { return g.hud }
func fresh_hud() hud { return hud() }
func setup(g game) {
    g.hud.score = 3
    g.n = 2
}
func bump(h hud) { h.score += 1 }
";

#[test]
fn roots_that_share_an_object_still_share_it() {
    let mut old = vm(HUD_GAME);
    let game = old.call(&mut Host, "init", Vec::new()).unwrap();
    old.call(&mut Host, "setup", vec![game.clone()]).unwrap();
    // The host holds the game and, separately, the game's hud.
    let hud = old.call(&mut Host, "hud_of", vec![game.clone()]).unwrap();

    let mut new = vm(HUD_GAME);
    // The fresh hud is a different object from the fresh game's.
    let onto = vec![
        new.call(&mut Host, "init", Vec::new()).unwrap(),
        new.call(&mut Host, "fresh_hud", Vec::new()).unwrap(),
    ];
    let m = tlang::migrate(old.program(), &mut new, &[game, hud], onto);
    let roots = m.roots.expect("kept");
    assert_eq!(new.describe(&roots[0]), "game(hud: hud(score: 3), n: 2)");

    // Bumping the hud root bumps the game's hud: one object.
    new.call(&mut Host, "bump", vec![roots[1].clone()]).unwrap();
    assert_eq!(new.describe(&roots[0]), "game(hud: hud(score: 4), n: 2)");
}

#[test]
fn one_root_that_cant_be_kept_keeps_none() {
    let mut old = vm(HUD_GAME);
    let game = old.call(&mut Host, "init", Vec::new()).unwrap();
    old.call(&mut Host, "setup", vec![game.clone()]).unwrap();
    let hud = old.call(&mut Host, "hud_of", vec![game.clone()]).unwrap();

    let renamed = HUD_GAME.replace("hud", "panel");
    let mut new = vm(&renamed);
    let onto = vec![
        new.call(&mut Host, "init", Vec::new()).unwrap(),
        new.call(&mut Host, "fresh_panel", Vec::new()).unwrap(),
    ];
    let m = tlang::migrate(old.program(), &mut new, &[game, hud], onto.clone());
    assert!(!m.kept());
    assert_eq!(
        m.to_string(),
        "state not kept: the state was a `hud` and is now a `panel`"
    );
    // Refused before anything was copied: the fresh game is untouched.
    assert_eq!(new.describe(&onto[0]), "game(panel: panel(score: 0), n: 0)");
}

#[test]
fn reload_roots_carries_every_root_or_changes_nothing() {
    let dir = std::env::temp_dir().join(format!("tlang-reload-roots-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.tl");
    let write = |src: &str| std::fs::write(&file, src).unwrap();

    write(HUD_GAME);
    let mut runtime = tlang::load(&dir)
        .and_then(|script| script.start(Natives::new()))
        .unwrap_or_else(|e| panic!("\n{}", e.render()));
    let game = runtime.call(&mut Host, "init", Vec::new()).unwrap();
    runtime
        .call(&mut Host, "setup", vec![game.clone()])
        .unwrap();
    // Two unrelated roots: the game, and a hud of the host's own.
    let hud = runtime.vm.new_sig("hud").unwrap();
    runtime.call(&mut Host, "bump", vec![hud.clone()]).unwrap();
    let roots = vec![game, hud];

    let both = |next: &mut tlang::Runtime<Host>, host: &mut Host| {
        Ok(vec![
            next.call(host, "init", Vec::new())?,
            next.vm.new_sig("hud").expect("a hud sig"),
        ])
    };

    // The host builds the wrong number of fresh values: refused.
    let err = runtime
        .reload_roots(&dir, Natives::new(), &mut Host, &roots, |next, host| {
            Ok(vec![next.call(host, "init", Vec::new())?])
        })
        .err()
        .expect("refused")
        .render();
    assert!(
        err.contains("passed 2 roots to reload but built 1"),
        "{err}"
    );

    // A runtime error while building them: refused, the old program runs on.
    write(&HUD_GAME.replace("return game()", "return [game()][1]"));
    let err = runtime
        .reload_roots(&dir, Natives::new(), &mut Host, &roots, both)
        .err()
        .expect("refused")
        .render();
    assert!(err.contains("index"), "{err}");
    runtime
        .call(&mut Host, "bump", vec![roots[1].clone()])
        .unwrap();

    // Fixed, with a new field: both roots carry over.
    write(&HUD_GAME.replace("    score int\n", "    score int\n    best int = 9\n"));
    let reloaded = runtime
        .reload_roots(&dir, Natives::new(), &mut Host, &roots, both)
        .unwrap_or_else(|e| panic!("\n{}", e.render()));
    assert!(reloaded.migration.kept(), "{}", reloaded.migration);
    assert_eq!(
        runtime.vm.describe(&reloaded.roots[0]),
        "game(hud: hud(score: 3, best: 9), n: 2)"
    );
    assert_eq!(
        runtime.vm.describe(&reloaded.roots[1]),
        "hud(score: 2, best: 9)"
    );
    std::fs::remove_dir_all(&dir).ok();
}
