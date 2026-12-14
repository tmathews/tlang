use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use tlang_check::Program;
use tlang_check::decls::Decl;
use tlang_check::ty::{SigId, Ty};
use tlang_syntax::{Diagnostic, Label, Span};

use crate::bytecode::{ASSERT_OPS, Module, Op, Reg};
use crate::compile::compile;
use crate::native::{Callback, NativeCx, NativeDef, SigShape, Signature, TlArgs, TlRet, TlType};
use crate::task::{TaskObj, Tasks};
use crate::value::{ListObj, MapData, MapKey, MapObj, SigObj, UNASSIGNED, Unowned, Value};
use crate::{FromValue, IntoValue};

/// Deepest call nesting before a script is stopped.
const MAX_FRAMES: usize = 10_000;

pub type NativeFn<H> = Box<dyn Fn(&mut H, &NativeCx, &[Value]) -> Result<Value, String>>;

/// Host implementations of `extern func`s, by name.
pub struct Natives<H> {
    /// With its signature when typed (`define`), checked against the
    /// scripts' declaration when the VM starts.
    map: HashMap<String, (NativeFn<H>, Option<Signature>)>,
    /// Sigs the natives declare, checked against the scripts' at startup.
    sigs: Vec<SigShape>,
    /// Bind externs with no native to a stub that fails when called.
    allow_missing: bool,
}

impl<H> Default for Natives<H> {
    fn default() -> Self {
        Natives {
            map: HashMap::new(),
            sigs: Vec::new(),
            allow_missing: false,
        }
    }
}

impl<H> Natives<H> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `f` as the implementation of `extern func name`. Return
    /// `Value::Unit` from functions with no return type.
    pub fn add(
        &mut self,
        name: &str,
        f: impl Fn(&mut H, &[Value]) -> Result<Value, String> + 'static,
    ) -> &mut Self {
        self.map.insert(
            name.to_string(),
            (
                Box::new(move |h: &mut H, _: &NativeCx, a: &[Value]| f(h, a)),
                None,
            ),
        );
        self
    }

    /// Let externs the host doesn't implement through: calling one is a
    /// runtime error. For running tests without the host (`tlang test`).
    pub fn allow_missing(&mut self) -> &mut Self {
        self.allow_missing = true;
        self
    }

    /// Register a typed native, as `#[tlang::host_api]` describes it.
    pub fn define(&mut self, def: NativeDef<H>) -> &mut Self
    where
        H: 'static,
    {
        let signature = def.signature();
        for shape in &def.types.sigs {
            if !self.sigs.contains(shape) {
                self.sigs.push(shape.clone());
            }
        }
        self.map
            .insert(def.name.to_string(), (Box::new(def.call), Some(signature)));
        self
    }
}

/// A script stopped by an error at runtime.
#[derive(Debug)]
pub struct RuntimeError {
    pub message: String,
    /// Extra lines explaining the error, shown as notes.
    pub notes: Vec<String>,
    /// Innermost first: the failing location, then each call site.
    pub trace: Vec<(String, Span)>,
}

impl RuntimeError {
    /// As a diagnostic: the failing location, then where each function on
    /// the stack was called from.
    pub fn to_diagnostic(&self) -> Diagnostic {
        // Recursion repeats the same call site; show each run once.
        let mut frames: Vec<(&str, Span, usize)> = Vec::new();
        for (func, span) in &self.trace {
            match frames.last_mut() {
                Some((f, s, count)) if *f == func && *s == *span => *count += 1,
                _ => frames.push((func, *span, 1)),
            }
        }
        const SHOWN: usize = 12;

        let mut diag = Diagnostic::error(self.message.clone());
        for note in &self.notes {
            diag = diag.with_note(note.clone());
        }
        let mut callee: Option<&str> = None;
        for (i, (func, span, count)) in frames.iter().take(SHOWN).enumerate() {
            let repeated = if *count > 1 {
                format!(" ({count} times)")
            } else {
                String::new()
            };
            diag = diag.with_label(match callee {
                None => Label::primary(*span, format!("in `{func}`{repeated}")),
                Some(called) if i > 0 => {
                    Label::secondary(*span, format!("`{called}` called from `{func}`{repeated}"))
                }
                Some(_) => unreachable!(),
            });
            callee = Some(func);
        }
        if self.trace.len() > 1 {
            let mut names: Vec<String> = frames
                .iter()
                .take(SHOWN)
                .map(|(f, _, count)| {
                    if *count > 1 {
                        format!("{f} ×{count}")
                    } else {
                        f.to_string()
                    }
                })
                .collect();
            if frames.len() > SHOWN {
                names.push(format!("… {} more", frames.len() - SHOWN));
            }
            diag = diag.with_note(format!("stack: {}", names.join(" ← ")));
        }
        diag
    }
}

struct Frame {
    func: u32,
    pc: usize,
    base: usize,
    /// One past its last register. A script's callee starts at its
    /// arguments, inside this; a call from the host starts here.
    top: usize,
    /// Register in the caller that receives the return value.
    ret: Reg,
}

/// Calls the extern of an index, for `Core::run`.
type CallNative<'a> = dyn FnMut(u32, &NativeCx, &[Value]) -> Result<Value, String> + 'a;

pub struct Vm<H> {
    core: Core,
    natives: Vec<NativeFn<H>>,
}

/// Everything of a `Vm` but the host's natives: what the interpreter loop
/// works on, whatever the host's type.
struct Core {
    /// Unique per VM, stamped on the sigs it makes.
    id: u32,
    program: Program,
    module: Module,
    consts: Vec<Value>,
    /// The frames' registers. It keeps the length it grew to; registers
    /// above the running frames hold no references (`Function::refs`), only
    /// numbers and the like left from earlier calls, which nothing reads
    /// before writing.
    regs: Vec<Value>,
    frames: Vec<Frame>,
    /// The host tasks handed to scripts and still running.
    tasks: Tasks,
}

