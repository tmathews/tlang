//! Typed natives: how Rust types cross into scripts, and the prelude that
//! declares them. `#[tlang::host_api]` generates [`NativeDef`]s against
//! these traits; hosts rarely implement them by hand.

use std::cell::{Cell, RefCell};
use std::fmt::Write;
use std::rc::Rc;

use std::marker::PhantomData;

use tlang_check::Program;
use tlang_check::decls::Decl;

use crate::value::{ListObj, SigObj, Value};

/// The prelude declarations a set of types needs, each once, dependencies
/// first; and the shape of every host sig among them, checked against the
/// scripts when the VM starts.
#[derive(Clone, Debug, Default)]
pub struct TypeDecls {
    pub source: Vec<String>,
    pub sigs: Vec<SigShape>,
}

impl TypeDecls {
    pub fn add(&mut self, source: String) {
        if !self.source.contains(&source) {
            self.source.push(source);
        }
    }

    pub fn add_sig(&mut self, shape: SigShape) {
        if !self.sigs.contains(&shape) {
            self.sigs.push(shape);
        }
    }
}

/// A sig declared by the host: its fields in order, by name and tl type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigShape {
    pub name: String,
    pub fields: Vec<(String, String)>,
}

/// A Rust type's name in tl, and the declarations scripts need for it.
pub trait TlType {
    /// `int`, `str`, `image`, `[vec2]`, ...
    fn tl_name() -> String;

    /// Add the declarations the type needs (`opaque image`, `enum key {...}`,
    /// `sig vec2 {...}` and whatever its fields need). Built-in types need
    /// none.
    fn tl_decls(_decls: &mut TypeDecls) {}
}

/// What a native needs from the VM to build values: sigs are made for the
/// running program. Passed to every native by the generated glue.
pub struct NativeCx<'a> {
    pub(crate) program: &'a Program,
    /// The running VM's id, stamped on the sigs natives make.
    pub(crate) vm: u32,
    /// The running VM's tasks, which a task a native returns joins.
    pub(crate) tasks: &'a crate::task::Tasks,
}

impl NativeCx<'_> {
    /// A sig of the running program, by name, with `fields` in declaration
    /// order. The VM checked at startup that host sigs match the scripts'.
    pub fn new_sig(&self, name: &str, fields: Vec<Value>) -> Value {
        let Some(Decl::Sig(id)) = self.program.decls.names.get(name) else {
            panic!("no sig `{name}` in the program; the VM checks host sigs at startup")
        };
        let obj = Rc::new(SigObj {
            sig: *id,
            program: self.vm,
            fields: RefCell::new(fields),
        });
        if self.program.decls.sig(*id).recursive {
            crate::gc::track(&obj);
        }
        Value::Sig(obj)
    }
}

/// Read a native's argument. The checker guarantees the value's type
/// matches the `extern` declaration, and [`crate::Vm::new`] guarantees that
/// declaration matches the native.
pub trait FromValue<'a>: Sized {
    fn from_value(value: &'a Value, cx: &NativeCx) -> Self;
}

/// Turn a native's result into a value of the running program.
pub trait IntoValue {
    fn into_value(self, cx: &NativeCx) -> Value;
}

/// A script value as it is: for a host field whose tl type the scripts
/// declare (`#[tl(type = "[thing]")]`).
impl FromValue<'_> for Value {
    fn from_value(value: &Value, _: &NativeCx) -> Self {
        value.clone()
    }
}

impl IntoValue for Value {
    fn into_value(self, _: &NativeCx) -> Value {
        self
    }
}

impl NativeCx<'_> {
    /// The name of a sig value's sig: which member a union's value is.
    pub fn sig_name(&self, value: &Value) -> Option<&str> {
        match value {
            Value::Sig(obj) => Some(&self.program.decls.sig(obj.sig).name),
            _ => None,
        }
    }
}

macro_rules! primitive {
    ($rust:ty, $tl:literal, $variant:ident) => {
        impl TlType for $rust {
            fn tl_name() -> String {
                $tl.to_string()
            }
        }

        impl FromValue<'_> for $rust {
            fn from_value(value: &Value, _: &NativeCx) -> Self {
                match value {
                    Value::$variant(v) => *v,
                    other => panic!(concat!("expected ", $tl, ", found {:?}"), other),
                }
            }
        }

        impl IntoValue for $rust {
            fn into_value(self, _: &NativeCx) -> Value {
                Value::$variant(self)
            }
        }
    };
}

