//! Embed tlang in a Rust host.
//!
//! ```ignore
//! let script = tlang::load("scripts")?;   // parse + type check, no code runs
//! ```

mod watch;

use std::path::Path;

use tlang_check::ty::Ty;

pub use tlang_syntax::{Diagnostic, SourceMap, format, format_markdown, render};

pub use tlang_check::Program;
pub use tlang_macros::{Enum, Opaque, Script, Sig, Union, host_api};
pub use tlang_vm::{
    Callback, Codecs, Completer, FieldInfo, FromValue, IntoValue, Migration, NativeCx, NativeDef,
    Natives, RuntimeError, SerialError, SigInfo, SigShape, Signature, Task, TaskValue, TlArgs,
    TlRet, TlType, TypeDecls, TypeInfo, Value, Vm, collect_cycles, function_seeds, migrate,
    prelude_source, tracked_sigs,
};
pub use watch::Watcher;

/// How a host drives its scripts: the function that builds the state, and
/// the functions it then calls with that state first.
pub struct Entry<'a> {
    pub init: &'a str,
    pub calls: &'a [Call<'a>],
}

/// A function the host calls with the state, then `args`: the tl types of
/// whatever else it passes, such as `["float"]` for a frame's elapsed time.
pub struct Call<'a> {
    pub name: &'a str,
    pub args: &'a [&'a str],
}

/// What [`Runtime::run_tests`] found: each test, and how it failed if it did.
#[derive(Default)]
pub struct TestReport {
    pub results: Vec<(String, Option<String>)>,
}

impl TestReport {
    pub fn passed(&self) -> bool {
        self.results.iter().all(|(_, failure)| failure.is_none())
    }
}

impl std::fmt::Display for TestReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (name, failure) in &self.results {
            let result = if failure.is_some() { "FAILED" } else { "ok" };
            writeln!(f, "test {name:?} ... {result}")?;
        }
        for (name, failure) in &self.results {
            if let Some(failure) = failure {
                write!(f, "\n---- {name:?} ----\n{failure}")?;
            }
        }
        let failed = self.results.iter().filter(|(_, f)| f.is_some()).count();
        let s = |n: usize| if n == 1 { "" } else { "s" };
        write!(
            f,
            "\n{} test{}: {} passed, {failed} failed\n",
            self.results.len(),
            s(self.results.len()),
            self.results.len() - failed
        )
    }
}

/// What a successful [`Runtime::reload`] did.
pub struct Reloaded {
    /// The state to carry on with: the old state migrated, or the new
    /// `init`'s if it couldn't be.
    pub state: Value,
    pub migration: Migration,
}

/// What a successful [`Runtime::reload_roots`] did.
pub struct ReloadedRoots {
    /// The roots to carry on with, in the order they were passed: the old
    /// ones migrated, or all the fresh ones if they couldn't be.
    pub roots: Vec<Value>,
    pub migration: Migration,
}

/// Why the host's `fresh` refused a reload in [`Runtime::reload_roots`]:
/// its own checks failed, or a script function it called did.
pub struct Failed {
    pub diagnostics: Vec<Diagnostic>,
}

impl From<RuntimeError> for Failed {
    fn from(error: RuntimeError) -> Self {
        Failed {
            diagnostics: vec![error.to_diagnostic()],
        }
    }
}

impl From<LoadError> for Failed {
    fn from(error: LoadError) -> Self {
        Failed {
            diagnostics: error.diagnostics,
        }
    }
}

/// A script directory that has been loaded and checked.
pub struct Script {
    pub sources: SourceMap,
    pub program: Program,
}

impl Script {
    /// Check the scripts have the entry points the host calls.
    pub fn check_entry(&self, entry: &Entry) -> Result<(), LoadError> {
        let diagnostics = entry_errors(&self.program, entry);
        if diagnostics.is_empty() {
            return Ok(());
        }
        Err(LoadError {
            sources: self.sources.clone(),
            diagnostics,
        })
    }

    /// Bind the scripts' externs to `natives` and evaluate constants.
    pub fn start<H>(self, natives: Natives<H>) -> Result<Runtime<H>, LoadError> {
        match Vm::new(self.program, natives) {
            Ok(vm) => Ok(Runtime {
                sources: self.sources,
                vm,
            }),
            Err(diagnostics) => Err(LoadError {
                sources: self.sources,
                diagnostics,
            }),
        }
    }
}

/// Loaded scripts, ready to call.
pub struct Runtime<H> {
    pub sources: SourceMap,
    pub vm: Vm<H>,
}

impl<H> Runtime<H> {
    pub fn call(
        &mut self,
        host: &mut H,
        func: &str,
        args: Vec<Value>,
    ) -> Result<Value, RuntimeError> {
        self.vm.call(host, func, args)
    }

