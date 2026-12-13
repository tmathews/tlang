//! The entry points a host calls: the state first, then any extra
//! arguments it declares, such as a frame's elapsed time.

use tlang::{Call, Entry};

const ENTRY: Entry = Entry {
    init: "init",
    calls: &[
        Call {
            name: "tick",
            args: &["float"],
        },
        Call {
            name: "render",
            args: &[],
        },
    ],
};

const GAME: &str = "
sig game {
	x float
}

func init() game {
	return game()
}

func render(g game) {}
";

fn check(tick: &str) -> Result<(), String> {
    let source = format!("{GAME}\n{tick}\n");
    let script = tlang::load_source("main.tl", &source).map_err(|e| e.render())?;
    script.check_entry(&ENTRY).map_err(|e| e.render())
}

#[test]
fn a_call_takes_the_state_then_its_args() {
    check("func tick(g game, dt float) { g.x += dt }").unwrap();
}

#[test]
fn a_missing_arg_is_an_error() {
    let err = check("func tick(g game) {}").unwrap_err();
    assert!(
        err.contains("`tick` must take one `game`, the state `init` returns, then a `float`"),
        "{err}"
    );
}

#[test]
fn an_arg_of_the_wrong_type_is_an_error() {
    let err = check("func tick(g game, dt int) {}").unwrap_err();
    assert!(err.contains("then a `float`"), "{err}");
}

#[test]
fn the_state_must_come_first() {
    let err = check("func tick(dt float, g game) {}").unwrap_err();
    assert!(err.contains("`tick` must take one `game`"), "{err}");
}