primitive!(i64, "int", Int);
primitive!(f64, "float", Float);

/// Natives may also take and return `f32`, the usual type for graphics:
/// tl floats are `f64`, narrowed and widened at the boundary.
impl TlType for f32 {
    fn tl_name() -> String {
        "float".to_string()
    }
}

impl FromValue<'_> for f32 {
    fn from_value(value: &Value, cx: &NativeCx) -> Self {
        f64::from_value(value, cx) as f32
    }
}

impl IntoValue for f32 {
    fn into_value(self, _: &NativeCx) -> Value {
        Value::Float(self.into())
    }
}
primitive!(bool, "bool", Bool);

impl TlType for &str {
    fn tl_name() -> String {
        "str".to_string()
    }
}

impl<'a> FromValue<'a> for &'a str {
    fn from_value(value: &'a Value, _: &NativeCx) -> Self {
        value.as_str()
    }
}

impl TlType for String {
    fn tl_name() -> String {
        "str".to_string()
    }
}

impl FromValue<'_> for String {
    fn from_value(value: &Value, _: &NativeCx) -> Self {
        value.as_str().to_string()
    }
}

impl IntoValue for String {
    fn into_value(self, _: &NativeCx) -> Value {
        Value::Str(self.into())
    }
}

impl IntoValue for &str {
    fn into_value(self, _: &NativeCx) -> Value {
        Value::str(self)
    }
}

/// Lists cross as copies, like sigs: the native gets its own `Vec`.
impl<T: TlType> TlType for Vec<T> {
    fn tl_name() -> String {
        format!("[{}]", T::tl_name())
    }

    fn tl_decls(decls: &mut TypeDecls) {
        T::tl_decls(decls);
    }
}

/// Elements must own their data (`Vec<String>`, not `Vec<&str>`): they are
/// read out of the list's cell, which can't lend them past this call.
impl<T> FromValue<'_> for Vec<T>
where
    T: for<'b> FromValue<'b>,
{
    fn from_value(value: &Value, cx: &NativeCx) -> Self {
        let Value::List(list) = value else {
            panic!("expected a list, found {value:?}")
        };
        list.items
            .borrow()
            .iter()
            .map(|v| T::from_value(v, cx))
            .collect()
    }
}

impl<T: IntoValue> IntoValue for Vec<T> {
    fn into_value(self, cx: &NativeCx) -> Value {
        Value::List(Rc::new(ListObj {
            items: RefCell::new(self.into_iter().map(|v| v.into_value(cx)).collect()),
            frozen: Cell::new(false),
        }))
    }
}

/// A script function a native was given, to call later with
/// [`crate::Vm::call_callback`]: `Callback<(Game,)>` is `func(game)`, and
/// `Callback<(i64,), f64>` is `func(int) float`.
///
/// It records which function it is by name, so it keeps
/// working across a hot reload: the call finds that function in whatever
/// program is running. An unassigned function value is an unassigned
/// callback, which does nothing.
pub struct Callback<A = (), R = ()> {
    target: Option<String>,
    _types: PhantomData<fn(A) -> R>,
}

impl<A, R> Clone for Callback<A, R> {
    fn clone(&self) -> Self {
        Callback {
            target: self.target.clone(),
            _types: PhantomData,
        }
    }
}

impl<A, R> std::fmt::Debug for Callback<A, R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.target {
            Some(name) => write!(f, "Callback({name})"),
            None => f.write_str("Callback(unassigned)"),
        }
    }
}

impl<A, R> Callback<A, R> {
    /// The function's name, or `None` if unassigned.
    pub fn name(&self) -> Option<&str> {
        self.target.as_deref()
    }

    pub(crate) fn target(&self) -> Option<&String> {
        self.target.as_ref()
    }
}

/// A callback's parameters: a tuple of tl types.
pub trait TlArgs {
    fn tl_names() -> Vec<String>;
    fn tl_decls(decls: &mut TypeDecls);
}