    /// Load the scripts in `dir` again and switch to them, carrying `state`
    /// over (see [`migrate`] for how). Runs the new `entry.init` to build
    /// what the old state is copied onto.
    ///
    /// On any error (syntax, types, entry points, binding natives, or a
    /// runtime error in `init`) nothing changes: the old program keeps
    /// running and `state` is still its state.
    pub fn reload(
        &mut self,
        dir: impl AsRef<Path>,
        natives: Natives<H>,
        host: &mut H,
        entry: &Entry,
        state: &Value,
    ) -> Result<Reloaded, LoadError> {
        let roots = std::slice::from_ref(state);
        let reloaded = self.reload_roots(dir, natives, host, roots, |next, host| {
            let errors = entry_errors(next.vm.program(), entry);
            if !errors.is_empty() {
                return Err(Failed {
                    diagnostics: errors,
                });
            }
            Ok(vec![next.call(host, entry.init, Vec::new())?])
        })?;
        let [state] = <[Value; 1]>::try_from(reloaded.roots).expect("one root");
        Ok(Reloaded {
            state,
            migration: reloaded.migration,
        })
    }

    /// Load the scripts in `dir` again and switch to them, carrying over
    /// `roots`: every value of the old program the host holds. [`reload`]
    /// is this with one root built by `init`.
    ///
    /// `fresh` builds what the roots are copied onto, one value of the new
    /// program for each root in the same order, by calling the new
    /// program's functions or [`Vm::new_sig`]. It's also where the host
    /// checks the new program has what it calls. The roots migrate together
    /// (see [`migrate`]), so an object two of them reach is still one
    /// object, and if any can't be carried over the host gets all the
    /// fresh values instead.
    ///
    /// On any error (syntax, types, binding natives, or `fresh` failing)
    /// nothing changes: the old program keeps running and `roots` are still
    /// its state.
    ///
    /// [`reload`]: Runtime::reload
    pub fn reload_roots(
        &mut self,
        dir: impl AsRef<Path>,
        natives: Natives<H>,
        host: &mut H,
        roots: &[Value],
        fresh: impl FnOnce(&mut Runtime<H>, &mut H) -> Result<Vec<Value>, Failed>,
    ) -> Result<ReloadedRoots, LoadError> {
        // The functions the roots hold stay callable, even if the code that
        // stored them is gone.
        let mut seeds = Vec::new();
        for root in roots {
            for seed in tlang_vm::function_seeds(self.vm.program(), root) {
                if !seeds.contains(&seed) {
                    seeds.push(seed);
                }
            }
        }
        let script = load_seeded(dir, &seeds)?;
        let mut next = script.start(natives)?;
        let fresh = match fresh(&mut next, host) {
            Ok(fresh) => fresh,
            Err(failed) => {
                return Err(LoadError {
                    diagnostics: failed.diagnostics,
                    sources: next.sources,
                });
            }
        };
        if fresh.len() != roots.len() {
            return Err(LoadError {
                diagnostics: vec![Diagnostic::error(format!(
                    "the host passed {} roots to reload but built {} fresh values",
                    roots.len(),
                    fresh.len()
                ))],
                sources: next.sources,
            });
        }
        let migration = migrate(self.vm.program(), &mut next.vm, roots, fresh.clone());
        let roots = migration.roots.clone().unwrap_or(fresh);
        // The host's threads never notice a reload: their tasks carry on
        // in the new program.
        next.vm.adopt_tasks(&mut self.vm);
        *self = next;
        Ok(ReloadedRoots { roots, migration })
    }

    /// How many tasks the host handed to scripts are still running (see
    /// [`Task`]), counting those no script holds any more.
    pub fn tasks_running(&self) -> usize {
        self.vm.tasks_running()
    }

    /// Block until no task is running. A task that failed is the runtime
    /// error it would be on the next call.
    pub fn wait_tasks(&mut self) -> Result<(), RuntimeError> {
        self.vm.wait_tasks()
    }

    /// Cancel every task still running, before restarting from a fresh
    /// `init`. Dropping the runtime does the same.
    pub fn cancel_tasks(&mut self) {
        self.vm.cancel_tasks()
    }

    /// Call a function a native was given (see [`Callback`]).
    pub fn call_callback<A: TlArgs, R: TlRet>(
        &mut self,
        host: &mut H,
        callback: &Callback<A, R>,
        args: Vec<Value>,
    ) -> Result<Value, RuntimeError> {
        self.vm.call_callback(host, callback, args)
    }

    /// Run every `test` block whose name contains `filter`, each on its own.
    pub fn run_tests(&mut self, host: &mut H, filter: &str) -> TestReport {
        let mut report = TestReport::default();
        for name in self.vm.tests() {
            if !name.contains(filter) {
                continue;
            }
            let failure = match self.vm.run_test(host, &name) {
                Ok(()) => None,
                Err(error) => Some(self.render_error(&error)),
            };
            report.results.push((name, failure));
        }
        report
    }