impl<H> Vm<H> {
    /// Compile a checked program and bind its externs to `natives`.
    /// Evaluates every top-level constant.
    pub fn new(program: Program, mut natives: Natives<H>) -> Result<Self, Vec<Diagnostic>> {
        let mut bound = Vec::new();
        let mut errors = Vec::new();
        for def in &program.decls.externs {
            match natives.map.remove(&def.name) {
                Some((f, signature)) => {
                    if let Some(signature) = signature {
                        if let Some(diag) = check_signature(&program, def, &signature) {
                            errors.push(diag);
                        }
                    }
                    bound.push(f);
                }
                None if natives.allow_missing => {
                    bound.push(Box::new(|_: &mut H, _: &NativeCx, _: &[Value]| {
                        Err(
                            "not available here: it's the host's; run this from the host"
                                .to_string(),
                        )
                    }));
                }
                None => {
                    errors.push(
                        Diagnostic::error(format!(
                            "extern `{}` has no native implementation",
                            def.name
                        ))
                        .with_label(Label::primary(def.span, ""))
                        .with_note(
                            "the host must register every `extern func` the scripts declare",
                        ),
                    );
                    bound.push(Box::new(|_: &mut H, _: &NativeCx, _: &[Value]| {
                        Ok(Value::Unit)
                    }));
                }
            }
        }
        for shape in &natives.sigs {
            if let Some(diag) = check_sig_shape(&program, shape) {
                errors.push(diag);
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        let module = compile(&program);
        static NEXT_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let mut vm = Vm {
            core: Core {
                id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                program,
                module,
                consts: Vec::new(),
                regs: Vec::new(),
                frames: Vec::new(),
                tasks: Tasks::default(),
            },
            natives: bound,
        };
        vm.core.consts = vec![Value::Unit; vm.core.program.decls.consts.len()];
        // Constants can't call functions or natives, so no host is needed.
        let order = vm.core.module.const_order.clone();
        for id in order {
            let func = vm.core.module.const_inits[id as usize];
            let value = vm
                .execute(None, func, Vec::new())
                .map_err(|e| vec![e.to_diagnostic()])?;
            value.freeze();
            vm.core.consts[id as usize] = value;
        }
        Ok(vm)
    }

    pub fn program(&self) -> &Program {
        &self.core.program
    }

    /// Unique per VM: what its sigs are stamped with.
    pub(crate) fn id(&self) -> u32 {
        self.core.id
    }

    /// Call the script function `name` with its declared parameter types.
    pub fn call(
        &mut self,
        host: &mut H,
        name: &str,
        args: Vec<Value>,
    ) -> Result<Value, RuntimeError> {
        let entry_error = |message: String| RuntimeError {
            message,
            notes: Vec::new(),
            trace: Vec::new(),
        };
        let Some(Decl::Func(func)) = self.core.program.decls.names.get(name) else {
            return Err(entry_error(format!("no function named `{name}`")));
        };
        let def = &self.core.program.decls.funcs[func.index()];
        if args.len() != def.params.len() {
            return Err(entry_error(format!(
                "`{name}` takes {} arguments, the host passed {}",
                def.params.len(),
                args.len()
            )));
        }
        for (arg, param) in args.iter().zip(&def.params) {
            let foreign = matches!(arg, Value::Sig(obj) if obj.program != self.core.id);
            if foreign || !value_has_type(arg, &param.ty) {
                return Err(entry_error(format!(
                    "the host passed {arg:?} for `{name}`'s parameter `{} {}`",
                    param.name,
                    self.core.program.decls.ty_name(&param.ty)
                )));
            }
        }
        let instance = self
            .core
            .program
            .instance_of(name)
            .expect("every function has a declared-type instance");
        self.execute(Some(host), instance.0, args)
    }

    /// Read a field of a sig value by name, for hosts inspecting game state.
    pub fn field(&self, value: &Value, name: &str) -> Option<Value> {
        let Value::Sig(obj) = value else {
            return None;
        };
        let (index, _) = self.core.program.decls.sig(obj.sig).field(name)?;
        Some(obj.fields.borrow()[index as usize].clone())
    }

    /// Call a function a native was given. It's found by name and
    /// parameter types in the running program, so a callback stored before
    /// a hot reload calls the new code. An unassigned callback does nothing
    /// and returns its type's default.
    pub fn call_callback<A: TlArgs, R: TlRet>(
        &mut self,
        host: &mut H,
        callback: &Callback<A, R>,
        args: Vec<Value>,
    ) -> Result<Value, RuntimeError> {
        let error = |message: String| RuntimeError {
            message,
            notes: Vec::new(),
            trace: Vec::new(),
        };
        let func = match callback.target() {
            Some(name) => {
                // The version for the callback's own parameter types: the
                // checker made one for every function reaching an extern's
                // callback parameter.
                let params = A::tl_names();
                let program = &self.core.program;
                let found = program.instances.iter().position(|i| {
                    program.decls.funcs[i.func.index()].name == *name
                        && i.args
                            .iter()
                            .map(|t| program.decls.ty_name(t))
                            .eq(params.iter().cloned())
                });
                match found {
                    Some(i) => i as u32,
                    None => return Err(error(format!("the callback `{name}` no longer exists"))),
                }
            }
            None => {
                let ty = <Callback<A, R> as TlType>::tl_name();
                let default = self
                    .core
                    .module
                    .default_funcs
                    .iter()
                    .find(|(t, _)| self.core.program.decls.ty_name(t) == ty);
                match default {
                    Some((_, &func)) => func,
                    None if R::tl_ret().is_none() => return Ok(Value::Unit),
                    None => {
                        return Err(error(format!(
                            "an unassigned `{ty}` callback has no default to return"
                        )));
                    }
                }
            }
        };
        if args.len() != A::tl_names().len() {
            return Err(error(format!(
                "the host passed {} arguments to a callback taking {}",
                args.len(),
                A::tl_names().len()
            )));
        }
        self.execute(Some(host), func, args)
    }

    /// The names of the program's `test` blocks, in source order.
    pub fn tests(&self) -> Vec<String> {
        self.core
            .program
            .decls
            .tests
            .iter()
            .map(|t| t.name.clone())
            .collect()
    }

    /// Run the test named `name`.
    pub fn run_test(&mut self, host: &mut H, name: &str) -> Result<(), RuntimeError> {
        let Some(test) = self
            .core
            .program
            .decls
            .tests
            .iter()
            .find(|t| t.name == name)
        else {
            return Err(RuntimeError {
                message: format!("no test named {name:?}"),
                notes: Vec::new(),
                trace: Vec::new(),
            });
        };
        let func = test.func;
        let instance = self
            .core
            .program
            .instances
            .iter()
            .position(|i| i.func == func)
            .expect("every test is checked once");
        self.execute(Some(host), instance as u32, Vec::new())
            .map(|_| ())
    }

    /// How many of the tasks the host handed to scripts are still running,
    /// counting those no script holds any more: their work still finishes.
    pub fn tasks_running(&self) -> usize {
        self.core.tasks.running()
    }

    /// Block until no task is running: for a host that wants everything
    /// finished before it reloads or exits. A task that failed is the
    /// runtime error it would be on the next call.
    pub fn wait_tasks(&mut self) -> Result<(), RuntimeError> {
        self.core.tasks.wait();
        self.core.task_failure()
    }

    /// Cancel every task still running: what a restart from a fresh `init`
    /// does first. The host's work may carry on, but its results no longer
    /// go to scripts, and `get` on a task that was cancelled is a runtime
    /// error. Dropping the VM does the same.
    pub fn cancel_tasks(&mut self) {
        self.core.tasks.cancel();
    }

    /// Take over `old`'s running tasks, so they carry on across a reload
    /// instead of being cancelled when `old` is dropped.
    pub fn adopt_tasks<G>(&mut self, old: &mut Vm<G>) {
        self.core.tasks.adopt(&old.core.tasks);
    }

    /// Construct a sig with its defaults, for hosts building arguments.
    pub fn new_sig(&mut self, name: &str) -> Option<Value> {
        let Some(Decl::Sig(id)) = self.core.program.decls.names.get(name) else {
            return None;
        };
        self.new_sig_by_id(*id)
    }

    pub(crate) fn new_sig_by_id(&mut self, id: SigId) -> Option<Value> {
        let func = self.core.module.sig_inits[id.index()];
        self.execute(None, func, Vec::new()).ok()
    }

    /// A Rust value as a script value, as a native's return value becomes
    /// one: for a host passing its own data (a `tlang::Sig` struct) to
    /// [`Vm::to_text`] or a script.
    pub fn to_script<T: IntoValue>(&self, value: T) -> Value {
        value.into_value(&self.core.native_cx())
    }

    /// A script value as a Rust value, as a native's argument is read: for
    /// a host reading back what [`Vm::from_text`] built. The value must be
    /// of `T`'s tl type, which a value built against `T`'s declarations is.
    pub fn from_script<'a, T: FromValue<'a>>(&self, value: &'a Value) -> T {
        T::from_value(value, &self.core.native_cx())
    }

    /// A value as tl-ish text with sig and field names, for tests and
    /// debugging: `vec2(x: 1.0, y: 2.0)`. Shared objects are written in
    /// full each time they're reached, cycles as `...`.
    pub fn describe(&self, value: &Value) -> String {
        self.core.describe(value)
    }

    fn execute(
        &mut self,
        mut host: Option<&mut H>,
        func: u32,
        args: Vec<Value>,
    ) -> Result<Value, RuntimeError> {
        let entry_depth = self.core.frames.len();
        // A task that failed while no script was running stops them here,
        // on the host's next call.
        if entry_depth == 0 && host.is_some() {
            self.core.task_failure()?;
        }
        let base = self.core.frames.last().map_or(0, |f| f.top);
        let size = self.core.module.functions[func as usize].regs as usize;
        let top = base + size.max(args.len());
        if self.core.regs.len() < top {
            self.core.regs.resize(top, Value::Unit);
        }
        for (i, arg) in args.into_iter().enumerate() {
            self.core.regs[base + i] = arg;
        }
        self.core.frames.push(Frame {
            func,
            pc: 0,
            base,
            top,
            ret: 0,
        });

        let natives = &self.natives;
        let result = self.core.run(
            &mut |ext, cx, args| match host.as_deref_mut() {
                Some(host) => natives[ext as usize](host, cx, args),
                None => unreachable!("checked: constants and defaults don't call natives"),
            },
            entry_depth,
        );
        if result.is_err() {
            // Leave the VM usable for the next call.
            self.core.frames.truncate(entry_depth);
            self.core.regs.truncate(base);
            // A failure stops everything: a task that wasn't done never
            // will be, to scripts.
            self.core.tasks.cancel();
        }
        // Between the host's calls nothing is mid-update: a good time to
        // free cycles, once enough recursive sigs were made.
        if entry_depth == 0 && crate::gc::due() {
            crate::gc::collect();
        }
        result
    }
}

impl Core {
    fn native_cx(&self) -> NativeCx<'_> {
        NativeCx {
            program: &self.program,
            vm: self.id,
            tasks: &self.tasks,
        }
    }

    /// The runtime error of a task that failed and no script has found.
    /// It stops everything, like any other.
    fn task_failure(&self) -> Result<(), RuntimeError> {
        match self.tasks.failure(&self.native_cx()) {
            Some(message) => {
                self.tasks.cancel();
                Err(RuntimeError {
                    message,
                    notes: Vec::new(),
                    trace: Vec::new(),
                })
            }
            None => Ok(()),
        }
    }

    // `ready` and `get`, kept out of the interpreter loop: they take locks
    // and may block, and the loop's speed depends on what is inlined in it.

    #[inline(never)]
    fn task_ready(&self, task: &TaskObj) -> Result<bool, String> {
        task.ready(&self.native_cx())
    }

    #[inline(never)]
    fn task_get(&self, task: &TaskObj) -> Result<Value, String> {
        task.get(&self.native_cx())
    }

    fn describe(&self, value: &Value) -> String {
        let mut out = String::new();
        self.describe_into(value, &mut out, &mut Vec::new());
        out
    }

    fn describe_into(&self, value: &Value, out: &mut String, seen: &mut Vec<*const SigObj>) {
        match value {
            Value::Sig(obj) => {
                let def = self.program.decls.sig(obj.sig);
                if seen.contains(&Rc::as_ptr(obj)) {
                    out.push_str(&def.name);
                    out.push_str("(...)");
                    return;
                }
                seen.push(Rc::as_ptr(obj));
                out.push_str(&def.name);
                out.push('(');
                for (i, (field, v)) in def
                    .fields
                    .iter()
                    .zip(obj.fields.borrow().iter())
                    .enumerate()
                {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&field.name);
                    out.push_str(": ");
                    self.describe_into(v, out, seen);
                }
                out.push(')');
                seen.pop();
            }
            Value::List(list) => {
                out.push('[');
                for (i, v) in list.items.borrow().iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    self.describe_into(v, out, seen);
                }
                out.push(']');
            }
            Value::Map(map) => {
                let entries = map.entries.borrow();
                if entries.is_empty() {
                    out.push_str("[:]");
                    return;
                }
                out.push('[');
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    self.describe_into(&k.to_value(), out, seen);
                    out.push_str(": ");
                    self.describe_into(v, out, seen);
                }
                out.push(']');
            }
            Value::Task(task) => match task.value() {
                Some(Value::Unit) => out.push_str("task (done)"),
                Some(value) => {
                    out.push_str("task(");
                    self.describe_into(&value, out, seen);
                    out.push(')');
                }
                None if task.is_running() => out.push_str("task (running)"),
                None => out.push_str("task (cancelled)"),
            },
            Value::Func(UNASSIGNED) => out.push_str("func (unassigned)"),
            Value::Func(id) => {
                out.push_str("func ");
                out.push_str(&self.program.decls.funcs[*id as usize].name);
            }
            other => out.push_str(&format!("{other:?}")),
        }
    }

    fn trace(&self, frames: &[Frame]) -> Vec<(String, Span)> {
        frames
            .iter()
            .rev()
            .map(|f| {
                let func = &self.module.functions[f.func as usize];
                let pc =
                    f.pc.saturating_sub(1)
                        .min(func.spans.len().saturating_sub(1));
                (
                    func.name.clone(),
                    func.spans
                        .get(pc)
                        .copied()
                        .unwrap_or_else(|| Span::new(Default::default(), 0, 0)),
                )
            })
            .collect()
    }

    /// Run the top frame until it returns. `native` calls an extern by
    /// its index: the one thing here that depends on the host's type, kept
    /// behind a pointer so that this loop is compiled once, not once per
    /// host. Its speed depends on where the compiler happens to place it,
    /// and every host and `tlang bench` should get the same one.
    fn run(&mut self, native: &mut CallNative, entry_depth: usize) -> Result<Value, RuntimeError> {
        // The running frame's position, kept here rather than in its
        // `Frame`, which is only brought up to date on a call or an error.
        let frame = self.frames.last().expect("running with a frame");
        let mut base = frame.base;
        let mut code: &[Op] = &self.module.functions[frame.func as usize].code;
        // The registers, read and written through this pointer without
        // bounds checks. Nothing else in the loop borrows `self.regs`'s
        // items, and it's taken again when a call grows the `Vec`.
        //
        // SAFETY, for every `unsafe` in this function: the compiler numbers
        // a function's registers below `Function::regs`, and a frame is
        // only entered with `base + regs` inside `self.regs`; it ends every
        // function with a return and jumps only to instructions; and its
        // instructions are typed, so a register read as an int holds one.
        // Debug builds assert each of these. It also reads a register
        // holding an unowned reference only while the object is held
        // elsewhere (`FnCompiler::inside`), which nothing here can check.
        let mut regs: *mut Value = self.regs.as_mut_ptr();
        // The running frame's first register and its next instruction, as
        // pointers: an operand is then one add away, not an index to add to
        // a base to add to the `Vec`'s start.
        let mut fp: *mut Value = unsafe { regs.add(base) };
        let mut ip: *const Op = unsafe { code.as_ptr().add(frame.pc) };

        // The index of the next instruction, for a `Frame` or an error.
        macro_rules! pc {
            () => {
                unsafe { ip.offset_from(code.as_ptr()) as usize }
            };
        }
        macro_rules! jump {
            ($t:expr) => {{
                debug_assert!(($t as usize) < code.len(), "jump out of the function");
                ip = unsafe { code.as_ptr().add($t as usize) }
            }};
        }

        macro_rules! fail {
            ($($arg:tt)*) => {{
                self.frames.last_mut().expect("running with a frame").pc = pc!();
                return Err(RuntimeError {
                    message: format!($($arg)*),
                    notes: Vec::new(),
                    trace: self.trace(&self.frames[entry_depth..]),
                })
            }};
        }

        loop {
            debug_assert!(pc!() < code.len(), "ran off the end of a function");
            let op = unsafe { &*ip };
            ip = unsafe { ip.add(1) };

            macro_rules! at {
                ($r:expr) => {{
                    let i = $r as usize;
                    debug_assert!(base + i < self.regs.len(), "register out of range");
                    i
                }};
            }
            // A register to read, and to write.
            macro_rules! reg {
                ($r:expr) => {
                    *unsafe { &*fp.add(at!($r)) }
                };
            }
            macro_rules! slot {
                ($r:expr) => {
                    unsafe { &mut *fp.add(at!($r)) }
                };
            }
            // Where typed bytecode can't get to: checked in debug builds.
            macro_rules! typed {
                () => {
                    if cfg!(debug_assertions) {
                        unreachable!("typed bytecode")
                    } else {
                        unsafe { std::hint::unreachable_unchecked() }
                    }
                };
            }
            macro_rules! int {
                ($r:expr) => {
                    match &reg!($r) {
                        Value::Int(v) => *v,
                        _ => typed!(),
                    }
                };
            }
            macro_rules! float {
                ($r:expr) => {
                    match &reg!($r) {
                        Value::Float(v) => *v,
                        _ => typed!(),
                    }
                };
            }
            macro_rules! boolean {
                ($r:expr) => {
                    match &reg!($r) {
                        Value::Bool(v) => *v,
                        _ => typed!(),
                    }
                };
            }
            macro_rules! string {
                ($r:expr) => {
                    match &reg!($r) {
                        Value::Str(v) => v,
                        _ => typed!(),
                    }
                };
            }
            macro_rules! map {
                ($r:expr) => {
                    match &reg!($r) {
                        Value::Map(m) => &**m,
                        Value::MapRef(m) => unsafe { m.get() },
                        _ => typed!(),
                    }
                };
            }
            macro_rules! list {
                ($r:expr) => {
                    match &reg!($r) {
                        Value::List(l) => &**l,
                        Value::ListRef(l) => unsafe { l.get() },
                        _ => typed!(),
                    }
                };
            }
            macro_rules! sig {
                ($r:expr) => {
                    match &reg!($r) {
                        Value::Sig(s) => &**s,
                        Value::SigRef(s) => unsafe { s.get() },
                        _ => typed!(),
                    }
                };
            }
            // Write a number or bool. When the register already holds one
            // of the same kind, only its payload changes: nothing to drop,
            // and no whole `Value` built and copied in.
            macro_rules! set {
                ($r:expr, $kind:ident, $v:expr) => {{
                    let v = $v;
                    match slot!($r) {
                        Value::$kind(slot) => *slot = v,
                        slot => store(slot, Value::$kind(v)),
                    }
                }};
            }
            macro_rules! put {
                ($r:expr, $v:expr) => {{
                    let v = $v;
                    store(slot!($r), v)
                }};
            }
            macro_rules! checked {
                ($dst:expr, $a:expr, $b:expr, $method:ident, $what:literal) => {{
                    // The operands are read again for the message: named
                    // in it from here, they would be kept on the stack on
                    // the way to every result.
                    match int!($a).$method(int!($b)) {
                        Some(v) => set!($dst, Int, v),
                        None if int!($b) == 0 && $what != "overflow" => {
                            fail!("division by zero")
                        }
                        None => fail!("integer overflow: {} {} {}", int!($a), $what, int!($b)),
                    }
                }};
            }
            macro_rules! mutable {
                ($list:expr) => {
                    if $list.frozen.get() {
                        fail!("can't change a constant list or map")
                    }
                };
            }
            macro_rules! index {
                ($i:expr, $len:expr) => {{
                    let i = $i;
                    if i < 0 || i as usize >= $len {
                        fail!("index {i} is out of bounds for a list of length {}", $len)
                    }
                    i as usize
                }};
            }

            match *op {
                Op::Int(d, v) => set!(d, Int, v),
                Op::Float(d, v) => set!(d, Float, v),
                Op::Bool(d, v) => set!(d, Bool, v),
                Op::Str(d, s) => put!(d, Value::Str(self.module.strings[s as usize].clone())),
                Op::Variant(d, v) => put!(d, Value::Enum(v)),
                Op::Const(d, c) => {
                    let v = Read::of(&self.consts[c as usize]);
                    write(slot!(d), v);
                }
                Op::Move(d, s) => {
                    let v = Read::of(&reg!(s));
                    write(slot!(d), v);
                }

                Op::AddI(d, a, b) => checked!(d, a, b, checked_add, "+"),
                Op::SubI(d, a, b) => checked!(d, a, b, checked_sub, "-"),
                Op::MulI(d, a, b) => checked!(d, a, b, checked_mul, "*"),
                Op::DivI(d, a, b) => checked!(d, a, b, checked_div, "/"),
                Op::RemI(d, a, b) => checked!(d, a, b, checked_rem, "%"),
                Op::AddF(d, a, b) => set!(d, Float, float!(a) + float!(b)),
                Op::SubF(d, a, b) => set!(d, Float, float!(a) - float!(b)),
                Op::MulF(d, a, b) => set!(d, Float, float!(a) * float!(b)),
                Op::DivF(d, a, b) => set!(d, Float, float!(a) / float!(b)),
                Op::Concat(d, a, b) => {
                    let s = format!("{}{}", string!(a), string!(b));
                    put!(d, Value::Str(s.into()));
                }
                Op::AddIK(d, a, k) => match int!(a).checked_add(k as i64) {
                    Some(v) => set!(d, Int, v),
                    None if k < 0 => fail!("integer overflow: {} - {}", int!(a), -(k as i64)),
                    None => fail!("integer overflow: {} + {k}", int!(a)),
                },
                Op::NegI(d, a) => match int!(a).checked_neg() {
                    Some(v) => set!(d, Int, v),
                    None => fail!("integer overflow: -({})", int!(a)),
                },
                Op::NegF(d, a) => set!(d, Float, -float!(a)),
                Op::Not(d, a) => set!(d, Bool, !boolean!(a)),
                Op::LenList(d, a) => {
                    let len = list!(a).items.borrow().len();
                    set!(d, Int, len as i64);
                }
                Op::LenStr(d, a) => set!(d, Int, string!(a).len() as i64),

                Op::Eq(d, a, b) => set!(d, Bool, reg!(a).same(&reg!(b))),
                Op::Ne(d, a, b) => set!(d, Bool, !reg!(a).same(&reg!(b))),
                Op::LtI(d, a, b) => set!(d, Bool, int!(a) < int!(b)),
                Op::LeI(d, a, b) => set!(d, Bool, int!(a) <= int!(b)),
                Op::LtF(d, a, b) => set!(d, Bool, float!(a) < float!(b)),
                Op::LeF(d, a, b) => set!(d, Bool, float!(a) <= float!(b)),
                Op::LtS(d, a, b) => set!(d, Bool, string!(a) < string!(b)),
                Op::LeS(d, a, b) => set!(d, Bool, string!(a) <= string!(b)),

                Op::IntToFloat(d, a) => set!(d, Float, int!(a) as f64),
                // Saturates out-of-range values; NaN becomes 0.
                Op::FloatToInt(d, a) => set!(d, Int, float!(a) as i64),
                Op::EnumToInt(d, a) => {
                    let Value::Enum(v) = reg!(a) else { typed!() };
                    set!(d, Int, v as i64);
                }
                Op::ToStr(d, a) => {
                    let s = match &reg!(a) {
                        Value::Int(v) => v.to_string(),
                        Value::Float(v) => format!("{v:?}"),
                        Value::Bool(v) => v.to_string(),
                        _ => typed!(),
                    };
                    put!(d, Value::Str(s.into()));
                }
                Op::EnumToStr(d, a, e) => {
                    let Value::Enum(v) = reg!(a) else { typed!() };
                    put!(
                        d,
                        Value::Str(self.module.enum_variants[e as usize][v as usize].clone())
                    );
                }

                Op::Jump(t) => jump!(t),
                Op::JumpIf(c, t) => {
                    if boolean!(c) {
                        jump!(t);
                    }
                }
                Op::JumpIfNot(c, t) => {
                    if !boolean!(c) {
                        jump!(t);
                    }
                }
                Op::JumpUnlessLtI(a, b, t) => {
                    if int!(a) >= int!(b) {
                        jump!(t);
                    }
                }
                Op::JumpUnlessLeI(a, b, t) => {
                    if int!(a) > int!(b) {
                        jump!(t);
                    }
                }
                // Unordered (a NaN) jumps, as `JumpIfNot` after `LtF` would.
                Op::JumpUnlessLtF(a, b, t) => {
                    if float!(a).partial_cmp(&float!(b)) != Some(Ordering::Less) {
                        jump!(t);
                    }
                }
                Op::JumpUnlessLeF(a, b, t) => {
                    if !matches!(
                        float!(a).partial_cmp(&float!(b)),
                        Some(Ordering::Less | Ordering::Equal)
                    ) {
                        jump!(t);
                    }
                }
                Op::ForLoop(i, end, t) => {
                    // Can't overflow: the counter was below `end`.
                    let next = int!(i) + 1;
                    set!(i, Int, next);
                    if next < int!(end) {
                        jump!(t);
                    }
                }
                Op::FuncRef(d, func) => put!(d, Value::Func(func)),
                Op::Call { .. } | Op::CallValue { .. } => {
                    let (dst, func, args, argc) = match *op {
                        Op::Call {
                            dst,
                            func,
                            args,
                            argc,
                        } => (dst, func, args, argc),
                        Op::CallValue {
                            dst,
                            callee,
                            args,
                            argc,
                            site,
                        } => {
                            let Value::Func(id) = reg!(callee) else {
                                typed!()
                            };
                            let table = &self.module.value_sites[site as usize];
                            let func = if id == UNASSIGNED {
                                Some(table.default)
                            } else {
                                table.entries.get(&id).copied()
                            };
                            let Some(func) = func else {
                                let name = self.program.decls.funcs[id as usize].name.clone();
                                fail!("internal error: no version of `{name}` for this call")
                            };
                            (dst, func, args, argc)
                        }
                        _ => unreachable!(),
                    };
                    if self.frames.len() - entry_depth >= MAX_FRAMES {
                        fail!("stack overflow: calls nested more than {MAX_FRAMES} deep");
                    }
                    self.frames.last_mut().expect("running with a frame").pc = pc!();
                    let callee_base = base + args as usize;
                    let size = self.module.functions[func as usize].regs as usize;
                    let top = callee_base + size.max(argc as usize);
                    if self.regs.len() < top {
                        self.regs.resize(top, Value::Unit);
                        regs = self.regs.as_mut_ptr();
                    }
                    self.frames.push(Frame {
                        func,
                        pc: 0,
                        base: callee_base,
                        top,
                        ret: dst,
                    });
                    base = callee_base;
                    code = &self.module.functions[func as usize].code;
                    fp = unsafe { regs.add(base) };
                    ip = code.as_ptr();
                }
                Op::CallExtern {
                    dst,
                    ext,
                    args,
                    argc,
                } => {
                    debug_assert!(base + (args + argc) as usize <= self.regs.len());
                    let values: Vec<Value> =
                        unsafe { std::slice::from_raw_parts(fp.add(args as usize), argc as usize) }
                            .to_vec();
                    let cx = self.native_cx();
                    match native(ext, &cx, &values) {
                        Ok(v) => put!(dst, v),
                        Err(message) => {
                            let name = &self.program.decls.externs[ext as usize].name;
                            fail!("`{name}` failed: {message}")
                        }
                    }
                }
                Op::Return(_) | Op::ReturnUnit => {
                    let value = match *op {
                        Op::Return(r) => std::mem::replace(slot!(r), Value::Unit),
                        _ => Value::Unit,
                    };
                    let frame = self.frames.pop().expect("returning from a frame");
                    for &r in &self.module.functions[frame.func as usize].refs {
                        store(slot!(r), Value::Unit);
                    }
                    if self.frames.len() == entry_depth {
                        return Ok(value);
                    }
                    let caller = self.frames.last().expect("caller frame");
                    base = caller.base;
                    code = &self.module.functions[caller.func as usize].code;
                    fp = unsafe { regs.add(base) };
                    ip = unsafe { code.as_ptr().add(caller.pc) };
                    store(slot!(frame.ret), value);
                }

                Op::Fail(m) => {
                    let message = string!(m).clone();
                    fail!("{message}")
                }
                Op::AssertFailed { lhs, rhs, op } => {
                    if op == 0 {
                        fail!("assertion failed")
                    }
                    let (l, r) = (reg!(lhs).clone(), reg!(rhs).clone());
                    let symbol = ASSERT_OPS[op as usize];
                    let (ld, rd) = (self.describe(&l), self.describe(&r));
                    let by_identity = matches!(
                        (&l, &r),
                        (Value::Sig(_), Value::Sig(_)) | (Value::List(_), Value::List(_))
                    );
                    if by_identity && ld == rd {
                        return Err(RuntimeError {
                            message: format!("assertion failed: {ld} {symbol} {rd}"),
                            notes: vec![
                                "these are two objects with the same contents: sigs and lists compare by identity"
                                    .to_string(),
                                "help: compare their fields instead".to_string(),
                            ],
                            trace: self.trace(&self.frames[entry_depth..]),
                        });
                    }
                    fail!("assertion failed: {ld} {symbol} {rd}")
                }
                Op::NewSig(d, sig, fields) => {
                    let obj = Rc::new(SigObj {
                        sig: SigId(sig),
                        program: self.id,
                        fields: RefCell::new(vec![Value::Unit; fields as usize]),
                    });
                    if self.program.decls.sig(SigId(sig)).recursive {
                        crate::gc::track(&obj);
                    }
                    put!(d, Value::Sig(obj));
                }
                Op::IsSig(d, obj, sig) => set!(d, Bool, sig!(obj).sig.0 == sig),
                Op::GetField(d, obj, field) => {
                    let v = Read::of(&sig!(obj).fields.borrow()[field as usize]);
                    write(slot!(d), v);
                }
                Op::GetFieldRef(d, obj, field) => {
                    let v = match unowned(&sig!(obj).fields.borrow()[field as usize]) {
                        Some(v) => v,
                        None => typed!(),
                    };
                    put!(d, v);
                }
                Op::SetField(obj, field, src) => {
                    let v = Read::of(&reg!(src));
                    write(&mut sig!(obj).fields.borrow_mut()[field as usize], v);
                }

                Op::NewList(d, first, count) => {
                    let items = (0..count as usize)
                        .map(|i| reg!(first as usize + i).clone())
                        .collect();
                    put!(
                        d,
                        Value::List(Rc::new(ListObj {
                            items: RefCell::new(items),
                            frozen: Cell::new(false),
                        }))
                    );
                }
                Op::Index(d, l, i) => {
                    let list = list!(l);
                    let items = list.items.borrow();
                    let i = index!(int!(i), items.len());
                    let v = Read::of(&items[i]);
                    drop(items);
                    write(slot!(d), v);
                }
                Op::IndexRef(d, l, i) => {
                    let items = list!(l).items.borrow();
                    let i = index!(int!(i), items.len());
                    let v = match unowned(&items[i]) {
                        Some(v) => v,
                        None => typed!(),
                    };
                    drop(items);
                    put!(d, v);
                }
                Op::SetIndex(l, i, src) => {
                    let list = list!(l);
                    mutable!(list);
                    let len = list.items.borrow().len();
                    let i = index!(int!(i), len);
                    let v = Read::of(&reg!(src));
                    write(&mut list.items.borrow_mut()[i], v);
                }
                Op::Slice(d, l, a, b) => {
                    let list = list!(l);
                    let items = list.items.borrow();
                    let (a, b) = (int!(a), int!(b));
                    if a < 0 || b < a || b as usize > items.len() {
                        fail!(
                            "slice {a}..{b} is out of bounds for a list of length {}",
                            items.len()
                        );
                    }
                    let slice = items[a as usize..b as usize].to_vec();
                    drop(items);
                    put!(d, Value::list(slice));
                }
                Op::Push(l, v) => {
                    let list = list!(l);
                    mutable!(list);
                    list.items.borrow_mut().push(reg!(v).clone());
                }
                Op::Insert(l, i, v) => {
                    let list = list!(l);
                    mutable!(list);
                    let len = list.items.borrow().len();
                    let i = int!(i);
                    if i < 0 || i as usize > len {
                        fail!("can't insert at {i} in a list of length {len}");
                    }
                    list.items.borrow_mut().insert(i as usize, reg!(v).clone());
                }
                Op::Remove(d, l, i) => {
                    let list = list!(l);
                    mutable!(list);
                    let len = list.items.borrow().len();
                    let i = index!(int!(i), len);
                    let v = list.items.borrow_mut().remove(i);
                    put!(d, v);
                }
                Op::Append(l, f) => {
                    let (list, from) = (list!(l), list!(f));
                    mutable!(list);
                    mutable!(from);
                    if !std::ptr::eq(list, from) {
                        let moved = std::mem::take(&mut *from.items.borrow_mut());
                        list.items.borrow_mut().extend(moved);
                    }
                }
                Op::CheckLen(l, len) => {
                    let now = list!(l).items.borrow().len() as i64;
                    let was = int!(len);
                    if now != was {
                        fail!("list changed length while looping over it (from {was} to {now})");
                    }
                }

                Op::NewMap(d, first, count) => {
                    let mut data = MapData::default();
                    for i in 0..count as usize {
                        let key = MapKey::from_value(&reg!(first as usize + 2 * i));
                        data.insert(key, reg!(first as usize + 2 * i + 1).clone());
                    }
                    put!(
                        d,
                        Value::Map(Rc::new(MapObj {
                            entries: RefCell::new(data),
                            frozen: Cell::new(false),
                        }))
                    );
                }
                Op::MapGet(d, m, k) => {
                    let entries = map!(m).entries.borrow();
                    let found = match &reg!(k) {
                        Value::Int(k) => entries.get_int(*k),
                        key => entries.get(&MapKey::from_value(key)),
                    }
                    .map(Read::of);
                    drop(entries);
                    match found {
                        Some(v) => write(slot!(d), v),
                        None => {
                            let shown = self.describe(&reg!(k));
                            fail!("no key {shown} in the map")
                        }
                    }
                }
                Op::MapSet(m, k, v) => {
                    let map = map!(m);
                    mutable!(map);
                    let value = reg!(v).clone();
                    let mut entries = map.entries.borrow_mut();
                    match &reg!(k) {
                        Value::Int(k) => entries.insert_int(*k, value),
                        key => entries.insert(MapKey::from_value(key), value),
                    }
                }
                Op::MapRemove(d, m, k) => {
                    let map = map!(m);
                    mutable!(map);
                    let key = MapKey::from_value(&reg!(k));
                    let removed = map.entries.borrow_mut().remove(&key);
                    match removed {
                        Some(v) => put!(d, v),
                        None => {
                            let shown = self.describe(&key.to_value());
                            fail!("no key {shown} to remove from the map")
                        }
                    }
                }
                Op::MapHas(d, k, m) => {
                    let entries = map!(m).entries.borrow();
                    let has = match &reg!(k) {
                        Value::Int(k) => entries.get_int(*k).is_some(),
                        key => entries.contains(&MapKey::from_value(key)),
                    };
                    drop(entries);
                    set!(d, Bool, has);
                }
                Op::ListHas(d, item, l) => {
                    let needle = reg!(item).clone();
                    let has = list!(l).items.borrow().iter().any(|v| v.same(&needle));
                    set!(d, Bool, has);
                }
                Op::LenMap(d, m) => {
                    let len = map!(m).entries.borrow().len();
                    set!(d, Int, len as i64);
                }
                Op::MapKeyAt(d, m, i) => {
                    let key = map!(m)
                        .entries
                        .borrow()
                        .entry(int!(i) as usize)
                        .0
                        .to_value();
                    put!(d, key);
                }
                Op::MapValueAt(d, m, i) => {
                    let value = Read::of(&map!(m).entries.borrow().entry(int!(i) as usize).1);
                    write(slot!(d), value);
                }
                Op::CheckMapLen(m, len) => {
                    let now = map!(m).entries.borrow().len() as i64;
                    let was = int!(len);
                    if now != was {
                        fail!("map changed size while looping over it (from {was} to {now})");
                    }
                }
                Op::NewTask(d, v) => {
                    let value = reg!(v).clone();
                    put!(d, Value::Task(TaskObj::done(value)));
                }
                Op::NewTaskUnit(d) => put!(d, Value::Task(TaskObj::done(Value::Unit))),
                Op::TaskReady(d, t) => {
                    let Value::Task(task) = &reg!(t) else {
                        typed!()
                    };
                    match self.task_ready(task) {
                        Ok(ready) => set!(d, Bool, ready),
                        Err(message) => fail!("{message}"),
                    }
                }
                Op::TaskGet(d, t) => {
                    let Value::Task(task) = &reg!(t) else {
                        typed!()
                    };
                    match self.task_get(task) {
                        Ok(value) => put!(d, value),
                        Err(message) => fail!("{message}"),
                    }
                }
            }
        }
    }
}

