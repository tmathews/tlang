//! Saving sig values as text or bytes, and reading them back
//! (`docs/serialize.md`).
//!
//! Every walk is driven by the program's types: a field's declared type is
//! exactly the type of the value in it (`docs/syntax.md` §5.1), so neither
//! form needs to say what type a value is.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use tlang_check::Program;
use tlang_check::decls::Decl;
use tlang_check::ty::{SigId, Ty};
use tlang_syntax::ast::{Arg, Expr, ExprKind, UnaryOp};
use tlang_syntax::{Diagnostic, FileId, Label, SourceMap};

use crate::value::{MapData, MapKey, MapObj, SigObj, Value};
use crate::vm::Vm;

/// How the host saves each opaque type that can be saved: to a string and
/// back. See [`Codecs::add`].
pub struct Codecs<H> {
    codecs: HashMap<String, Codec<H>>,
}

type SaveFn = Box<dyn Fn(&Value) -> Result<String, String>>;
type LoadFn<H> = Box<dyn Fn(&mut H, &str) -> Result<Value, String>>;

struct Codec<H> {
    save: SaveFn,
    load: LoadFn<H>,
}

impl<H> Default for Codecs<H> {
    fn default() -> Self {
        Codecs {
            codecs: HashMap::new(),
        }
    }
}

impl<H> Codecs<H> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Save values of the opaque type named `opaque`, whose Rust type is
    /// `T`, with `save`, and read them back with `load`.
    pub fn add<T: Any>(
        &mut self,
        opaque: &str,
        save: impl Fn(&T) -> Result<String, String> + 'static,
        load: impl Fn(&mut H, &str) -> Result<T, String> + 'static,
    ) -> &mut Self {
        let codec = Codec {
            save: Box::new(move |value| match value {
                Value::Opaque(obj) => match (***obj).downcast_ref::<T>() {
                    Some(value) => save(value),
                    None => Err("the opaque value has a different host type than its codec".into()),
                },
                _ => Err("not an opaque value".into()),
            }),
            load: Box::new(move |host, text| load(host, text).map(Value::opaque)),
        };
        self.codecs.insert(opaque.to_string(), codec);
        self
    }
}

/// Why a value couldn't be saved, or bytes couldn't be read.
#[derive(Clone, Debug, PartialEq)]
pub struct SerialError {
    /// Where in the value: `floor.stamps[2].image`. For bytes being read,
    /// the offset instead: `byte 17`.
    pub at: String,
    pub message: String,
}

impl fmt::Display for SerialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.at.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.at, self.message)
        }
    }
}

impl std::error::Error for SerialError {}

/// A step on the way into a value, for naming where an error is.
#[derive(Clone)]
enum Step {
    Field(String),
    Index(usize),
    Key(String),
}

fn render_path(root: &str, steps: &[Step]) -> String {
    let mut out = root.to_string();
    for step in steps {
        match step {
            Step::Field(name) => {
                out.push('.');
                out.push_str(name);
            }
            Step::Index(i) => out.push_str(&format!("[{i}]")),
            Step::Key(key) => out.push_str(&format!("[{key}]")),
        }
    }
    out
}

/// The object a sig, list or map value refers to, to tell when a walk
/// reaches one twice.
fn object(value: &Value) -> Option<usize> {
    match value {
        Value::Sig(obj) => Some(Rc::as_ptr(obj) as *const () as usize),
        Value::List(list) => Some(Rc::as_ptr(list) as *const () as usize),
        Value::Map(map) => Some(Rc::as_ptr(map) as *const () as usize),
        _ => None,
    }
}

/// The path to the first place `target` is reached from `value`, walking in
/// the order the savers do.
fn find(program: &Program, value: &Value, target: usize, steps: &mut Vec<Step>) -> bool {
    if object(value) == Some(target) {
        return true;
    }
    match value {
        Value::Sig(obj) => {
            let def = program.decls.sig(obj.sig);
            for (field, v) in def.fields.iter().zip(obj.fields.borrow().iter()) {
                steps.push(Step::Field(field.name.clone()));
                if find(program, v, target, steps) {
                    return true;
                }
                steps.pop();
            }
        }
        Value::List(list) => {
            for (i, v) in list.items.borrow().iter().enumerate() {
                steps.push(Step::Index(i));
                if find(program, v, target, steps) {
                    return true;
                }
                steps.pop();
            }
        }
        Value::Map(map) => {
            for (k, v) in map.entries.borrow().iter() {
                steps.push(Step::Key(format!("{:?}", k.to_value())));
                if find(program, v, target, steps) {
                    return true;
                }
                steps.pop();
            }
        }
        _ => {}
    }
    false
}

/// What the savers share: the program, the codecs, and the objects reached
/// so far.
struct Walk<'a, H> {
    program: &'a Program,
    codecs: &'a Codecs<H>,
    vm_id: u32,
    root: &'a Value,
    root_name: String,
    steps: Vec<Step>,
    seen: HashSet<usize>,
}

