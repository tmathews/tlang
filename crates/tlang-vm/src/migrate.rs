//! Carrying a running program's state into a reloaded one.
//!
//! The old state is a graph of sigs and lists typed by the old program,
//! reached from the roots the host holds. Each root is copied onto a value
//! of the new program (normally what the new `init` returned), matching
//! sigs and fields **by name**, as structural typing matches them:
//!
//! - a field kept with the same type is copied; a field the new code adds
//!   keeps the new value; a field it removes is dropped;
//! - a field whose type changed keeps the new value;
//! - enum values match by variant name, so reordering variants is safe;
//! - lists migrate element by element and maps entry by entry (each element
//!   built from the new sig's defaults); if any can't, the list or map keeps
//!   the new value;
//! - opaque values are kept as they are: the host still owns them;
//! - function values are rebound to the new program's function of the same
//!   name, if it still has one;
//! - a task still running is kept as it is, with the host's half still
//!   attached, if it produces the same type; a done task's value migrates
//!   like any other;
//! - objects shared in the old graph are shared in the new one.

use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use tlang_check::Program;
use tlang_check::decls::Decl;
use tlang_check::ty::Ty;

use crate::task::TaskObj;
use crate::value::{SigObj, UNASSIGNED, Value};
use crate::vm::Vm;

