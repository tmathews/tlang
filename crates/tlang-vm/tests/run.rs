//! Runtime golden tests: each `tests/run/*.tl` is checked and its `main()`
//! run with a `print` native that captures output. The captured output,
//! plus any runtime error rendered with source, is compared to the `.out`
//! file next to it. `ok_*` files must finish; `err_*` files must stop with a
//! runtime error.
//!
//! To accept new output: `BLESS=1 cargo test -p tlang-vm`

use std::fs;
use std::path::Path;

use tlang_syntax::{SourceMap, parse, render};
use tlang_vm::{Natives, Value, Vm};

fn run(path: &Path) -> Result<String, String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let mut sources = SourceMap::default();
    let file = sources.add(&name, fs::read_to_string(path).unwrap());
    let (ast, diags) = parse(file, &sources);
    let render_all = |diags: &[tlang_syntax::Diagnostic]| {
        diags
            .iter()
            .map(|d| render(d, &sources))
            .collect::<Vec<_>>()
            .join("\n")
    };
    if !diags.is_empty() {
        return Err(format!("{name}: syntax errors:\n{}", render_all(&diags)));
    }
    let program = tlang_check::check(std::slice::from_ref(&ast))
        .map_err(|diags| format!("{name}: type errors:\n{}", render_all(&diags)))?;

    let mut natives = Natives::<String>::new();
    natives.add("print", |out, args| {
        out.push_str(args[0].as_str());
        out.push('\n');
        Ok(Value::Unit)
    });
    let mut vm = Vm::new(program, natives)
        .map_err(|diags| format!("{name}: load errors:\n{}", render_all(&diags)))?;
    let mut out = String::new();
    let result = vm.call(&mut out, "main", Vec::new());
    match (name.starts_with("ok_"), result) {
        (true, Ok(_)) => Ok(out),
        (false, Err(error)) => Ok(format!("{out}{}", render(&error.to_diagnostic(), &sources))),
        (true, Err(error)) => Err(format!(
            "{name}: expected to finish, got:\n{out}{}",
            render(&error.to_diagnostic(), &sources)
        )),
        (false, Ok(_)) => Err(format!(
            "{name}: expected a runtime error, finished with:\n{out}"
        )),
    }
}

#[test]
fn golden() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/run");
    let bless = std::env::var_os("BLESS").is_some();
    let mut paths: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "tl"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no golden tests in {}", dir.display());

    let mut failures = Vec::new();
    for path in &paths {
        let actual = match run(path) {
            Ok(actual) => actual,
            Err(failure) => {
                failures.push(failure);
                continue;
            }
        };
        let out = path.with_extension("out");
        if bless {
            fs::write(&out, &actual).unwrap();
            continue;
        }
        match fs::read_to_string(&out) {
            Ok(expected) if expected == actual => {}
            Ok(expected) => failures.push(format!(
                "{}: output differs\n--- expected\n{expected}\n--- actual\n{actual}",
                path.display()
            )),
            Err(_) => failures.push(format!(
                "{}: no .out file; run with BLESS=1",
                path.display()
            )),
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}