/// Store a value in a register or field. The old value is dropped only
/// when it holds a reference; the rest have nothing to free, and leaving
/// the drop out of the common case keeps it inline.
#[inline(always)]
fn store(slot: &mut Value, value: Value) {
    let old = std::mem::replace(slot, value);
    if old.is_ref() {
        drop(old);
    } else {
        std::mem::forget(old);
    }
}

/// A sig, list or map as a reference that doesn't hold it.
#[inline(always)]
fn unowned(value: &Value) -> Option<Value> {
    match value {
        Value::Sig(o) => Some(Value::SigRef(Unowned::of(o))),
        Value::List(o) => Some(Value::ListRef(Unowned::of(o))),
        Value::Map(o) => Some(Value::MapRef(Unowned::of(o))),
        _ => None,
    }
}

/// A value read to be copied into a register or field, with numbers and
/// bools apart from the rest: written over one of their own kind, only the
/// payload changes (`write`), as in `set!`.
enum Read {
    Int(i64),
    Float(f64),
    Bool(bool),
    Other(Value),
}

impl Read {
    #[inline(always)]
    fn of(value: &Value) -> Read {
        match value {
            Value::Int(v) => Read::Int(*v),
            Value::Float(v) => Read::Float(*v),
            Value::Bool(v) => Read::Bool(*v),
            other => Read::Other(other.clone()),
        }
    }
}