impl<'a, H> Walk<'a, H> {
    fn new(
        program: &'a Program,
        codecs: &'a Codecs<H>,
        vm_id: u32,
        root: &'a Value,
    ) -> Result<(Self, SigId), SerialError> {
        let error = |message: &str| SerialError {
            at: String::new(),
            message: message.to_string(),
        };
        let Value::Sig(obj) = root else {
            return Err(error("only a sig value can be saved"));
        };
        if obj.program != vm_id {
            return Err(error(
                "the value was made by another program (one from before a reload?)",
            ));
        }
        let walk = Walk {
            program,
            codecs,
            vm_id,
            root,
            root_name: program.decls.sig(obj.sig).name.clone(),
            steps: Vec::new(),
            seen: HashSet::new(),
        };
        Ok((walk, obj.sig))
    }

    fn error(&self, message: impl Into<String>) -> SerialError {
        SerialError {
            at: render_path(&self.root_name, &self.steps),
            message: message.into(),
        }
    }

    /// Note that the walk reached `value`; an error if it did before.
    fn enter(&mut self, value: &Value) -> Result<(), SerialError> {
        let Some(ptr) = object(value) else {
            return Ok(());
        };
        if self.seen.insert(ptr) {
            return Ok(());
        }
        let mut first = Vec::new();
        find(self.program, self.root, ptr, &mut first);
        Err(self.error(format!(
            "this is the same object as {}, and saved values are trees: refer to one by an id instead",
            render_path(&self.root_name, &first)
        )))
    }

    fn opaque(&self, value: &Value, id: tlang_check::ty::OpaqueId) -> Result<String, SerialError> {
        let name = &self.program.decls.opaques[id.index()].name;
        let Some(codec) = self.codecs.codecs.get(name) else {
            return Err(self.error(format!(
                "no codec saves `{name}` values: the host adds one with `Codecs::add`"
            )));
        };
        (codec.save)(value).map_err(|e| self.error(format!("can't save this `{name}`: {e}")))
    }

    fn unsaveable(&self, ty: &Ty) -> SerialError {
        let what = match ty {
            Ty::Func(..) => "a function value",
            Ty::Task(_) => "a task",
            _ => "this value",
        };
        self.error(format!(
            "{what} (`{}`) can't be saved",
            self.program.decls.ty_name(ty)
        ))
    }

    fn check_sig(&self, obj: &SigObj) -> Result<(), SerialError> {
        if obj.program != self.vm_id {
            return Err(self.error("made by another program (one from before a reload?)"));
        }
        Ok(())
    }
}

// ---- Text ----

/// A value laid out as text: a literal, or a group that goes on one line
/// when it fits and one item per line when it doesn't.
enum Doc {
    Atom(String),
    Group {
        open: String,
        /// Each item, with what comes before it: `name: `, `key: `, or "".
        items: Vec<(String, Doc)>,
        close: &'static str,
    },
}

/// The width a line may reach, counting a tab as 4.
const WIDTH: usize = 100;
const TAB: usize = 4;

impl Doc {
    fn flat(&self, out: &mut String) {
        match self {
            Doc::Atom(text) => out.push_str(text),
            Doc::Group { open, items, close } => {
                out.push_str(open);
                for (i, (prefix, item)) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(prefix);
                    item.flat(out);
                }
                out.push_str(close);
            }
        }
    }

    /// Write at `indent` tabs, with `col` columns already used on the line.
    fn layout(&self, indent: usize, col: usize, out: &mut String) {
        let mut flat = String::new();
        self.flat(&mut flat);
        let Doc::Group { open, items, close } = self else {
            out.push_str(&flat);
            return;
        };
        if items.is_empty() || col + flat.chars().count() <= WIDTH {
            out.push_str(&flat);
            return;
        }
        out.push_str(open);
        out.push('\n');
        for (prefix, item) in items {
            push_tabs(out, indent + 1);
            out.push_str(prefix);
            item.layout(indent + 1, (indent + 1) * TAB + prefix.chars().count(), out);
            out.push_str(",\n");
        }
        push_tabs(out, indent);
        out.push_str(close);
    }
}

fn push_tabs(out: &mut String, n: usize) {
    for _ in 0..n {
        out.push('\t');
    }
}

/// A string as a tl literal, with the lexer's escapes.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:X}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether two values of type `ty` hold the same data, for leaving out a
/// field equal to its default.
fn same_data(a: &Value, b: &Value, ty: &Ty, program: &Program) -> bool {
    match (a, b) {
        (Value::Float(x), Value::Float(y)) => x.to_bits() == y.to_bits(),
        (Value::Sig(x), Value::Sig(y)) => {
            if Rc::ptr_eq(x, y) {
                return true;
            }
            let def = program.decls.sig(x.sig);
            x.sig == y.sig
                && def
                    .fields
                    .iter()
                    .zip(x.fields.borrow().iter().zip(y.fields.borrow().iter()))
                    .all(|(f, (a, b))| same_data(a, b, &f.ty, program))
        }
        (Value::List(x), Value::List(y)) => {
            let elem = ty.elem().unwrap_or(&Ty::Error);
            let (x, y) = (x.items.borrow(), y.items.borrow());
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|(a, b)| same_data(a, b, elem, program))
        }
        (Value::Map(x), Value::Map(y)) => {
            let Ty::Map(_, value_ty) = ty else {
                return false;
            };
            let (x, y) = (x.entries.borrow(), y.entries.borrow());
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|((ka, a), (kb, b))| ka == kb && same_data(a, b, value_ty, program))
        }
        (Value::Unit, _) | (_, Value::Unit) => false,
        _ => a.same(b),
    }
}