    /// A runtime error rendered with source snippets.
    pub fn render_error(&self, error: &RuntimeError) -> String {
        render(&error.to_diagnostic(), &self.sources)
    }
}

/// Errors from loading a script directory, with the sources needed to render them.
pub struct LoadError {
    pub sources: SourceMap,
    pub diagnostics: Vec<Diagnostic>,
}

impl LoadError {
    /// Every diagnostic rendered with source snippets, separated by blank lines.
    pub fn render(&self) -> String {
        self.diagnostics
            .iter()
            .map(|d| render(d, &self.sources))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Problems with `entry` in `program`: missing functions, or ones the host
/// can't call with the state.
fn entry_errors(program: &Program, entry: &Entry) -> Vec<Diagnostic> {
    use tlang_check::decls::Decl;
    use tlang_syntax::Label;

    let decls = &program.decls;
    let func = |name: &str| match decls.names.get(name) {
        Some(Decl::Func(id)) => Some(&decls.funcs[id.index()]),
        _ => None,
    };
    let mut errors = Vec::new();
    let Some(init) = func(entry.init) else {
        errors.push(Diagnostic::error(format!(
            "no `func {}`: the host calls it to start",
            entry.init
        )));
        return errors;
    };
    let state = &init.ret;
    if !init.params.is_empty() || !matches!(state, Ty::Sig(_)) {
        errors.push(
            Diagnostic::error(format!(
                "`{}` must take nothing and return a sig: the host calls it to start",
                entry.init
            ))
            .with_label(Label::primary(init.span, "")),
        );
        return errors;
    }
    let state_name = decls.ty_name(state);
    for call in entry.calls {
        let name = call.name;
        let mut params = format!("one `{state_name}`, the state `{}` returns", entry.init);
        for arg in call.args {
            params += &format!(", then a `{arg}`");
        }
        let wanted = format!("`{name}` must take {params}");
        let fits = |f: &tlang_check::decls::FuncDef| {
            f.params.len() == 1 + call.args.len()
                && f.params[0].ty == *state
                && f.params[1..]
                    .iter()
                    .zip(call.args)
                    .all(|(p, arg)| decls.ty_name(&p.ty) == *arg)
        };
        match func(name) {
            None => errors.push(
                Diagnostic::error(format!("no `func {name}`: the host calls it")).with_note(wanted),
            ),
            Some(f) if !fits(f) => {
                errors.push(Diagnostic::error(wanted).with_label(Label::primary(f.span, "")))
            }
            Some(_) => {}
        }
    }
    errors
}

/// Load every `.tl` file in `dir`, parse and type check the whole program.
pub fn load(dir: impl AsRef<Path>) -> Result<Script, LoadError> {
    load_seeded(dir, &[])
}

/// [`load`], with function values a reload carries over (see
/// [`tlang_check::check_seeded`]).
fn load_seeded(
    dir: impl AsRef<Path>,
    seeds: &[tlang_check::ValueSeed],
) -> Result<Script, LoadError> {
    let mut sources = SourceMap::default();
    let mut diagnostics = Vec::new();

    let mut paths: Vec<_> = match std::fs::read_dir(dir.as_ref()) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|ext| ext == "tl"))
            .collect(),
        Err(err) => {
            diagnostics.push(Diagnostic::error(format!(
                "can't read {}: {err}",
                dir.as_ref().display()
            )));
            return Err(LoadError {
                sources,
                diagnostics,
            });
        }
    };
    paths.sort();
    for path in paths {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                sources.add(path, text);
            }
            Err(err) => diagnostics.push(Diagnostic::error(format!(
                "can't read {}: {err}",
                path.display()
            ))),
        }
    }

    check_sources(sources, diagnostics, seeds)
}

/// Parse and type check a program held in memory: `name` is the file name
/// its errors give. For hosts with tl built into the binary, such as the
/// declarations of their own data files.
pub fn load_source(name: &str, text: &str) -> Result<Script, LoadError> {
    let mut sources = SourceMap::default();
    sources.add(name, text.to_string());
    check_sources(sources, Vec::new(), &[])
}

/// Parse and type check every file in `sources`, after `diagnostics` from
/// reading them.
fn check_sources(
    sources: SourceMap,
    mut diagnostics: Vec<Diagnostic>,
    seeds: &[tlang_check::ValueSeed],
) -> Result<Script, LoadError> {
    let mut files = Vec::new();
    for file in sources.files() {
        let (ast, errs) = tlang_syntax::parse(file, &sources);
        files.push(ast);
        diagnostics.extend(errs);
    }
    if !diagnostics.is_empty() {
        return Err(LoadError {
            sources,
            diagnostics,
        });
    }

    match tlang_check::check_seeded(&files, seeds) {
        Ok(program) => Ok(Script { sources, program }),
        Err(errs) => Err(LoadError {
            sources,
            diagnostics: errs,
        }),
    }
}