macro_rules! tl_args {
    ($($t:ident),*) => {
        impl<$($t: TlType),*> TlArgs for ($($t,)*) {
            fn tl_names() -> Vec<String> {
                vec![$($t::tl_name()),*]
            }
            #[allow(unused_variables)]
            fn tl_decls(decls: &mut TypeDecls) {
                $($t::tl_decls(decls);)*
            }
        }
    };
}

tl_args!();
tl_args!(A);
tl_args!(A, B);
tl_args!(A, B, C);
tl_args!(A, B, C, D);

/// A callback's result: a tl type, or `()` for none.
pub trait TlRet {
    fn tl_ret() -> Option<String>;
    fn tl_decls(decls: &mut TypeDecls);
}

impl TlRet for () {
    fn tl_ret() -> Option<String> {
        None
    }
    fn tl_decls(_: &mut TypeDecls) {}
}

impl<T: TlType> TlRet for T {
    fn tl_ret() -> Option<String> {
        Some(T::tl_name())
    }
    fn tl_decls(decls: &mut TypeDecls) {
        T::tl_decls(decls);
    }
}

impl<A: TlArgs, R: TlRet> TlType for Callback<A, R> {
    fn tl_name() -> String {
        let ret = R::tl_ret().map_or(String::new(), |r| format!(" {r}"));
        format!("func({}){ret}", A::tl_names().join(", "))
    }

    fn tl_decls(decls: &mut TypeDecls) {
        A::tl_decls(decls);
        R::tl_decls(decls);
    }
}

impl<A, R> FromValue<'_> for Callback<A, R> {
    fn from_value(value: &Value, cx: &NativeCx) -> Self {
        let Value::Func(index) = value else {
            panic!("expected a function, found {value:?}")
        };
        let target = (*index != crate::value::UNASSIGNED)
            .then(|| cx.program.decls.funcs[*index as usize].name.clone());
        Callback {
            target,
            _types: PhantomData,
        }
    }
}

/// A native's tl signature, by type name: what `Vm::new` checks the
/// scripts' `extern func` against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub params: Vec<String>,
    /// `None` for a native with no return type.
    pub ret: Option<String>,
}

/// One native, as `#[tlang::host_api]` describes it.
pub struct NativeDef<H> {
    pub name: &'static str,
    /// The Rust function's doc comment, copied into the prelude.
    pub docs: &'static str,
    /// Parameter names and types, without the host.
    pub params: Vec<(&'static str, String)>,
    pub ret: Option<String>,
    /// Declarations of the non-built-in types it uses.
    pub types: TypeDecls,
    pub call: fn(&mut H, &NativeCx, &[Value]) -> Result<Value, String>,
}

impl<H> NativeDef<H> {
    pub fn signature(&self) -> Signature {
        Signature {
            params: self.params.iter().map(|(_, ty)| ty.clone()).collect(),
            ret: self.ret.clone(),
        }
    }
}

/// The prelude scripts compile against: `header` as comments, each type
/// declaration once (dependencies first, in order of first use), then each
/// native as an `extern func` under its doc comment.
pub fn prelude_source<H>(header: &str, defs: &[NativeDef<H>]) -> String {
    let mut out = String::new();
    for line in header.lines() {
        let _ = writeln!(out, "//{}", prefixed(line));
    }

    let mut types = TypeDecls::default();
    for decl in defs.iter().flat_map(|d| &d.types.source) {
        types.add(decl.clone());
    }
    for decl in &types.source {
        let _ = writeln!(out, "\n{decl}");
    }

    for def in defs {
        out.push('\n');
        for line in def.docs.lines() {
            let _ = writeln!(out, "//{}", prefixed(line));
        }
        let params: Vec<String> = def
            .params
            .iter()
            .map(|(name, ty)| format!("{name} {ty}"))
            .collect();
        let ret = def.ret.as_ref().map_or(String::new(), |r| format!(" {r}"));
        let _ = writeln!(out, "extern func {}({}){ret}", def.name, params.join(", "));
    }
    out
}

/// Doc lines arrive as ` text` (or empty); keep a single leading space.
fn prefixed(line: &str) -> String {
    let line = line.trim_end();
    if line.is_empty() {
        String::new()
    } else if line.starts_with(' ') {
        line.to_string()
    } else {
        format!(" {line}")
    }
}