/// Every sig a value of type `ty` can hold, `ty`'s own included.
fn sigs_in(program: &Program, ty: &Ty, out: &mut Vec<SigId>) {
    match ty {
        Ty::Sig(id) => {
            if out.contains(id) {
                return;
            }
            out.push(*id);
            for field in &program.decls.sig(*id).fields {
                sigs_in(program, &field.ty, out);
            }
        }
        Ty::Union(id) => {
            for m in &program.decls.unions[id.index()].members {
                sigs_in(program, &Ty::Sig(*m), out);
            }
        }
        Ty::List(elem) => sigs_in(program, elem, out),
        Ty::Map(key, value) => {
            sigs_in(program, key, out);
            sigs_in(program, value, out);
        }
        _ => {}
    }
}

struct TextSaver<'a, H> {
    walk: Walk<'a, H>,
    /// Each sig's default field values, by sig.
    defaults: HashMap<SigId, Vec<Value>>,
}

impl<H> TextSaver<'_, H> {
    /// Note every object in `value` as reached, writing nothing.
    fn mark(&mut self, value: &Value) -> Result<(), SerialError> {
        self.walk.enter(value)?;
        let children: Vec<Value> = match value {
            Value::Sig(obj) => obj.fields.borrow().clone(),
            Value::List(list) => list.items.borrow().clone(),
            Value::Map(map) => map
                .entries
                .borrow()
                .iter()
                .map(|(_, v)| v.clone())
                .collect(),
            _ => return Ok(()),
        };
        for child in &children {
            self.mark(child)?;
        }
        Ok(())
    }

    fn value(&mut self, value: &Value, ty: &Ty) -> Result<Doc, SerialError> {
        let program = self.walk.program;
        Ok(match (ty, value) {
            (Ty::Int, Value::Int(v)) => {
                if *v == i64::MIN {
                    return Err(self.walk.error("the smallest int can't be written as text"));
                }
                Doc::Atom(v.to_string())
            }
            (Ty::Float, Value::Float(v)) => {
                if !v.is_finite() {
                    return Err(self.walk.error(format!("{v} can't be written as text")));
                }
                Doc::Atom(format!("{v:?}"))
            }
            (Ty::Bool, Value::Bool(v)) => Doc::Atom(v.to_string()),
            (Ty::Str, Value::Str(v)) => Doc::Atom(quote(v)),
            (Ty::Enum(id), Value::Enum(i)) => {
                let def = &program.decls.enums[id.index()];
                Doc::Atom(format!("{}.{}", def.name, def.variants[*i as usize]))
            }
            (Ty::Opaque(id), Value::Opaque(_)) => {
                let text = self.walk.opaque(value, *id)?;
                Doc::Atom(format!(
                    "{}({})",
                    program.decls.opaques[id.index()].name,
                    quote(&text)
                ))
            }
            // A union writes its member's construction: the name says which.
            (Ty::Sig(_) | Ty::Union(_), Value::Sig(obj)) => {
                self.walk.check_sig(obj)?;
                self.walk.enter(value)?;
                let def = program.decls.sig(obj.sig);
                let defaults = self.defaults[&obj.sig].clone();
                let fields = obj.fields.borrow().clone();
                let mut items = Vec::new();
                for (i, (field, v)) in def.fields.iter().zip(&fields).enumerate() {
                    self.walk.steps.push(Step::Field(field.name.clone()));
                    if same_data(v, &defaults[i], &field.ty, program) {
                        // Left out, but its objects still count as reached.
                        self.mark(v)?;
                    } else {
                        let doc = self.value(v, &field.ty)?;
                        items.push((format!("{}: ", field.name), doc));
                    }
                    self.walk.steps.pop();
                }
                Doc::Group {
                    open: format!("{}(", def.name),
                    items,
                    close: ")",
                }
            }
            (Ty::List(elem), Value::List(list)) => {
                self.walk.enter(value)?;
                let list = list.items.borrow().clone();
                let mut items = Vec::with_capacity(list.len());
                for (i, v) in list.iter().enumerate() {
                    self.walk.steps.push(Step::Index(i));
                    items.push((String::new(), self.value(v, elem)?));
                    self.walk.steps.pop();
                }
                Doc::Group {
                    open: "[".into(),
                    items,
                    close: "]",
                }
            }
            (Ty::Map(key_ty, value_ty), Value::Map(map)) => {
                self.walk.enter(value)?;
                let entries: Vec<(MapKey, Value)> = map.entries.borrow().iter().cloned().collect();
                if entries.is_empty() {
                    return Ok(Doc::Atom("[:]".into()));
                }
                let mut items = Vec::with_capacity(entries.len());
                for (k, v) in &entries {
                    let mut key = String::new();
                    self.value(&k.to_value(), key_ty)?.flat(&mut key);
                    self.walk.steps.push(Step::Key(key.clone()));
                    let doc = self.value(v, value_ty)?;
                    self.walk.steps.pop();
                    items.push((format!("{key}: "), doc));
                }
                Doc::Group {
                    open: "[".into(),
                    items,
                    close: "]",
                }
            }
            (Ty::Func(..) | Ty::Task(_), _) => return Err(self.walk.unsaveable(ty)),
            _ => {
                return Err(self.walk.error(format!(
                    "holds {value:?}, which isn't a `{}`",
                    program.decls.ty_name(ty)
                )));
            }
        })
    }
}