/// Copy a value read with `Read::of` into a register or field.
#[inline(always)]
fn write(slot: &mut Value, value: Read) {
    match (slot, value) {
        (Value::Int(a), Read::Int(b)) => *a = b,
        (Value::Float(a), Read::Float(b)) => *a = b,
        (Value::Bool(a), Read::Bool(b)) => *a = b,
        (slot, Read::Int(v)) => store(slot, Value::Int(v)),
        (slot, Read::Float(v)) => store(slot, Value::Float(v)),
        (slot, Read::Bool(v)) => store(slot, Value::Bool(v)),
        (slot, Read::Other(v)) => store(slot, v),
    }
}

/// A diagnostic if the scripts declare `extern func` differently from the
/// native the host registered: the prelude is out of date with the host.
fn check_signature(
    program: &Program,
    def: &tlang_check::decls::ExternDef,
    native: &Signature,
) -> Option<Diagnostic> {
    let decls = &program.decls;
    let declared = Signature {
        params: def.params.iter().map(|p| decls.ty_name(&p.ty)).collect(),
        ret: (def.ret != Ty::Unit).then(|| decls.ty_name(&def.ret)),
    };
    if declared == *native {
        return None;
    }
    let show = |s: &Signature| {
        let ret = s.ret.as_ref().map_or(String::new(), |r| format!(" {r}"));
        format!("({}){ret}", s.params.join(", "))
    };
    Some(
        Diagnostic::error(format!(
            "extern `{}` doesn't match the host's native",
            def.name
        ))
        .with_label(Label::primary(
            def.span,
            format!("declared as {}", show(&declared)),
        ))
        .with_note(format!(
            "the host implements `{}{}`",
            def.name,
            show(native)
        ))
        .with_note("help: regenerate the prelude from the host's natives"),
    )
}

