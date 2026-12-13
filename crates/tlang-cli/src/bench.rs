//! `tlang bench`: time each benchmark's `main()` in-process, and its Lua
//! twin's under each Lua found on PATH, for a ratio that means more than
//! seconds across machines. See `bench/README.md`.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use tlang::{Natives, Value};

const RUNS: usize = 5;

/// The Lua interpreters compared against, when installed.
const LUAS: [&str; 2] = ["lua5.4", "luajit"];

/// Times of the runs after the warm-up, and what the warm-up printed.
struct Timed {
    times: Vec<Duration>,
    output: String,
}

impl Timed {
    fn median(&self) -> Duration {
        let mut sorted = self.times.clone();
        sorted.sort();
        sorted[sorted.len() / 2]
    }

    /// Half the range of the times, as a fraction of the median.
    fn spread(&self) -> f64 {
        let min = self.times.iter().min().expect("timed at least once");
        let max = self.times.iter().max().expect("timed at least once");
        (*max - *min).as_secs_f64() / 2.0 / self.median().as_secs_f64()
    }
}

pub fn bench(args: &[String]) -> Option<ExitCode> {
    let mut runs = RUNS;
    let mut positional = Vec::new();
    for arg in args {
        match arg.strip_prefix("--runs=") {
            Some(n) => runs = n.parse().ok().filter(|&n| n > 0)?,
            None if arg.starts_with("--") => return None,
            None => positional.push(arg.as_str()),
        }
    }
    let (dir, filter) = match positional.as_slice() {
        [dir] => (*dir, ""),
        [dir, filter] => (*dir, *filter),
        _ => return None,
    };

    let benches = match find(Path::new(dir)) {
        Ok(benches) => benches,
        Err(err) => {
            eprintln!("error: {dir}: {err}");
            return Some(ExitCode::FAILURE);
        }
    };
    let benches: Vec<PathBuf> = benches
        .into_iter()
        .filter(|b| name(b).contains(filter))
        .collect();
    if benches.is_empty() {
        eprintln!("error: no benchmarks in {dir} matching {filter:?}");
        return Some(ExitCode::FAILURE);
    }
    if cfg!(debug_assertions) {
        eprintln!("warning: this is a debug build; benchmark with `cargo run --release`");
    }
    let luas: Vec<&str> = LUAS.into_iter().filter(|lua| installed(lua)).collect();

    let width = benches.iter().map(|b| name(b).len()).max().unwrap_or(0);
    print!("{:width$}  {:>16}", "", "tlang");
    for lua in &luas {
        print!("  {lua:>18}");
    }
    println!();

    let mut ok = true;
    for dir in &benches {
        print!("{:width$}  ", name(dir));
        let tl = match run_tl(dir, runs) {
            Ok(tl) => tl,
            Err(err) => {
                println!("failed");
                eprint!("{err}");
                ok = false;
                continue;
            }
        };
        print!("{:>16}", show(&tl));
        let mut differ = Vec::new();
        for lua in &luas {
            let script = dir.with_extension("lua");
            if !script.exists() {
                print!("  {:>18}", "-");
                continue;
            }
            match run_lua(lua, &script, runs) {
                Ok(timed) => {
                    let ratio = tl.median().as_secs_f64() / timed.median().as_secs_f64();
                    print!("  {:>10} {:>6.2}×", millis(timed.median()), ratio);
                    if timed.output != tl.output {
                        differ.push((*lua, timed.output));
                    }
                }
                Err(err) => {
                    print!("  {:>18}", "failed");
                    eprintln!("\nerror: {lua} {}: {err}", script.display());
                    ok = false;
                }
            }
        }
        println!();
        for (lua, output) in differ {
            eprintln!(
                "warning: {} printed {:?} under {lua}, but {:?} in tlang: not the same work",
                name(dir),
                output.trim_end(),
                tl.output.trim_end()
            );
        }
    }
    Some(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The benchmarks in `dir`: itself if it holds `.tl` files, otherwise
/// each directory in it that does, by name.
fn find(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    if holds_tl(dir)? {
        return Ok(vec![dir.to_path_buf()]);
    }
    let mut benches = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() && holds_tl(&path)? {
            benches.push(path);
        }
    }
    benches.sort();
    Ok(benches)
}

fn holds_tl(dir: &Path) -> std::io::Result<bool> {
    for entry in std::fs::read_dir(dir)? {
        if entry?.path().extension().is_some_and(|e| e == "tl") {
            return Ok(true);
        }
    }
    Ok(false)
}

fn name(dir: &Path) -> String {
    dir.file_name().map_or_else(
        || dir.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Load and check once, then call `main` once to warm up and `runs` times
/// timed. Only the calls are timed.
fn run_tl(dir: &Path, runs: usize) -> Result<Timed, String> {
    let script = tlang::load(dir).map_err(|err| err.render())?;
    let mut natives = Natives::<String>::new();
    natives.add("print", |out, args| {
        out.push_str(args[0].as_str());
        out.push('\n');
        Ok(Value::Unit)
    });
    let mut runtime = script.start(natives).map_err(|err| err.render())?;
    let mut output = String::new();
    let mut times = Vec::with_capacity(runs);
    for run in 0..=runs {
        let mut printed = String::new();
        let start = Instant::now();
        let result = runtime.call(&mut printed, "main", Vec::new());
        let time = start.elapsed();
        if let Err(err) = result {
            return Err(runtime.render_error(&err));
        }
        if run == 0 {
            output = printed;
        } else {
            times.push(time);
        }
    }
    Ok(Timed { times, output })
}

/// Load the twin, which defines a global `main`, and time it the same
/// way. `os.clock` is CPU time; for code like this it matches wall time.
fn run_lua(lua: &str, script: &Path, runs: usize) -> Result<Timed, String> {
    let path = script.to_string_lossy();
    let driver = format!(
        r##"
local printed = {{}}
print = function(...)
    local parts = {{}}
    for i = 1, select("#", ...) do parts[i] = tostring((select(i, ...))) end
    printed[#printed + 1] = table.concat(parts, "\t") .. "\n"
end
dofile({path:?})
main()
local output = table.concat(printed)
for _ = 1, {runs} do
    local start = os.clock()
    main()
    io.write(string.format("%.9f\n", os.clock() - start))
end
io.write("--\n", output)
"##
    );
    let out = Command::new(lua)
        .arg("-e")
        .arg(driver)
        .output()
        .map_err(|err| err.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (times, output) = stdout
        .split_once("--\n")
        .ok_or("no output from the driver")?;
    let times = times
        .lines()
        .map(|t| t.parse().map(Duration::from_secs_f64))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| err.to_string())?;
    if times.is_empty() {
        return Err("no times from the driver".to_string());
    }
    Ok(Timed {
        times,
        output: output.to_string(),
    })
}

fn installed(lua: &str) -> bool {
    Command::new(lua)
        .arg("-e")
        .arg("")
        .output()
        .is_ok_and(|out| out.status.success())
}

fn millis(time: Duration) -> String {
    format!("{:.1} ms", time.as_secs_f64() * 1000.0)
}

fn show(timed: &Timed) -> String {
    format!("{} ±{:.0}%", millis(timed.median()), timed.spread() * 100.0)
}
