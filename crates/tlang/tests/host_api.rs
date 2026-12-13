//! `#[tlang::host_api]` end to end: the prelude it generates, scripts
//! calling its natives, and a stale declaration caught at load.

use tlang::{Natives, SourceMap};

#[derive(Clone, Copy, PartialEq, Debug, tlang::Opaque)]
pub struct Handle(u32);

/// Which way.
#[derive(Clone, Copy, PartialEq, Debug, tlang::Enum)]
pub enum Dir {
    Up,
    DownLeft,
}

#[derive(Default)]
pub struct Host {
    log: Vec<String>,
}

/// Test API.
#[tlang::host_api(Host)]
pub mod api {
    use super::{Dir, Handle, Host};

    /// Make a handle.
    pub fn open(id: i64) -> Handle {
        Handle(id as u32)
    }

    pub fn id(h: Handle) -> i64 {
        h.0 as i64
    }

    pub fn turn(d: Dir) -> Dir {
        match d {
            Dir::Up => Dir::DownLeft,
            Dir::DownLeft => Dir::Up,
        }
    }

    pub fn log(host: &mut Host, line: &str) {
        host.log.push(line.to_string());
    }

    pub fn shout(s: String) -> String {
        s.to_uppercase()
    }

    /// Fails on negative numbers.
    pub fn root(x: f32) -> Result<f32, String> {
        if x < 0.0 {
            Err(format!("no root of {x}"))
        } else {
            Ok(x.sqrt())
        }
    }
}

const SCRIPT: &str = r#"
func main() {
    const h = open(7)
    log(str(id(h)))
    log(str(turn(dir.up)))
    log(shout("hi"))
    log(str(root(9.0)))
    log(str(root(-1.0)))
}
"#;

fn load(prelude: &str, natives: Natives<Host>) -> Result<(SourceMap, tlang::Vm<Host>), String> {
    let mut sources = SourceMap::default();
    let files: Vec<_> = [("prelude.tl", prelude), ("main.tl", SCRIPT)]
        .into_iter()
        .map(|(name, text)| {
            let id = sources.add(name, text.to_string());
            let (ast, diags) = tlang_syntax::parse(id, &sources);
            assert!(diags.is_empty(), "{:?}", diags);
            ast
        })
        .collect();
    let program = tlang_check::check(&files).map_err(|d| {
        d.iter()
            .map(|d| tlang::render(d, &sources))
            .collect::<String>()
    })?;
    let vm = tlang::Vm::new(program, natives).map_err(|d| {
        d.iter()
            .map(|d| tlang::render(d, &sources))
            .collect::<String>()
    })?;
    Ok((sources, vm))
}

#[test]
fn generates_the_prelude() {
    // Types are declared once, in order of first use; docs become comments.
    assert_eq!(
        api::prelude(),
        "// Test API.

opaque handle

// Which way.
enum dir { up, down_left }

// Make a handle.
extern func open(id int) handle

extern func id(h handle) int

extern func turn(d dir) dir

extern func log(line str)

extern func shout(s str) str

// Fails on negative numbers.
extern func root(x float) float
"
    );
}

#[test]
fn scripts_call_natives() {
    let (sources, mut vm) =
        load(&api::prelude(), api::natives()).unwrap_or_else(|e| panic!("\n{e}"));
    let mut host = Host::default();
    let err = vm
        .call(&mut host, "main", Vec::new())
        .expect_err("root(-1.0) fails");
    assert_eq!(host.log, ["7", "down_left", "HI", "3.0"]);
    let rendered = tlang::render(&err.to_diagnostic(), &sources);
    assert!(
        rendered.contains("`root` failed: no root of -1"),
        "{rendered}"
    );
}

#[test]
fn a_stale_declaration_is_caught_at_load() {
    let stale = api::prelude().replace(
        "extern func id(h handle) int",
        "extern func id(h handle) float",
    );
    let err = match load(&stale, api::natives()) {
        Ok(_) => panic!("loaded with a stale prelude"),
        Err(e) => e,
    };
    assert!(
        err.contains("extern `id` doesn't match the host's native"),
        "{err}"
    );
    assert!(
        err.contains("the host implements `id(handle) int`"),
        "{err}"
    );
}