/// A diagnostic if the scripts' sig of a host sig's name has other fields
/// than the Rust struct: natives would read them from the wrong slots.
fn check_sig_shape(program: &Program, shape: &SigShape) -> Option<Diagnostic> {
    let decls = &program.decls;
    let Some(Decl::Sig(id)) = decls.names.get(&shape.name) else {
        // Not declared at all: only reachable if no extern uses it.
        return None;
    };
    let def = decls.sig(*id);
    let declared: Vec<(String, String)> = def
        .fields
        .iter()
        .map(|f| (f.name.clone(), decls.ty_name(&f.ty)))
        .collect();
    if declared == shape.fields {
        return None;
    }
    let show = |fields: &[(String, String)]| {
        fields
            .iter()
            .map(|(n, t)| format!("{n} {t}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    Some(
        Diagnostic::error(format!("sig `{}` doesn't match the host's", shape.name))
            .with_label(Label::primary(
                def.span,
                format!("declared with {}", show(&declared)),
            ))
            .with_note(format!(
                "the host's `{}` has {}",
                shape.name,
                show(&shape.fields)
            ))
            .with_note("help: regenerate the prelude from the host's natives"),
    )
}

/// Whether a host-supplied value fits a parameter type: exactly for a sig
/// (a state from another program, or another sig, is refused), shallowly
/// for the rest.
fn value_has_type(value: &Value, ty: &Ty) -> bool {
    if let (Value::Sig(obj), Ty::Sig(id)) = (value, ty) {
        return obj.sig == *id;
    }
    matches!(
        (value, ty),
        (Value::Int(_), Ty::Int)
            | (Value::Float(_), Ty::Float)
            | (Value::Bool(_), Ty::Bool)
            | (Value::Str(_), Ty::Str)
            | (Value::Enum(_), Ty::Enum(_))
            | (Value::Sig(_), Ty::Sig(_))
            | (Value::List(_), Ty::List(_))
            | (Value::Map(_), Ty::Map(..))
            | (Value::Func(_), Ty::Func(..))
            | (Value::Opaque(_), Ty::Opaque(_))
            | (Value::Task(_), Ty::Task(_))
    )
}