/// What kind of thing an expression is, for "expected X, found Y".
fn found(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Int(_) => "an int".into(),
        ExprKind::Float(_) => "a float".into(),
        ExprKind::Str(_) => "a str".into(),
        ExprKind::Bool(_) => "a bool".into(),
        ExprKind::Name(name) => format!("the name `{name}`"),
        ExprKind::List(_) => "a list".into(),
        ExprKind::Map(_) => "a map".into(),
        ExprKind::Unary {
            op: UnaryOp::Neg,
            operand,
        } => found(operand),
        ExprKind::Call { callee, .. } => format!("`{}(...)`", callee.name),
        ExprKind::Field { name, .. } => format!("`.{}`", name.name),
        _ => "an expression".into(),
    }
}

/// A name as written, without a leading `::`.
fn plain(name: &str) -> &str {
    name.strip_prefix("::").unwrap_or(name)
}

/// What a sig looks like, cloned out of the program so the VM can build
/// values while it's read.
struct SigInfo {
    name: String,
    fields: Vec<(String, Ty)>,
    required: Vec<u32>,
}

struct TextReader<'a, H> {
    vm: &'a mut Vm<H>,
    host: &'a mut H,
    codecs: &'a Codecs<H>,
    sigs: HashMap<SigId, Rc<SigInfo>>,
    diags: Vec<Diagnostic>,
}