/// The function values held in `state`, and where (the sig field holding
/// them, directly or in a list or map): what a reload passes the checker so
/// the new program can still call them ([`tlang_check::check_seeded`]).
pub fn function_seeds(program: &Program, state: &Value) -> Vec<tlang_check::ValueSeed> {
    fn walk(
        program: &Program,
        value: &Value,
        slot: Option<(&str, &str)>,
        seen: &mut Vec<*const SigObj>,
        out: &mut Vec<tlang_check::ValueSeed>,
    ) {
        match value {
            Value::Func(id) if *id != UNASSIGNED => {
                if let Some((sig, field)) = slot {
                    let seed = tlang_check::ValueSeed {
                        func: program.decls.funcs[*id as usize].name.clone(),
                        sig: sig.to_string(),
                        field: field.to_string(),
                    };
                    if !out.contains(&seed) {
                        out.push(seed);
                    }
                }
            }
            Value::Sig(obj) => {
                if seen.contains(&Rc::as_ptr(obj)) {
                    return;
                }
                seen.push(Rc::as_ptr(obj));
                let def = program.decls.sig(obj.sig);
                for (field, v) in def.fields.iter().zip(obj.fields.borrow().iter()) {
                    walk(program, v, Some((&def.name, &field.name)), seen, out);
                }
            }
            Value::List(list) => {
                for v in list.items.borrow().iter() {
                    walk(program, v, slot, seen, out);
                }
            }
            Value::Map(map) => {
                for (_, v) in map.entries.borrow().iter() {
                    walk(program, v, slot, seen, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(program, state, None, &mut Vec::new(), &mut out);
    out
}

/// The result of [`migrate`].
pub struct Migration {
    /// The new program's roots, in the order they were passed, or `None` if
    /// the old roots can't be carried over (a root's sig was renamed or
    /// replaced). It's all or nothing: roots can share objects, so keeping
    /// some and starting others fresh would mix two worlds.
    pub roots: Option<Vec<Value>>,
    /// What didn't carry over as it was, one line each.
    pub notes: Vec<String>,
}

impl Migration {
    /// Whether the old state was carried over.
    pub fn kept(&self) -> bool {
        self.roots.is_some()
    }

    fn refused(note: String) -> Self {
        Migration {
            roots: None,
            notes: vec![note],
        }
    }
}

impl fmt::Display for Migration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.roots, self.notes.is_empty()) {
            (None, _) => write!(f, "state not kept: {}", self.notes.join("; ")),
            (Some(_), true) => f.write_str("state kept"),
            (Some(_), false) => write!(f, "state kept, except: {}", self.notes.join("; ")),
        }
    }
}

/// Copy `roots`, built by `old`, onto `onto`, values of `vm`'s program: the
/// first root onto the first value, and so on. The roots migrate together,
/// so an object two of them reach is still one object.
pub fn migrate<H>(old: &Program, vm: &mut Vm<H>, roots: &[Value], onto: Vec<Value>) -> Migration {
    if roots.len() != onto.len() {
        return Migration::refused(format!(
            "{} roots, but {} new values to carry them onto",
            roots.len(),
            onto.len()
        ));
    }
    // Check every root before filling any, so a renamed root leaves all of
    // `onto` as it was.
    let mut pairs = Vec::with_capacity(roots.len());
    for (state, onto) in roots.iter().zip(&onto) {
        let (Value::Sig(old_obj), Value::Sig(new_obj)) = (state, onto) else {
            return Migration::refused("a root isn't a sig".to_string());
        };
        let old_name = old.decls.sig(old_obj.sig).name.clone();
        let new_name = vm.program().decls.sig(new_obj.sig).name.clone();
        if old_name != new_name {
            return Migration::refused(format!(
                "the state was a `{old_name}` and is now a `{new_name}`"
            ));
        }
        pairs.push((old_obj, new_obj.clone(), new_name));
    }

    let mut m = Migrator {
        old,
        vm,
        memo: HashMap::new(),
        tasks: HashMap::new(),
        notes: Vec::new(),
    };
    let mut migrated = Vec::with_capacity(pairs.len());
    let mut ok = true;
    for ((old_obj, new_obj, name), onto) in pairs.into_iter().zip(onto) {
        // Reached already, from an earlier root: the same object.
        if let Some(done) = m.memo.get(&Rc::as_ptr(old_obj)) {
            match done {
                Some(value) => migrated.push(value.clone()),
                None => ok = false,
            }
            continue;
        }
        m.memo.insert(Rc::as_ptr(old_obj), Some(onto.clone()));
        if m.fill(old_obj, new_obj, &name) {
            migrated.push(onto);
        } else {
            m.memo.insert(Rc::as_ptr(old_obj), None);
            ok = false;
        }
    }
    let mut notes = m.notes;
    notes.dedup();
    Migration {
        roots: ok.then_some(migrated),
        notes,
    }
}

struct Migrator<'a, H> {
    old: &'a Program,
    vm: &'a mut Vm<H>,
    /// Old sig objects already migrated, so shared objects stay shared and
    /// cycles end. `None`: it couldn't be.
    memo: HashMap<*const SigObj, Option<Value>>,
    /// The same, for tasks.
    tasks: HashMap<*const TaskObj, Option<Value>>,
    notes: Vec<String>,
}

impl<H> Migrator<'_, H> {
    fn note(&mut self, note: String) {
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    /// Copy `old`'s fields onto `new` by name. False if a field the new sig
    /// requires has no value.
    fn fill(&mut self, old: &Rc<SigObj>, new: Rc<SigObj>, path: &str) -> bool {
        let new_fields: Vec<(String, Ty, bool)> = {
            let def = self.vm.program().decls.sig(new.sig);
            def.fields
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    (
                        f.name.clone(),
                        f.ty.clone(),
                        def.required.contains(&(i as u32)),
                    )
                })
                .collect()
        };
        let old_def = self.old.decls.sig(old.sig);
        let old_fields: Vec<(String, Ty)> = old_def
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.ty.clone()))
            .collect();

        let mut ok = true;
        for (i, (name, new_ty, required)) in new_fields.iter().enumerate() {
            let field_path = format!("{path}.{name}");
            // A field new in this code keeps the new value.
            if let Some(j) = old_fields.iter().position(|(n, _)| n == name) {
                let old_value = old.fields.borrow()[j].clone();
                let current = new.fields.borrow()[i].clone();
                match self.value(&old_value, &old_fields[j].1, new_ty, &current, &field_path) {
                    Some(v) => new.fields.borrow_mut()[i] = v,
                    None => {
                        let from = self.old.decls.ty_name(&old_fields[j].1);
                        let to = self.vm.program().decls.ty_name(new_ty);
                        if from == to {
                            self.note(format!("reset {field_path}"));
                        } else {
                            self.note(format!("reset {field_path} ({from} → {to})"));
                        }
                    }
                }
            }
            if *required && matches!(new.fields.borrow()[i], Value::Unit) {
                self.note(format!("{field_path} has no value"));
                ok = false;
            }
        }
        for (name, _) in &old_fields {
            if !new_fields.iter().any(|(n, _, _)| n == name) {
                self.note(format!("dropped {path}.{name}"));
            }
        }
        ok
    }

    /// The name of `value`'s sig, if `new_ty` is a union it's no longer a
    /// member of.
    fn left_union(&self, value: &Value, new_ty: &Ty) -> Option<String> {
        let (Ty::Union(n), Value::Sig(obj)) = (new_ty, value) else {
            return None;
        };
        let name = &self.old.decls.sig(obj.sig).name;
        let decls = &self.vm.program().decls;
        let kept = decls.unions[n.index()]
            .members
            .iter()
            .any(|m| decls.sig(*m).name == *name);
        (!kept).then(|| name.clone())
    }

    /// `old` (of `old_ty`) as a value of `new_ty`. `current` is what the new
    /// value holds there now: the base a migrated sig is built on.
    fn value(
        &mut self,
        old: &Value,
        old_ty: &Ty,
        new_ty: &Ty,
        current: &Value,
        path: &str,
    ) -> Option<Value> {
        match (old_ty, new_ty) {
            (Ty::Int, Ty::Int)
            | (Ty::Float, Ty::Float)
            | (Ty::Bool, Ty::Bool)
            | (Ty::Str, Ty::Str) => Some(old.clone()),
            (Ty::Opaque(o), Ty::Opaque(n)) => (self.old.decls.opaques[o.index()].name
                == self.vm.program().decls.opaques[n.index()].name)
                .then(|| old.clone()),
            (Ty::Enum(o), Ty::Enum(n)) => {
                let Value::Enum(index) = old else { return None };
                let old_def = &self.old.decls.enums[o.index()];
                let new_def = &self.vm.program().decls.enums[n.index()];
                if old_def.name != new_def.name {
                    return None;
                }
                let variant = &old_def.variants[*index as usize];
                match new_def.variants.iter().position(|v| v == variant) {
                    Some(i) => Some(Value::Enum(i as u32)),
                    None => {
                        let note = format!("reset {path} (variant {variant} removed)");
                        self.note(note);
                        Some(current.clone())
                    }
                }
            }
            (Ty::List(old_elem), Ty::List(new_elem)) => {
                let Value::List(list) = old else { return None };
                let items = list.items.borrow().clone();
                let mut migrated = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    // An element whose sig left its union has no place in
                    // the list.
                    if let Some(name) = self.left_union(item, new_elem) {
                        self.note(format!("dropped {path}[{i}] ({name} left the union)"));
                        continue;
                    }
                    // Elements have nothing in the new value to build on.
                    let base = match &**new_elem {
                        Ty::Sig(id) => self.vm.new_sig_by_id(*id).unwrap_or(Value::Unit),
                        _ => Value::Unit,
                    };
                    migrated.push(self.value(
                        item,
                        old_elem,
                        new_elem,
                        &base,
                        &format!("{path}[]"),
                    )?);
                }
                Some(Value::list(migrated))
            }
            (Ty::Map(old_key, old_value), Ty::Map(new_key, new_value)) => {
                let Value::Map(map) = old else { return None };
                let entries: Vec<(Value, Value)> = map
                    .entries
                    .borrow()
                    .iter()
                    .map(|(k, v)| (k.to_value(), v.clone()))
                    .collect();
                let mut migrated = crate::value::MapData::default();
                for (k, v) in &entries {
                    if let Some(name) = self.left_union(v, new_value) {
                        self.note(format!(
                            "dropped an entry of {path} ({name} left the union)"
                        ));
                        continue;
                    }
                    let key =
                        self.value(k, old_key, new_key, &Value::Unit, &format!("{path}[]"))?;
                    let base = match &**new_value {
                        Ty::Sig(id) => self.vm.new_sig_by_id(*id).unwrap_or(Value::Unit),
                        _ => Value::Unit,
                    };
                    let value = self.value(v, old_value, new_value, &base, &format!("{path}[]"))?;
                    migrated.insert(crate::value::MapKey::from_value(&key), value);
                }
                Some(Value::Map(Rc::new(crate::value::MapObj {
                    entries: std::cell::RefCell::new(migrated),
                    frozen: std::cell::Cell::new(false),
                })))
            }
            (Ty::Func(..), Ty::Func(..)) => {
                // Same type by name, then the same function by name: a
                // reload rebinds a stored function to its new code.
                if self.old.decls.ty_name(old_ty) != self.vm.program().decls.ty_name(new_ty) {
                    return None;
                }
                let Value::Func(id) = old else { return None };
                if *id == UNASSIGNED {
                    return Some(old.clone());
                }
                let name = self.old.decls.funcs[*id as usize].name.clone();
                match self.vm.program().decls.names.get(&name) {
                    Some(Decl::Func(new)) => Some(Value::Func(new.0)),
                    _ => {
                        self.note(format!("reset {path} (function `{name}` is gone)"));
                        Some(current.clone())
                    }
                }
            }
            (Ty::Task(old_held), Ty::Task(new_held)) => {
                let Value::Task(task) = old else { return None };
                if (**old_held == Ty::Unit) != (**new_held == Ty::Unit) {
                    return None;
                }
                if let Some(done) = self.tasks.get(&Rc::as_ptr(task)) {
                    return done.clone();
                }
                let held = match task.value() {
                    Some(held) if **new_held != Ty::Unit => held,
                    // Nothing of the old program is in it: a bare task, or
                    // one the host hasn't finished, whose value is built
                    // by whichever program first looks. The host's types
                    // don't change in a reload, so the same name is the
                    // same type.
                    _ => {
                        let same = self.old.decls.ty_name(old_ty)
                            == self.vm.program().decls.ty_name(new_ty);
                        return same.then(|| old.clone());
                    }
                };
                // Made before its value, which may lead back to it.
                let migrated = TaskObj::done(Value::Unit);
                let result = Value::Task(migrated.clone());
                self.tasks.insert(Rc::as_ptr(task), Some(result.clone()));
                let base = match &**new_held {
                    Ty::Sig(id) => self.vm.new_sig_by_id(*id).unwrap_or(Value::Unit),
                    _ => Value::Unit,
                };
                match self.value(&held, old_held, new_held, &base, path) {
                    Some(value) => {
                        migrated.set_done(value);
                        Some(result)
                    }
                    None => {
                        self.tasks.insert(Rc::as_ptr(task), None);
                        None
                    }
                }
            }
            // A union's value keeps its member when the member is still in
            // it, and takes the default when not. A sig field that became a
            // union holding that sig keeps its value too.
            (Ty::Union(_) | Ty::Sig(_), Ty::Union(n)) => {
                if let Ty::Union(o) = old_ty {
                    let new_name = &self.vm.program().decls.unions[n.index()].name;
                    if self.old.decls.unions[o.index()].name != *new_name {
                        return None;
                    }
                }
                let Value::Sig(old_obj) = old else {
                    return None;
                };
                let name = self.old.decls.sig(old_obj.sig).name.clone();
                let decls = &self.vm.program().decls;
                let member = decls.unions[n.index()]
                    .members
                    .iter()
                    .copied()
                    .find(|m| decls.sig(*m).name == name);
                match member {
                    Some(m) => self.value(old, &Ty::Sig(old_obj.sig), &Ty::Sig(m), current, path),
                    None => {
                        self.note(format!("reset {path} ({name} left the union)"));
                        Some(current.clone())
                    }
                }
            }
            (Ty::Sig(o), Ty::Sig(n)) => {
                let Value::Sig(old_obj) = old else {
                    return None;
                };
                let new_name = self.vm.program().decls.sig(*n).name.clone();
                if self.old.decls.sig(*o).name != new_name {
                    return None;
                }
                if let Some(done) = self.memo.get(&Rc::as_ptr(old_obj)) {
                    return done.clone();
                }
                let base = match current {
                    Value::Sig(obj) if obj.sig == *n => obj.clone(),
                    _ => match self.vm.new_sig_by_id(*n) {
                        Some(Value::Sig(obj)) => obj,
                        _ => return None,
                    },
                };
                let result = Value::Sig(base.clone());
                self.memo.insert(Rc::as_ptr(old_obj), Some(result.clone()));
                if self.fill(old_obj, base, path) {
                    Some(result)
                } else {
                    self.memo.insert(Rc::as_ptr(old_obj), None);
                    None
                }
            }
            _ => None,
        }
    }
}
