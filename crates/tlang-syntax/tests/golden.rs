//! Golden tests: each `tests/parse/*.tl` is parsed and the result compared to
//! the `.out` file next to it. Files named `ok_*` must parse cleanly and dump
//! their AST; `err_*` files must produce errors and dump the rendered output.
//!
//! Each `tests/fmt/*.tl` is formatted and compared to its `.out` file, which
//! must format to itself.
//!
//! To accept new output: `BLESS=1 cargo test -p tlang-syntax`

use std::fs;
use std::path::Path;

use tlang_syntax::{SourceMap, dump, format, format_markdown, parse, render};

fn run(path: &Path) -> Result<String, String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let mut sources = SourceMap::default();
    let file = sources.add(&name, fs::read_to_string(path).unwrap());
    let (ast, diags) = parse(file, &sources);
    let rendered: Vec<String> = diags.iter().map(|d| render(d, &sources)).collect();
    match (name.starts_with("ok_"), diags.is_empty()) {
        (true, true) => Ok(dump(&ast)),
        (false, false) => Ok(rendered.join("\n")),
        (true, false) => Err(format!(
            "{name}: expected no errors, got:\n{}",
            rendered.join("\n")
        )),
        (false, true) => Err(format!("{name}: expected errors, got none")),
    }
}

fn format_text(name: &str, text: String) -> Result<String, String> {
    let mut sources = SourceMap::default();
    let file = sources.add(name, text);
    format(file, &sources).map_err(|diags| {
        let rendered: Vec<String> = diags.iter().map(|d| render(d, &sources)).collect();
        format!("{name}: can't format:\n{}", rendered.join("\n"))
    })
}

fn fmt(path: &Path) -> Result<String, String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let out = format_text(&name, fs::read_to_string(path).unwrap())?;
    let again = format_text(&name, out.clone())?;
    if again != out {
        return Err(format!(
            "{name}: formatting the output changes it\n--- once\n{out}\n--- twice\n{again}"
        ));
    }
    Ok(out)
}

#[test]
fn golden() {
    check_golden("tests/parse", run);
}

#[test]
fn fmt_golden() {
    check_golden("tests/fmt", fmt);
}

fn check_golden(dir: &str, run: fn(&Path) -> Result<String, String>) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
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

/// The ```` ```tl ```` examples in the docs are as `tlang fmt` lays them out.
#[test]
fn docs_are_formatted() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    for entry in fs::read_dir(&docs).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            format_markdown(&text) == text,
            "{} isn't formatted; run `cargo run -p tlang-cli -- fmt {}`",
            path.display(),
            path.display()
        );
    }
}

/// The parser runs inside the game at boot: it must never panic or hang,
/// whatever the input. Parse every prefix of every test file, and every
/// version with one character deleted.
#[test]
fn never_panics_on_damaged_input() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parse");
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "tl") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        let cuts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        for &cut in &cuts {
            let mut deleted = text.clone();
            deleted.remove(cut);
            for variant in [text[..cut].to_string(), deleted] {
                let mut sources = SourceMap::default();
                let file = sources.add("damaged.tl", variant);
                let (_, diags) = parse(file, &sources);
                for d in &diags {
                    render(d, &sources);
                }
            }
        }
    }
}

/// Damaged versions of the fmt tests that still parse: formatting must
/// keep their tokens (or `format` refuses) and be stable.
#[test]
fn fmt_keeps_damaged_input() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fmt");
    let mut failures = Vec::new();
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
                let file = sources.add("damaged.tl", variant.clone());
                if !parse(file, &sources).1.is_empty() {
                    continue;
                }
                let once = match format_text("damaged.tl", variant.clone()) {
                    Ok(once) => once,
                    Err(err) => {
                        failures.push(format!("{err}\n--- input\n{variant}"));
                        continue;
                    }
                };
                match format_text("damaged.tl", once.clone()) {
                    Ok(twice) if twice == once => {}
                    _ => failures.push(format!(
                        "not stable:\n--- input\n{variant}\n--- once\n{once}"
                    )),
                }
            }
        }
    }
    failures.truncate(3);
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}