impl<H> TextReader<'_, H> {
    fn error(&mut self, expr: &Expr, message: String, label: impl Into<String>) {
        self.diags
            .push(Diagnostic::error(message).with_label(Label::primary(expr.span, label)));
    }

    fn expected(&mut self, expr: &Expr, ty: &Ty) -> Option<Value> {
        let name = self.vm.program().decls.ty_name(ty);
        let what = found(expr);
        self.error(
            expr,
            format!("expected `{name}`, found {what}"),
            format!("this should be a `{name}`"),
        );
        None
    }

    fn sig_info(&mut self, id: SigId) -> Rc<SigInfo> {
        if let Some(info) = self.sigs.get(&id) {
            return info.clone();
        }
        let def = self.vm.program().decls.sig(id);
        let info = Rc::new(SigInfo {
            name: def.name.clone(),
            fields: def
                .fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect(),
            required: def.required.clone(),
        });
        self.sigs.insert(id, info.clone());
        info
    }

    fn value(&mut self, expr: &Expr, ty: &Ty) -> Option<Value> {
        let negated = |expr: &Expr| match &expr.kind {
            ExprKind::Unary {
                op: UnaryOp::Neg,
                operand,
            } => Some(operand.kind.clone()),
            _ => None,
        };
        match ty {
            Ty::Int => match (&expr.kind, negated(expr)) {
                (ExprKind::Int(v), _) => Some(Value::Int(*v)),
                (_, Some(ExprKind::Int(v))) => Some(Value::Int(-v)),
                _ => self.expected(expr, ty),
            },
            Ty::Float => match (&expr.kind, negated(expr)) {
                (ExprKind::Float(v), _) => Some(Value::Float(*v)),
                (_, Some(ExprKind::Float(v))) => Some(Value::Float(-v)),
                _ => self.expected(expr, ty),
            },
            Ty::Bool => match &expr.kind {
                ExprKind::Bool(v) => Some(Value::Bool(*v)),
                _ => self.expected(expr, ty),
            },
            Ty::Str => match &expr.kind {
                ExprKind::Str(v) => Some(Value::str(v)),
                _ => self.expected(expr, ty),
            },
            Ty::Enum(id) => {
                let (name, variants) = {
                    let def = &self.vm.program().decls.enums[id.index()];
                    (def.name.clone(), def.variants.clone())
                };
                let ExprKind::Field {
                    base,
                    name: variant,
                } = &expr.kind
                else {
                    return self.expected(expr, ty);
                };
                match &base.kind {
                    ExprKind::Name(n) if plain(n) == name => {}
                    _ => return self.expected(expr, ty),
                }
                match variants.iter().position(|v| *v == variant.name) {
                    Some(i) => Some(Value::Enum(i as u32)),
                    None => {
                        self.diags.push(
                            Diagnostic::error(format!(
                                "`{name}` has no variant `{}`",
                                variant.name
                            ))
                            .with_label(Label::primary(variant.span, ""))
                            .with_note(format!("its variants: {}", variants.join(", "))),
                        );
                        None
                    }
                }
            }
            Ty::Opaque(id) => {
                let name = self.vm.program().decls.opaques[id.index()].name.clone();
                let text = match &expr.kind {
                    ExprKind::Call { callee, args } if plain(&callee.name) == name => {
                        match args.as_slice() {
                            [
                                Arg {
                                    name: None,
                                    value:
                                        Expr {
                                            kind: ExprKind::Str(text),
                                            ..
                                        },
                                },
                            ] => text.clone(),
                            _ => {
                                self.error(
                                    expr,
                                    format!("a `{name}` is written `{name}(\"...\")`"),
                                    "expected one string",
                                );
                                return None;
                            }
                        }
                    }
                    _ => return self.expected(expr, ty),
                };
                let Some(codec) = self.codecs.codecs.get(&name) else {
                    self.error(
                        expr,
                        format!("no codec reads `{name}` values"),
                        "the host adds one with `Codecs::add`",
                    );
                    return None;
                };
                match (codec.load)(self.host, &text) {
                    Ok(value) => Some(value),
                    Err(e) => {
                        self.error(expr, format!("can't read this `{name}`: {e}"), "");
                        None
                    }
                }
            }
            Ty::Sig(id) => self.sig(expr, *id, ty),
            Ty::Union(id) => {
                // Any member's construction, by its name.
                let members = self.vm.program().decls.unions[id.index()].members.clone();
                let member = match &expr.kind {
                    ExprKind::Call { callee, .. } => members
                        .iter()
                        .copied()
                        .find(|m| plain(&callee.name) == self.vm.program().decls.sig(*m).name),
                    _ => None,
                };
                match member {
                    Some(m) => self.sig(expr, m, &Ty::Sig(m)),
                    None => {
                        let decls = &self.vm.program().decls;
                        let names: Vec<String> = members
                            .iter()
                            .map(|m| format!("`{}`", decls.sig(*m).name))
                            .collect();
                        let union = decls.unions[id.index()].name.clone();
                        let what = found(expr);
                        self.error(
                            expr,
                            format!("expected a `{union}`, found {what}"),
                            format!("one of {}", names.join(", ")),
                        );
                        None
                    }
                }
            }
            Ty::List(elem) => {
                let ExprKind::List(items) = &expr.kind else {
                    return self.expected(expr, ty);
                };
                let mut values = Vec::with_capacity(items.len());
                let mut ok = true;
                for item in items {
                    match self.value(item, elem) {
                        Some(v) => values.push(v),
                        None => ok = false,
                    }
                }
                ok.then(|| Value::list(values))
            }
            Ty::Map(key_ty, value_ty) => {
                let entries = match &expr.kind {
                    ExprKind::Map(entries) => entries,
                    ExprKind::List(items) if items.is_empty() => {
                        self.error(expr, "an empty map is written `[:]`".into(), "");
                        return None;
                    }
                    _ => return self.expected(expr, ty),
                };
                let mut data = MapData::default();
                let mut ok = true;
                for (k, v) in entries {
                    let key = self.value(k, key_ty);
                    let value = self.value(v, value_ty);
                    let (Some(key), Some(value)) = (key, value) else {
                        ok = false;
                        continue;
                    };
                    let key = MapKey::from_value(&key);
                    if data.contains(&key) {
                        self.error(k, "this key is in the map twice".into(), "");
                        ok = false;
                        continue;
                    }
                    data.insert(key, value);
                }
                ok.then(|| {
                    Value::Map(Rc::new(MapObj {
                        entries: RefCell::new(data),
                        frozen: Cell::new(false),
                    }))
                })
            }
            Ty::Func(..) | Ty::Task(_) | Ty::Unit | Ty::Error => {
                let name = self.vm.program().decls.ty_name(ty);
                self.error(expr, format!("a `{name}` can't be read from data"), "");
                None
            }
        }
    }

    fn sig(&mut self, expr: &Expr, id: SigId, ty: &Ty) -> Option<Value> {
        let info = self.sig_info(id);
        let ExprKind::Call { callee, args } = &expr.kind else {
            return self.expected(expr, ty);
        };
        if plain(&callee.name) != info.name {
            return self.expected(expr, ty);
        }
        let Some(Value::Sig(obj)) = self.vm.new_sig_by_id(id) else {
            self.error(expr, format!("can't build a `{}`", info.name), "");
            return None;
        };
        let mut given = vec![false; info.fields.len()];
        let mut ok = true;
        for arg in args {
            let Some(name) = &arg.name else {
                self.error(
                    &arg.value,
                    format!("a `{}` is written with named fields only", info.name),
                    "name this field: `name: value`",
                );
                ok = false;
                continue;
            };
            let Some(i) = info.fields.iter().position(|(n, _)| *n == name.name) else {
                self.diags.push(
                    Diagnostic::warning(format!(
                        "`{}` has no field `{}`, so it was dropped",
                        info.name, name.name
                    ))
                    .with_label(Label::primary(name.span, "")),
                );
                continue;
            };
            if given[i] {
                self.diags.push(
                    Diagnostic::error(format!("`{}` is given twice", name.name))
                        .with_label(Label::primary(name.span, "")),
                );
                ok = false;
                continue;
            }
            given[i] = true;
            match self.value(&arg.value, &info.fields[i].1) {
                Some(v) => obj.fields.borrow_mut()[i] = v,
                None => ok = false,
            }
        }
        for &i in &info.required {
            if !given[i as usize] {
                let (name, _) = &info.fields[i as usize];
                self.diags.push(
                    Diagnostic::error(format!(
                        "`{}` needs `{name}`, which has no default",
                        info.name
                    ))
                    .with_label(Label::primary(callee.span, "")),
                );
                ok = false;
            }
        }
        ok.then_some(Value::Sig(obj))
    }
}

