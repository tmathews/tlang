use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tlang::{Natives, SourceMap, Value};

mod bench;

const USAGE: &str = "\
usage: tlang check [--instances] <script-dir>
       tlang run <script-dir>
       tlang test <script-dir> [filter]
       tlang bench [--runs=N] <bench-dir> [filter]
       tlang fmt [--check] <file-or-dir>...
       tlang fmt -

  check         type check every .tl file in the directory
  run           check, then call `func main()`; scripts may use
                `extern func print(s str)`
  test          check, then run the `test` blocks whose names contain
                `filter`; natives other than `print` fail when called
  bench         time `main()` in each script directory in `bench-dir` whose
                name contains `filter` (or in `bench-dir` itself), and its
                Lua twin `<name>.lua` under lua5.4 and luajit if installed;
                the median of N runs (default 5) after one to warm up
  fmt           rewrite .tl files (directories recursively) in the standard
                layout; `-` formats stdin to stdout; in a .md file, the
                ```tl blocks that parse
  --instances   list every function instance the checker created
  --check       list files fmt would change, and change nothing";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "fmt") {
        return fmt(&args[1..]);
    }
    if args.first().is_some_and(|a| a == "bench") {
        return bench::bench(&args[1..]).unwrap_or_else(usage);
    }
    let (flags, positional): (Vec<&String>, Vec<&String>) =
        args.iter().partition(|a| a.starts_with("--"));
    let (cmd, dir, filter) = match positional.as_slice() {
        [cmd, dir] => (cmd.as_str(), dir.as_str(), ""),
        [cmd, dir, filter] if cmd.as_str() == "test" => {
            (cmd.as_str(), dir.as_str(), filter.as_str())
        }
        _ => return usage(),
    };
    let instances = match flags.as_slice() {
        [] => false,
        [flag] if *flag == "--instances" && cmd == "check" => true,
        _ => return usage(),
    };

    let script = match tlang::load(dir) {
        Ok(script) => script,
        Err(err) => return report(&err),
    };

    match cmd {
        "check" => {
            if instances {
                print!("{}", script.program.dump_instances());
            }
            ExitCode::SUCCESS
        }
        "run" => run(script),
        "test" => test(script, filter),
        _ => usage(),
    }
}

fn run(script: tlang::Script) -> ExitCode {
    let mut natives = Natives::<()>::new();
    natives.add("print", |_, args| {
        println!("{}", args[0].as_str());
        Ok(Value::Unit)
    });
    let mut runtime = match script.start(natives) {
        Ok(runtime) => runtime,
        Err(err) => return report(&err),
    };
    match runtime.call(&mut (), "main", Vec::new()) {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            eprint!("{}", runtime.render_error(&err));
            ExitCode::FAILURE
        }
    }
}

fn test(script: tlang::Script, filter: &str) -> ExitCode {
    let mut natives = Natives::<()>::new();
    natives.allow_missing().add("print", |_, args| {
        println!("{}", args[0].as_str());
        Ok(Value::Unit)
    });
    let mut runtime = match script.start(natives) {
        Ok(runtime) => runtime,
        Err(err) => return report(&err),
    };
    let report = runtime.run_tests(&mut (), filter);
    print!("{report}");
    if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn fmt(args: &[String]) -> ExitCode {
    let check = args.iter().any(|a| a == "--check");
    let paths: Vec<&String> = args.iter().filter(|a| *a != "--check").collect();
    if paths.is_empty() || args.iter().any(|a| a.starts_with("--") && a != "--check") {
        return usage();
    }
    if paths.len() == 1 && paths[0] == "-" {
        if check {
            return usage();
        }
        let mut text = String::new();
        if let Err(err) = std::io::stdin().read_to_string(&mut text) {
            eprintln!("error: reading stdin: {err}");
            return ExitCode::FAILURE;
        }
        return match format_text("<stdin>", text) {
            Some(out) => {
                let _ = std::io::stdout().write_all(out.as_bytes());
                ExitCode::SUCCESS
            }
            None => ExitCode::FAILURE,
        };
    }

    let mut files = Vec::new();
    for path in paths {
        if let Err(err) = collect_tl(Path::new(path), &mut files) {
            eprintln!("error: {path}: {err}");
            return ExitCode::FAILURE;
        }
    }
    let mut ok = true;
    let mut unformatted = false;
    for file in files {
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(err) => {
                eprintln!("error: {}: {err}", file.display());
                ok = false;
                continue;
            }
        };
        let out = if file.extension().is_some_and(|e| e == "md") {
            tlang::format_markdown(&text)
        } else if let Some(out) = format_text(&file, text.clone()) {
            out
        } else {
            ok = false;
            continue;
        };
        if out == text {
            continue;
        }
        if check {
            println!("{}", file.display());
            unformatted = true;
        } else if let Err(err) = std::fs::write(&file, out) {
            eprintln!("error: {}: {err}", file.display());
            ok = false;
        }
    }
    if ok && !unformatted {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// The formatted text, or `None` after reporting why there is none.
fn format_text(path: impl Into<PathBuf>, text: String) -> Option<String> {
    let mut sources = SourceMap::default();
    let file = sources.add(path, text);
    match tlang::format(file, &sources) {
        Ok(out) => Some(out),
        Err(diags) => {
            for diag in &diags {
                eprint!("{}", tlang::render(diag, &sources));
            }
            None
        }
    }
}

/// `path` if it's a file, or every `.tl` file under it.
fn collect_tl(path: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if !path.is_dir() {
        files.push(path.to_path_buf());
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(path)?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for entry in entries {
        let hidden = entry
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        if entry.is_dir() && !hidden {
            collect_tl(&entry, files)?;
        } else if entry.extension().is_some_and(|e| e == "tl") {
            files.push(entry);
        }
    }
    Ok(())
}

fn report(err: &tlang::LoadError) -> ExitCode {
    eprint!("{}", err.render());
    let count = err.diagnostics.len();
    eprintln!("\n{count} error{}", if count == 1 { "" } else { "s" });
    ExitCode::FAILURE
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}
