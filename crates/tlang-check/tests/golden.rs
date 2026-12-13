//! Golden tests: each `tests/check/*.tl` is parsed and checked, and the result
//! compared to the `.out` file next to it. Files named `ok_*` must check
//! cleanly and dump their function instances; `err_*` files must produce
//! errors and dump the rendered output. A directory of `.tl` files is one
//! program, for tests that span files (namespaces).
//!
//! To accept new output: `BLESS=1 cargo test -p tlang-check`

use std::fs;
use std::path::Path;

use tlang_syntax::{SourceMap, parse, render};

fn run(path: &Path) -> Result<String, String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let mut sources = SourceMap::default();
    let files: Vec<(String, std::path::PathBuf)> = if path.is_dir() {
        let mut inner: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "tl"))
            .collect();
        inner.sort();
        inner
            .into_iter()
            .map(|p| {
                (
                    format!("{name}/{}", p.file_name().unwrap().to_string_lossy()),
                    p,
                )
            })
            .collect()
    } else {
        vec![(name.clone(), path.to_path_buf())]
    };
    let mut asts = Vec::new();
    let mut diags = Vec::new();
    for (shown, file_path) in files {
        let file = sources.add(shown, fs::read_to_string(file_path).unwrap());
        let (ast, errors) = parse(file, &sources);
        asts.push(ast);
        diags.extend(errors);
    }
    let mut dump = String::new();
    if diags.is_empty() {
        match tlang_check::check(&asts) {
            Ok(program) => dump = program.dump_instances(),
            Err(errors) => diags = errors,
        }
    }
    let rendered: Vec<String> = diags.iter().map(|d| render(d, &sources)).collect();
    match (name.starts_with("ok_"), diags.is_empty()) {
        (true, true) => Ok(dump),
        (false, false) => Ok(rendered.join("\n")),
        (true, false) => Err(format!(
            "{name}: expected no errors, got:\n{}",
            rendered.join("\n")
        )),
        (false, true) => Err(format!("{name}: expected errors, got none")),
    }
}

#[test]
fn golden() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/check");
    let bless = std::env::var_os("BLESS").is_some();
    let mut paths: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir() || p.extension().is_some_and(|e| e == "tl"))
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

/// The checker runs inside the game at boot: it must never panic or hang,
/// whatever the input. Check every prefix of every test file, and every
/// version with one character deleted.
#[test]
fn never_panics_on_damaged_input() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/check");
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "tl") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        for (cut, _) in text.char_indices() {
            let mut deleted = text.clone();
            deleted.remove(cut);
            for variant in [text[..cut].to_string(), deleted] {
                let mut sources = SourceMap::default();
                let file = sources.add("damaged.tl", variant);
                let (ast, _) = parse(file, &sources);
                if let Err(diags) = tlang_check::check(std::slice::from_ref(&ast)) {
                    for d in &diags {
                        render(d, &sources);
                    }
                }
            }
        }
    }
}