// ---- Bytes ----

struct ByteSaver<'a, H> {
    walk: Walk<'a, H>,
    out: Vec<u8>,
}

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

impl<H> ByteSaver<'_, H> {
    fn value(&mut self, value: &Value, ty: &Ty) -> Result<(), SerialError> {
        let program = self.walk.program;
        match (ty, value) {
            (Ty::Int, Value::Int(v)) => put_varint(&mut self.out, ((v << 1) ^ (v >> 63)) as u64),
            (Ty::Float, Value::Float(v)) => self.out.extend_from_slice(&v.to_le_bytes()),
            (Ty::Bool, Value::Bool(v)) => self.out.push(*v as u8),
            (Ty::Str, Value::Str(v)) => put_str(&mut self.out, v),
            (Ty::Enum(_), Value::Enum(i)) => put_varint(&mut self.out, *i as u64),
            (Ty::Opaque(id), Value::Opaque(_)) => {
                let text = self.walk.opaque(value, *id)?;
                put_str(&mut self.out, &text);
            }
            (Ty::Sig(_), Value::Sig(obj)) => {
                self.walk.check_sig(obj)?;
                self.walk.enter(value)?;
                let def = program.decls.sig(obj.sig);
                let fields = obj.fields.borrow().clone();
                for (field, v) in def.fields.iter().zip(&fields) {
                    self.walk.steps.push(Step::Field(field.name.clone()));
                    self.value(v, &field.ty)?;
                    self.walk.steps.pop();
                }
            }
            // A union writes its member's place in it, then the member.
            (Ty::Union(id), Value::Sig(obj)) => {
                let Some(i) = program.decls.unions[id.index()].index_of(obj.sig) else {
                    return Err(self.walk.error(format!(
                        "holds a `{}`, which isn't a member of `{}`",
                        program.decls.sig(obj.sig).name,
                        program.decls.ty_name(ty)
                    )));
                };
                put_varint(&mut self.out, i as u64);
                self.value(value, &Ty::Sig(obj.sig))?;
            }
            (Ty::List(elem), Value::List(list)) => {
                self.walk.enter(value)?;
                let items = list.items.borrow().clone();
                put_varint(&mut self.out, items.len() as u64);
                for (i, v) in items.iter().enumerate() {
                    self.walk.steps.push(Step::Index(i));
                    self.value(v, elem)?;
                    self.walk.steps.pop();
                }
            }
            (Ty::Map(key_ty, value_ty), Value::Map(map)) => {
                self.walk.enter(value)?;
                let entries: Vec<(MapKey, Value)> = map.entries.borrow().iter().cloned().collect();
                put_varint(&mut self.out, entries.len() as u64);
                for (k, v) in &entries {
                    self.value(&k.to_value(), key_ty)?;
                    self.walk
                        .steps
                        .push(Step::Key(format!("{:?}", k.to_value())));
                    self.value(v, value_ty)?;
                    self.walk.steps.pop();
                }
            }
            (Ty::Func(..) | Ty::Task(_), _) => return Err(self.walk.unsaveable(ty)),
            _ => {
                return Err(self.walk.error(format!(
                    "holds {value:?}, which isn't a `{}`",
                    program.decls.ty_name(ty)
                )));
            }
        }
        Ok(())
    }
}

/// The most items a list or map of values that take no bytes may claim to
/// have, so a bad count can't keep the reader busy.
const MAX_EMPTY_ITEMS: u64 = 1 << 20;

struct ByteReader<'a, H> {
    vm: &'a mut Vm<H>,
    host: &'a mut H,
    codecs: &'a Codecs<H>,
    bytes: &'a [u8],
    pos: usize,
}

