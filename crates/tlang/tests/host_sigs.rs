//! `#[derive(tlang::Sig)]`: Rust structs as tl sigs, crossing as copies.

use tlang::SourceMap;

/// A point.
#[derive(Clone, Copy, Debug, PartialEq, tlang::Sig)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, tlang::Sig)]
pub struct MouseState {
    pub pos: Vec2,
    pub down: bool,
}

#[derive(Default)]
pub struct Host {
    seen: Vec<Vec2>,
}

#[tlang::host_api(Host)]
pub mod api {
    use super::{Host, MouseState, Vec2};

    pub fn mouse() -> MouseState {
        MouseState {
            pos: Vec2 { x: 3.0, y: 4.0 },
            down: true,
        }
    }

    /// Records a copy: changing it afterwards in the script changes nothing here.
    pub fn remember(host: &mut Host, p: Vec2) {
        host.seen.push(p);
    }

    pub fn trail() -> Vec<Vec2> {
        vec![Vec2 { x: 1.0, y: 1.0 }, Vec2 { x: 2.0, y: 2.0 }]
    }

    pub fn total(ps: Vec<Vec2>) -> f32 {
        ps.iter().map(|p| p.x + p.y).sum()
    }
}

const SCRIPT: &str = r#"
// Script functions on vec2 work structurally, as for any sig.
sig point {
    x float
    y float
}

func len2(p point) float {
    return p.x * p.x + p.y * p.y
}

func main() float {
    const m = mouse()
    remember(m.pos)
    m.pos.x = 100.0
    var ps = trail()
    ps << m.pos
    var down = 0.0
    if m.down {
        down = 1.0
    }
    return len2(m.pos) + total(ps) + down
}
"#;

fn check(prelude: &str) -> Result<(SourceMap, tlang::Vm<Host>), String> {
    let mut sources = SourceMap::default();
    let files: Vec<_> = [("prelude.tl", prelude), ("main.tl", SCRIPT)]
        .into_iter()
        .map(|(name, text)| {
            let id = sources.add(name, text.to_string());
            tlang_syntax::parse(id, &sources).0
        })
        .collect();
    let render = |d: &[tlang::Diagnostic]| {
        d.iter()
            .map(|d| tlang::render(d, &sources))
            .collect::<String>()
    };
    let program = tlang_check::check(&files).map_err(|d| render(&d))?;
    let vm = tlang::Vm::new(program, api::natives()).map_err(|d| render(&d))?;
    Ok((sources, vm))
}

#[test]
fn declares_nested_sigs_first() {
    let prelude = api::prelude();
    assert!(
        prelude.starts_with("\n// A point.\nsig vec2 {\n\tx float\n\ty float\n}\n\nsig mouse_state {\n\tpos  vec2\n\tdown bool\n}\n"),
        "{prelude}"
    );
    assert!(prelude.contains("extern func trail() [vec2]"), "{prelude}");
    assert!(
        prelude.contains("extern func total(ps [vec2]) float"),
        "{prelude}"
    );
}

#[test]
fn sigs_cross_as_copies() {
    let (_, mut vm) = check(&api::prelude()).unwrap_or_else(|e| panic!("\n{e}"));
    let mut host = Host::default();
    let result = vm.call(&mut host, "main", Vec::new()).unwrap().as_float();
    // The host kept the position as it was passed, before the script moved it.
    assert_eq!(host.seen, [Vec2 { x: 3.0, y: 4.0 }]);
    // len2(100, 4) + (2 + 4 + 104) + 1
    assert_eq!(result, 10016.0 + 110.0 + 1.0);
}

#[test]
fn a_different_sig_shape_is_caught_at_load() {
    // Fields swapped: natives would read y as x.
    let stale = api::prelude().replace(
        "sig vec2 {\n\tx float\n\ty float\n}",
        "sig vec2 {\n    y float\n    x float\n}",
    );
    let err = match check(&stale) {
        Ok(_) => panic!("loaded with a stale sig"),
        Err(e) => e,
    };
    assert!(err.contains("sig `vec2` doesn't match the host's"), "{err}");
    assert!(
        err.contains("the host's `vec2` has x float, y float"),
        "{err}"
    );
}
