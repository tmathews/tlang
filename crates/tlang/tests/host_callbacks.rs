//! Natives taking function values: the host stores them and calls them
//! later, including after a hot reload.

use tlang::{Callback, Entry, Value};

/// The scripts' `game` sig, which the host only passes along.
#[derive(Clone, tlang::Script)]
pub struct Game(pub Value);

#[derive(Default)]
pub struct Host {
    every_tick: Vec<Callback<(Game,)>>,
    scorer: Option<Callback<(i64,), i64>>,
}

#[tlang::host_api(Host)]
pub mod api {
    use super::{Callback, Game, Host};

    /// Call `then` with the game on every tick.
    pub fn every_tick(host: &mut Host, then: Callback<(Game,)>) {
        host.every_tick.push(then);
    }

    pub fn score_with(host: &mut Host, f: Callback<(i64,), i64>) {
        host.scorer = Some(f);
    }
}

const ENTRY: Entry = Entry {
    init: "init",
    calls: &[],
};

fn script(bump: &str, extra: &str) -> String {
    format!(
        "sig game {{
    score   int
    unset   func(game)
}}
func init() game {{
    var g = game()
    every_tick(bump)
    every_tick(g.unset)
    score_with(double)
    return g
}}
func bump(g game) {{
    g.score += {bump}
}}
func double(n int) int {{
    return n * 2
}}
{extra}"
    )
}

#[test]
fn callbacks_are_called_and_survive_a_reload() {
    let dir = std::env::temp_dir().join(format!("tlang-callbacks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("prelude.tl"), api::prelude()).unwrap();
    std::fs::write(dir.join("main.tl"), script("1", "")).unwrap();
    assert!(
        api::prelude().contains("extern func every_tick(then func(game))"),
        "{}",
        api::prelude()
    );

    let script_ = tlang::load(&dir).unwrap_or_else(|e| panic!("\n{}", e.render()));
    let mut runtime = script_
        .start(api::natives())
        .unwrap_or_else(|e| panic!("\n{}", e.render()));
    let mut host = Host::default();
    let game = runtime.call(&mut host, "init", Vec::new()).unwrap();

    let tick = |runtime: &mut tlang::Runtime<Host>, host: &mut Host, game: &Value| {
        for cb in host.every_tick.clone() {
            runtime
                .call_callback(host, &cb, vec![game.clone()])
                .unwrap_or_else(|e| panic!("{}", e.message));
        }
    };
    tick(&mut runtime, &mut host, &game);
    tick(&mut runtime, &mut host, &game);
    assert_eq!(runtime.vm.field(&game, "score").unwrap().as_int(), 2);
    assert_eq!(host.every_tick[1].name(), None, "unassigned");
    let scorer = host.scorer.clone().unwrap();
    assert_eq!(
        runtime
            .call_callback(&mut host, &scorer, vec![Value::Int(21)])
            .unwrap()
            .as_int(),
        42
    );

    // Reload with new code for bump. The host keeps the callbacks it had,
    // and they now run the new bump.
    std::fs::write(dir.join("main.tl"), script("10", "")).unwrap();
    let kept = host.every_tick.clone();
    let reloaded = runtime
        .reload(&dir, api::natives(), &mut host, &ENTRY, &game)
        .unwrap_or_else(|e| panic!("\n{}", e.render()));
    host.every_tick = kept;
    let game = reloaded.state;
    tick(&mut runtime, &mut host, &game);
    assert_eq!(runtime.vm.field(&game, "score").unwrap().as_int(), 12);

    // A callback whose function is gone says so.
    std::fs::write(
        dir.join("main.tl"),
        script("1", "")
            .replace(
                "func double(n int) int {\n    return n * 2\n}",
                "func triple(n int) int {\n    return n * 3\n}",
            )
            .replace("score_with(double)", "score_with(triple)"),
    )
    .unwrap();
    runtime
        .reload(&dir, api::natives(), &mut host, &ENTRY, &game)
        .unwrap_or_else(|e| panic!("\n{}", e.render()));
    let err = runtime
        .call_callback(&mut host, &scorer, vec![Value::Int(1)])
        .unwrap_err();
    assert_eq!(err.message, "the callback `double` no longer exists");
    std::fs::remove_dir_all(&dir).ok();
}