impl<H> ByteReader<'_, H> {
    fn error(&self, message: impl Into<String>) -> SerialError {
        SerialError {
            at: format!("byte {}", self.pos),
            message: message.into(),
        }
    }

    fn take(&mut self, n: usize) -> Result<&[u8], SerialError> {
        if self.bytes.len() - self.pos < n {
            return Err(self.error("the bytes end in the middle of a value"));
        }
        let taken = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(taken)
    }

    fn varint(&mut self) -> Result<u64, SerialError> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.take(1)?[0];
            let bits = (byte & 0x7f) as u64;
            if shift == 63 && bits > 1 {
                return Err(self.error("a number is too large"));
            }
            n |= bits << shift;
            if byte & 0x80 == 0 {
                return Ok(n);
            }
        }
        Err(self.error("a number is too large"))
    }

    fn str(&mut self) -> Result<String, SerialError> {
        let len = self.varint()?;
        let len = usize::try_from(len).map_err(|_| self.error("a string is too long"))?;
        let bytes = self.take(len)?.to_vec();
        String::from_utf8(bytes).map_err(|_| self.error("a string isn't UTF-8"))
    }

    /// A count of items, each at least `min` bytes long.
    fn count(&mut self, min: usize) -> Result<usize, SerialError> {
        let n = self.varint()?;
        let left = (self.bytes.len() - self.pos) as u64;
        let fits = if min == 0 {
            n <= MAX_EMPTY_ITEMS
        } else {
            n <= left / min as u64
        };
        if !fits {
            return Err(self.error(format!("{n} items can't fit in what's left of the bytes")));
        }
        Ok(n as usize)
    }

    fn value(&mut self, ty: &Ty) -> Result<Value, SerialError> {
        Ok(match ty {
            Ty::Int => {
                let n = self.varint()?;
                Value::Int(((n >> 1) as i64) ^ -((n & 1) as i64))
            }
            Ty::Float => {
                let bytes: [u8; 8] = self.take(8)?.try_into().expect("8 bytes");
                Value::Float(f64::from_le_bytes(bytes))
            }
            Ty::Bool => match self.take(1)?[0] {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                b => return Err(self.error(format!("{b} isn't a bool"))),
            },
            Ty::Str => Value::str(&self.str()?),
            Ty::Enum(id) => {
                let n = self.varint()?;
                let def = &self.vm.program().decls.enums[id.index()];
                if n >= def.variants.len() as u64 {
                    let name = def.name.clone();
                    return Err(self.error(format!("`{name}` has no variant {n}")));
                }
                Value::Enum(n as u32)
            }
            Ty::Opaque(id) => {
                let name = self.vm.program().decls.opaques[id.index()].name.clone();
                let text = self.str()?;
                let Some(codec) = self.codecs.codecs.get(&name) else {
                    return Err(self.error(format!("no codec reads `{name}` values")));
                };
                (codec.load)(self.host, &text)
                    .map_err(|e| self.error(format!("can't read this `{name}`: {e}")))?
            }
            Ty::Sig(id) => {
                let types: Vec<Ty> = self
                    .vm
                    .program()
                    .decls
                    .sig(*id)
                    .fields
                    .iter()
                    .map(|f| f.ty.clone())
                    .collect();
                let mut fields = Vec::with_capacity(types.len());
                for ty in &types {
                    fields.push(self.value(ty)?);
                }
                self.vm.make_sig(*id, fields)
            }
            Ty::Union(id) => {
                let n = self.varint()?;
                let def = &self.vm.program().decls.unions[id.index()];
                let Some(&member) = def.members.get(n as usize) else {
                    let name = def.name.clone();
                    return Err(self.error(format!("`{name}` has no member {n}")));
                };
                self.value(&Ty::Sig(member))?
            }
            Ty::List(elem) => {
                let n = self.count(min_size(self.vm.program(), elem))?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(self.value(elem)?);
                }
                Value::list(items)
            }
            Ty::Map(key_ty, value_ty) => {
                let min =
                    min_size(self.vm.program(), key_ty) + min_size(self.vm.program(), value_ty);
                let n = self.count(min)?;
                let mut data = MapData::default();
                for _ in 0..n {
                    let key = MapKey::from_value(&self.value(key_ty)?);
                    if data.contains(&key) {
                        return Err(self.error("a key is in the map twice"));
                    }
                    let value = self.value(value_ty)?;
                    data.insert(key, value);
                }
                Value::Map(Rc::new(MapObj {
                    entries: RefCell::new(data),
                    frozen: Cell::new(false),
                }))
            }
            Ty::Func(..) | Ty::Task(_) | Ty::Unit | Ty::Error => {
                let name = self.vm.program().decls.ty_name(ty);
                return Err(self.error(format!("a `{name}` can't be read")));
            }
        })
    }
}

/// The fewest bytes a value of type `ty` takes.
fn min_size(program: &Program, ty: &Ty) -> usize {
    fn walk(program: &Program, ty: &Ty, seen: &mut Vec<SigId>) -> usize {
        match ty {
            Ty::Float => 8,
            Ty::Sig(id) => {
                // A sig can't hold itself through sig fields (§4.1), so
                // this only stops at a sig met again through a list.
                if seen.contains(id) {
                    return 0;
                }
                seen.push(*id);
                let size = program
                    .decls
                    .sig(*id)
                    .fields
                    .iter()
                    .map(|f| walk(program, &f.ty, seen))
                    .sum();
                seen.pop();
                size
            }
            _ => 1,
        }
    }
    walk(program, ty, &mut Vec::new())
}

// ---- Schema hash ----

fn schema(program: &Program, ty: &Ty, seen: &mut Vec<SigId>, out: &mut String) {
    let decls = &program.decls;
    match ty {
        Ty::Sig(id) => {
            let def = decls.sig(*id);
            out.push_str(&def.name);
            if seen.contains(id) {
                return;
            }
            seen.push(*id);
            out.push('{');
            for field in &def.fields {
                out.push_str(&field.name);
                out.push(' ');
                schema(program, &field.ty, seen, out);
                out.push(';');
            }
            out.push('}');
        }
        Ty::Enum(id) => {
            let def = &decls.enums[id.index()];
            out.push_str(&def.name);
            out.push('{');
            out.push_str(&def.variants.join(","));
            out.push('}');
        }
        // Its members in order, since bytes write a member's place.
        Ty::Union(id) => {
            let def = &decls.unions[id.index()];
            out.push_str(&def.name);
            out.push('<');
            for (i, m) in def.members.iter().enumerate() {
                if i > 0 {
                    out.push('|');
                }
                schema(program, &Ty::Sig(*m), seen, out);
            }
            out.push('>');
        }
        Ty::List(elem) => {
            out.push('[');
            schema(program, elem, seen, out);
            out.push(']');
        }
        Ty::Map(key, value) => {
            out.push('[');
            schema(program, key, seen, out);
            out.push(':');
            schema(program, value, seen, out);
            out.push(']');
        }
        _ => out.push_str(&decls.ty_name(ty)),
    }
}

/// 64-bit FNV-1a: stable across runs, builds and machines.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

// ---- The host's way in ----

impl<H> Vm<H> {
    /// A sig built from field values the caller already checked.
    pub(crate) fn make_sig(&self, id: SigId, fields: Vec<Value>) -> Value {
        let obj = Rc::new(SigObj {
            sig: id,
            program: self.id(),
            fields: RefCell::new(fields),
        });
        if self.program().decls.sig(id).recursive {
            crate::gc::track(&obj);
        }
        Value::Sig(obj)
    }

    fn sig_named(&self, name: &str) -> Option<SigId> {
        match self.program().decls.names.get(plain(name)) {
            Some(Decl::Sig(id)) => Some(*id),
            _ => None,
        }
    }

    /// `value`, a sig, written as tl construction (`docs/serialize.md`).
    pub fn to_text(&mut self, value: &Value, codecs: &Codecs<H>) -> Result<String, SerialError> {
        let Value::Sig(obj) = value else {
            return Err(SerialError {
                at: String::new(),
                message: "only a sig value can be saved".into(),
            });
        };
        let mut ids = Vec::new();
        sigs_in(self.program(), &Ty::Sig(obj.sig), &mut ids);
        let mut defaults = HashMap::new();
        for id in ids {
            let fields = match self.new_sig_by_id(id) {
                Some(Value::Sig(obj)) => obj.fields.borrow().clone(),
                _ => Vec::new(),
            };
            defaults.insert(id, fields);
        }
        let (walk, sig) = Walk::new(self.program(), codecs, self.id(), value)?;
        let mut saver = TextSaver { walk, defaults };
        let doc = saver.value(value, &Ty::Sig(sig))?;
        let mut out = String::new();
        doc.layout(0, 0, &mut out);
        out.push('\n');
        Ok(out)
    }

    /// Read the data file `file` as a `sig` (`docs/serialize.md`). On
    /// success, the value and any warnings; otherwise every error found,
    /// with the warnings.
    pub fn from_text(
        &mut self,
        host: &mut H,
        codecs: &Codecs<H>,
        sig: &str,
        file: FileId,
        sources: &SourceMap,
    ) -> Result<(Value, Vec<Diagnostic>), Vec<Diagnostic>> {
        let Some(id) = self.sig_named(sig) else {
            return Err(vec![Diagnostic::error(format!(
                "no sig `{sig}` to read {} as",
                sources.path(file).display()
            ))]);
        };
        let (expr, diags) = tlang_syntax::parse_value(file, sources);
        let Some(expr) = expr else {
            return Err(diags);
        };
        let mut reader = TextReader {
            vm: self,
            host,
            codecs,
            sigs: HashMap::new(),
            diags,
        };
        let value = reader.value(&expr, &Ty::Sig(id));
        let diags = reader.diags;
        let failed = diags
            .iter()
            .any(|d| d.severity == tlang_syntax::Severity::Error);
        match value {
            Some(value) if !failed => Ok((value, diags)),
            _ => Err(diags),
        }
    }

    /// `value`, a sig, as bytes (`docs/serialize.md`).
    pub fn encode(&self, value: &Value, codecs: &Codecs<H>) -> Result<Vec<u8>, SerialError> {
        let (walk, sig) = Walk::new(self.program(), codecs, self.id(), value)?;
        let mut saver = ByteSaver {
            walk,
            out: Vec::new(),
        };
        saver.value(value, &Ty::Sig(sig))?;
        Ok(saver.out)
    }

    /// Read bytes [`encode`](Vm::encode) wrote as a `sig`.
    pub fn decode(
        &mut self,
        host: &mut H,
        codecs: &Codecs<H>,
        sig: &str,
        bytes: &[u8],
    ) -> Result<Value, SerialError> {
        let Some(id) = self.sig_named(sig) else {
            return Err(SerialError {
                at: String::new(),
                message: format!("no sig `{sig}`"),
            });
        };
        let mut reader = ByteReader {
            vm: self,
            host,
            codecs,
            bytes,
            pos: 0,
        };
        let value = reader.value(&Ty::Sig(id))?;
        if reader.pos != bytes.len() {
            return Err(reader.error(format!(
                "{} bytes are left over after the `{sig}`",
                bytes.len() - reader.pos
            )));
        }
        Ok(value)
    }

    /// A hash of everything about `sig` that decides what its bytes mean:
    /// equal in two programs exactly when one can read what the other
    /// [`encode`](Vm::encode)s. `None` if there's no such sig.
    pub fn schema_hash(&self, sig: &str) -> Option<u64> {
        let id = self.sig_named(sig)?;
        let mut text = String::new();
        schema(self.program(), &Ty::Sig(id), &mut Vec::new(), &mut text);
        Some(fnv1a(text.as_bytes()))
    }
}
