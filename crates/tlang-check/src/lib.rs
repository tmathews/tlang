//! Type checker for tlang.
//!
//! Resolves names across all files, checks sigs structurally at function
//! parameters, and instantiates each function once per set of concrete
//! argument types (`docs/syntax.md` §5).
//!
//! Every function is first checked with its declared parameter types, which
//! catches ordinary mistakes at the definition. Each further instance is
//! checked with the concrete types it was called with; errors that only
//! appear there are reported at the call site where those types came in
//! (`docs/syntax.md` §10).

mod body;
pub mod decls;
pub mod hir;
mod instances;
pub mod ty;

use std::collections::HashMap;
use std::fmt::Write;

use tlang_syntax::{Diagnostic, Label, Span, ast};

use decls::{Decl, Decls};
use instances::{InstanceInfo, Instances};
use ty::*;

/// A fully checked program: declarations and every function instance.
pub struct Program {
    pub decls: Decls,
    /// Indexed by `InstanceId`.
    pub instances: Vec<hir::Instance>,
    /// Calls through function values, indexed by `CallValue`'s site.
    pub value_sites: Vec<hir::ValueSite>,
}

impl Program {
    /// The instance checked with `func`'s declared parameter types.
    pub fn instance_of(&self, func: &str) -> Option<InstanceId> {
        let Some(Decl::Func(id)) = self.decls.names.get(func) else {
            return None;
        };
        let def = &self.decls.funcs[id.index()];
        self.instances
            .iter()
            .position(|i| i.func == *id && i.args.iter().eq(def.params.iter().map(|p| &p.ty)))
            .map(|i| InstanceId(i as u32))
    }

    /// One line per instance, e.g. `reset(d particle)`. For tests and
    /// `tlang check --instances`.
    pub fn dump_instances(&self) -> String {
        let mut lines: Vec<String> = self
            .instances
            .iter()
            .map(|inst| {
                let def = &self.decls.funcs[inst.func.index()];
                let params: Vec<String> = def
                    .params
                    .iter()
                    .zip(&inst.args)
                    .map(|(p, ty)| format!("{} {}", p.name, self.decls.ty_name(ty)))
                    .collect();
                // The return type, where it follows the arguments.
                let ret = match &def.type_names {
                    Some(_) if inst.ret != Ty::Unit => {
                        format!(" {}", self.decls.ty_name(&inst.ret))
                    }
                    _ => String::new(),
                };
                format!("{}({}){ret}", def.name, params.join(", "))
            })
            .collect();
        lines.sort();
        let mut out = String::new();
        for line in lines {
            let _ = writeln!(out, "{line}");
        }
        out
    }
}

/// Check a whole program. Returns every error found, not just the first.
pub fn check(files: &[ast::File]) -> Result<Program, Vec<Diagnostic>> {
    check_seeded(files, &[])
}

/// A function value a hot reload carries over: the function, and the sig
/// field (or list or map in it) that holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueSeed {
    pub func: String,
    pub sig: String,
    pub field: String,
}

/// [`check`], treating each seed's function as a value of its field's
/// function type, as if the code still stored it there. A reload passes
/// the functions its state holds, so calls through them have versions even
/// when the code that stored them is gone. Seeds that no longer fit (the
/// function, sig or field changed) are skipped: migration resets those.
pub fn check_seeded(files: &[ast::File], seeds: &[ValueSeed]) -> Result<Program, Vec<Diagnostic>> {
    let mut diags = Vec::new();
    let mut decls = decls::collect(files, &mut diags);
    check_consts(&mut decls, files, &mut diags);
    check_defaults(&mut decls, &mut diags);

    let mut instances = Instances::default();
    for seed in seeds {
        let (Some(Decl::Func(func)), Some(Decl::Sig(sig))) =
            (decls.names.get(&seed.func), decls.names.get(&seed.sig))
        else {
            continue;
        };
        let Some((_, field)) = decls.sig(*sig).field(&seed.field) else {
            continue;
        };
        let mut slot = &field.ty;
        while let Ty::List(inner) | Ty::Map(_, inner) = slot {
            slot = inner;
        }
        let def = &decls.funcs[func.index()];
        let own = Ty::Func(
            def.params.iter().map(|p| p.ty.clone()).collect(),
            Box::new(def.ret.clone()),
        );
        if body::func_fits(&decls, &own, slot) {
            instances.value_funcs.push((slot.clone(), *func, def.span));
        }
    }
    for (id, def) in decls.funcs.iter().enumerate() {
        let args = def.params.iter().map(|p| p.ty.clone()).collect();
        instances.request(FuncId(id as u32), args, None);
    }
    // The host calls an extern's callback parameter with exactly its
    // declared types: a call site like any other.
    for def in &decls.externs {
        for p in &def.params {
            if let Ty::Func(params, _) = &p.ty {
                instances.sites.push(instances::ValueSite {
                    callee: p.ty.clone(),
                    caller: None,
                    span: p.span,
                    args: params
                        .iter()
                        .map(|ty| instances::CreatorArg {
                            span: p.span,
                            name: None,
                            ty: ty.clone(),
                        })
                        .collect(),
                    table: Vec::new(),
                });
            }
        }
    }

    // Check every instance, then give each call through a function value
    // the versions it needs, which may need checking in turn.
    loop {
        check_queued(files, &decls, &mut instances);
        resolve_value_calls(&decls, &mut instances);
        if instances.queue.is_empty() {
            break;
        }
    }

    report_instances(&decls, &mut instances, &mut diags);
    if !diags.is_empty() {
        diags.sort_by_key(|d| {
            d.labels
                .iter()
                .find(|l| l.primary)
                .map(|l| (l.span.file.index(), l.span.start))
        });
        return Err(diags);
    }
    let value_sites = instances
        .sites
        .iter()
        .map(|site| hir::ValueSite {
            callee: site.callee.clone(),
            table: site.table.clone(),
        })
        .collect();
    let instances = instances
        .list
        .into_iter()
        .map(|i| i.hir.expect("every instance is checked"))
        .collect();
    Ok(Program {
        decls,
        instances,
        value_sites,
    })
}

/// Check every queued instance.
fn check_queued(files: &[ast::File], decls: &Decls, instances: &mut Instances) {
    while let Some(id) = instances.queue.pop_front() {
        let info = &instances.list[id.index()];
        let (func, args) = (info.func, info.args.clone());
        let def = &decls.funcs[func.index()];
        let (file, item) = def.ast;
        let body = match &files[file].items[item] {
            ast::Item::Func(f) => &f.body,
            ast::Item::Test(t) => &t.body,
            _ => unreachable!("FuncDef points at a func or test item"),
        };
        let (hir, errors) = body::check_function(decls, instances, id, func, def, body, &args);
        let info = &mut instances.list[id.index()];
        info.hir = Some(hir);
        info.errors = errors;
    }
}

/// Give each call through a function value a version of every function
/// that can reach it, for the types it passes. A function reaches a
/// function type when it was made into a value of that type, or of a type
/// whose values were later used as it.
fn resolve_value_calls(decls: &Decls, instances: &mut Instances) {
    // Each function that reaches a type, with where it became a value and
    // the type it became.
    let mut reach: HashMap<Ty, Vec<(FuncId, Span, Ty)>> = HashMap::new();
    for (ty, func, span) in &instances.value_funcs {
        let funcs = reach.entry(ty.clone()).or_default();
        if !funcs.iter().any(|(f, ..)| f == func) {
            funcs.push((*func, *span, ty.clone()));
        }
    }
    loop {
        let mut changed = false;
        for (from, to) in &instances.value_edges {
            let incoming = reach.get(from).cloned().unwrap_or_default();
            let funcs = reach.entry(to.clone()).or_default();
            for (func, span, ty) in incoming {
                if !funcs.iter().any(|(f, ..)| *f == func) {
                    funcs.push((func, span, ty));
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    for index in 0..instances.sites.len() {
        let Some(funcs) = reach.get(&instances.sites[index].callee) else {
            continue;
        };
        for (func, stored, stored_ty) in funcs {
            let func = *func;
            let site = &instances.sites[index];
            if site.table.iter().any(|(f, _)| *f == func) {
                continue;
            }
            let def = &decls.funcs[func.index()];
            if def.params.len() != site.args.len() {
                continue;
            }
            let mut args = Vec::new();
            let mut differing = Vec::new();
            for (param, arg) in def.params.iter().zip(&site.args) {
                if param.ty.contains_sig() && !arg.ty.is_error() && arg.ty != param.ty {
                    args.push(arg.ty.clone());
                    differing.push(arg.clone());
                } else {
                    args.push(param.ty.clone());
                }
            }
            let creator = match (differing.is_empty(), site.caller) {
                (false, Some(caller)) => Some(instances::Creator {
                    caller,
                    callee: site.span,
                    args: differing,
                    via: Some(instances::Via {
                        stored: *stored,
                        stored_ty: stored_ty.clone(),
                        called_ty: site.callee.clone(),
                    }),
                }),
                _ => None,
            };
            let instance = instances.request(func, args, creator);
            instances.sites[index].table.push((func, instance));
        }
    }
}

/// Check top-level constants in dependency order, so each can use the ones
/// it refers to.
fn check_consts(decls: &mut Decls, files: &[ast::File], diags: &mut Vec<Diagnostic>) {
    fn binding(files: &[ast::File], at: (usize, usize)) -> &ast::Binding {
        let ast::Item::Const(b) = &files[at.0].items[at.1] else {
            unreachable!("ConstDef points at a const item")
        };
        b
    }

    fn refs(expr: &ast::Expr, decls: &Decls, ns: Option<&str>, out: &mut Vec<ConstId>) {
        use ast::ExprKind::*;
        match &expr.kind {
            Name(n) => {
                if let Some(Decl::Const(id)) = decls.lookup(n, ns) {
                    out.push(*id);
                }
            }
            List(items) => items.iter().for_each(|e| refs(e, decls, ns, out)),
            Map(entries) => entries.iter().for_each(|(k, v)| {
                refs(k, decls, ns, out);
                refs(v, decls, ns, out);
            }),
            Unary { operand, .. } => refs(operand, decls, ns, out),
            Binary { lhs, rhs, .. } => {
                refs(lhs, decls, ns, out);
                refs(rhs, decls, ns, out);
            }
            Call { args, .. } => args.iter().for_each(|a| refs(&a.value, decls, ns, out)),
            CallValue { callee, args } => {
                refs(callee, decls, ns, out);
                args.iter().for_each(|a| refs(&a.value, decls, ns, out));
            }
            Field { base, .. } | Is { value: base, .. } => refs(base, decls, ns, out),
            Index { base, index } => {
                refs(base, decls, ns, out);
                refs(index, decls, ns, out);
            }
            Slice { base, start, end } => {
                refs(base, decls, ns, out);
                refs(start, decls, ns, out);
                refs(end, decls, ns, out);
            }
            Int(_) | Float(_) | Str(_) | Bool(_) => {}
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Todo,
        Visiting,
        Done,
    }

    fn visit(
        id: ConstId,
        decls: &mut Decls,
        files: &[ast::File],
        state: &mut [State],
        diags: &mut Vec<Diagnostic>,
    ) {
        match state[id.index()] {
            State::Done => return,
            State::Visiting => {
                let c = &decls.consts[id.index()];
                diags.push(
                    Diagnostic::error(format!("constant `{}` depends on itself", c.name))
                        .with_label(Label::primary(c.span, "")),
                );
                return;
            }
            State::Todo => {}
        }
        state[id.index()] = State::Visiting;
        let b = binding(files, decls.consts[id.index()].ast);
        let mut deps = Vec::new();
        let ns = decls.consts[id.index()].namespace.clone();
        refs(&b.value, decls, ns.as_deref(), &mut deps);
        for dep in deps {
            visit(dep, decls, files, state, diags);
        }

        let annotated =
            b.ty.as_ref()
                .map(|t| decls.resolve_type(t, ns.as_deref(), diags));
        let (value, errors) = body::check_const(decls, ns.as_deref(), &b.value, annotated.as_ref());
        diags.extend(errors);
        let ty = annotated.unwrap_or_else(|| value.ty.clone());
        if !const_type_ok(&ty) {
            diags.push(
                Diagnostic::error(format!("constants can't hold `{}`", decls.ty_name(&ty)))
                    .with_label(Label::primary(b.value.span, ""))
                    .with_note(
                        "constants hold `int`, `float`, `bool`, `str`, enums, or lists and maps of those",
                    ),
            );
        }
        let def = &mut decls.consts[id.index()];
        def.ty = ty;
        def.value = Some(value);
        state[id.index()] = State::Done;
    }

    fn const_type_ok(ty: &Ty) -> bool {
        match ty {
            Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Enum(_) | Ty::Error => true,
            Ty::List(elem) | Ty::Map(_, elem) => const_type_ok(elem),
            _ => false,
        }
    }

    let mut state = vec![State::Todo; decls.consts.len()];
    for id in 0..decls.consts.len() {
        visit(ConstId(id as u32), decls, files, &mut state, diags);
    }
}

/// Check each field default where it is declared, then share the result
/// with every sig that embeds the field.
fn check_defaults(decls: &mut Decls, diags: &mut Vec<Diagnostic>) {
    let mut checked = HashMap::new();
    for sig in 0..decls.sigs.len() {
        for field in 0..decls.sigs[sig].fields.len() {
            let f = &decls.sigs[sig].fields[field];
            let Some(default) = &f.default_ast else {
                continue;
            };
            let ns = decls.sigs[sig].namespace.clone();
            let (value, errors) = body::check_const(decls, ns.as_deref(), default, Some(&f.ty));
            diags.extend(errors);
            checked.insert(f.origin, value);
        }
    }
    for sig in &mut decls.sigs {
        for field in &mut sig.fields {
            field.default = checked.get(&field.origin).cloned();
        }
    }
    check_default_cycles(decls, diags);
}

/// Constructing a sig evaluates every field default, and a field with no
/// default constructs its sig's default. If that leads back to the same
/// sig, construction never finishes: `kids [node] = [node()]`. Cycles made
/// only of plain sig fields were already reported as containment cycles.
fn check_default_cycles(decls: &Decls, diags: &mut Vec<Diagnostic>) {
    fn constructs(expr: &hir::Expr, out: &mut Vec<SigId>) {
        use hir::ExprKind::*;
        match &expr.kind {
            Construct { sig, copy, fields } => {
                out.push(*sig);
                copy.iter().for_each(|c| constructs(c, out));
                fields.iter().for_each(|(_, f)| constructs(f, out));
            }
            List(items) => items.iter().for_each(|e| constructs(e, out)),
            Map(entries) => entries.iter().for_each(|(k, v)| {
                constructs(k, out);
                constructs(v, out);
            }),
            Unary(_, e) | Convert(e) | Field(e, _) | IsSig(e, _) => constructs(e, out),
            Binary(_, a, b) | Index(a, b) => {
                constructs(a, out);
                constructs(b, out);
            }
            Slice(a, b, c) => {
                constructs(a, out);
                constructs(b, out);
                constructs(c, out);
            }
            Call(_, args) | CallExtern(_, args) => args.iter().for_each(|e| constructs(e, out)),
            CallValue(callee, args, _) => {
                constructs(callee, out);
                args.iter().for_each(|e| constructs(e, out));
            }
            Int(_) | Float(_) | Str(_) | Bool(_) | Local(_) | Const(_) | Variant(..)
            | FuncRef(_) | Error => {}
        }
    }

    // Edges: (to, field index, whether it comes from a default expression).
    let edges: Vec<Vec<(SigId, u32, bool)>> = decls
        .sigs
        .iter()
        .map(|sig| {
            let mut out = Vec::new();
            for (i, field) in sig.fields.iter().enumerate() {
                match (&field.default, &field.ty) {
                    (Some(default), _) => {
                        let mut targets = Vec::new();
                        constructs(default, &mut targets);
                        out.extend(targets.into_iter().map(|t| (t, i as u32, true)));
                    }
                    (None, Ty::Sig(inner)) => out.push((*inner, i as u32, false)),
                    // A union field defaults to its first member's default.
                    (None, Ty::Union(u)) => {
                        if let Some(first) = decls.unions[u.index()].members.first() {
                            out.push((*first, i as u32, true));
                        }
                    }
                    _ => {}
                }
            }
            out
        })
        .collect();

    fn visit(
        id: SigId,
        edges: &[Vec<(SigId, u32, bool)>],
        path: &mut Vec<(SigId, u32, bool)>,
        done: &mut Vec<bool>,
        decls: &Decls,
        diags: &mut Vec<Diagnostic>,
    ) {
        if done[id.index()] {
            return;
        }
        if let Some(pos) = path.iter().position(|(s, _, _)| *s == id) {
            let cycle = &path[pos..];
            if let Some(i) = cycle.iter().position(|(_, _, from_default)| *from_default) {
                let (sig, field, _) = cycle[i];
                let target = cycle.get(i + 1).map_or(id, |next| next.0);
                let field = &decls.sig(sig).fields[field as usize];
                let span = field.default.as_ref().map_or(field.span, |d| d.span);
                let (name, target) = (&decls.sig(id).name, &decls.sig(target).name);
                let label = if target == name {
                    format!("this constructs `{name}` again")
                } else {
                    format!("this constructs `{target}`, which leads back to `{name}`")
                };
                diags.push(
                    Diagnostic::error(format!("constructing `{name}` would never finish"))
                        .with_label(Label::primary(span, label))
                        .with_note("every default is evaluated when a sig is constructed, so a default can't build the sig it belongs to, even inside a list")
                        .with_note("help: default to an empty list and add elements after construction"),
                );
            }
            return;
        }
        for &(to, field, from_default) in &edges[id.index()] {
            path.push((id, field, from_default));
            visit(to, edges, path, done, decls, diags);
            path.pop();
        }
        done[id.index()] = true;
    }

    let mut done = vec![false; decls.sigs.len()];
    for id in 0..decls.sigs.len() {
        visit(
            SigId(id as u32),
            &edges,
            &mut Vec::new(),
            &mut done,
            decls,
            diags,
        );
    }
}

/// Report errors from every instance. Errors in an instance checked with
/// declared types are reported where they are. Errors found only in an
/// instance for other types are reported at the call that brought those
/// types in, with the offending line in the body as a secondary label.
fn report_instances(decls: &Decls, instances: &mut Instances, diags: &mut Vec<Diagnostic>) {
    // A function whose definition has errors gets those fixed first;
    // its other instances would only repeat them in other words.
    let mut broken: Vec<bool> = vec![false; decls.funcs.len()];
    for info in &instances.list {
        if info.identity && !info.errors.is_empty() {
            broken[info.func.index()] = true;
        }
    }

    for index in 0..instances.list.len() {
        let info = &instances.list[index];
        if info.identity {
            diags.extend(std::mem::take(&mut instances.list[index].errors));
            continue;
        }
        if broken[info.func.index()] || info.errors.is_empty() {
            continue;
        }
        for error in &info.errors {
            diags.push(instantiation_error(
                decls,
                &instances.list,
                InstanceId(index as u32),
                error,
            ));
        }
    }
}

fn instantiation_error(
    decls: &Decls,
    list: &[InstanceInfo],
    failing: InstanceId,
    error: &Diagnostic,
) -> Diagnostic {
    // Walk up from the failing instance to the call in code that was
    // checked with declared types: that is where the concrete types came in.
    let mut frames = Vec::new();
    let mut current = failing;
    loop {
        let info = &list[current.index()];
        let creator = &info.creators[0];
        frames.push((current, creator));
        if list[creator.caller.index()].identity {
            break;
        }
        current = creator.caller;
    }
    frames.reverse();

    let (outer_instance, outer) = frames[0];
    let outer_func = &decls.funcs[list[outer_instance.index()].func.index()];
    let types: Vec<String> = outer
        .args
        .iter()
        .map(|a| format!("`{}`", decls.ty_name(&a.ty)))
        .collect();
    let mut diag = Diagnostic::error(format!(
        "{} can't be passed to `{}`",
        types.join(", "),
        outer_func.name
    ));
    for arg in &outer.args {
        let label = match &arg.name {
            Some(name) => format!("`{name}` is `{}`", decls.ty_name(&arg.ty)),
            None => format!("this is `{}`", decls.ty_name(&arg.ty)),
        };
        diag = diag.with_label(Label::primary(arg.span, label));
    }

    let failing_func = &decls.funcs[list[failing.index()].func.index()];
    if let Some(cause) = error.labels.iter().find(|l| l.primary) {
        let detail = if cause.message.is_empty() {
            error.message.clone()
        } else {
            format!("{}: {}", error.message, cause.message)
        };
        diag = diag.with_label(Label::secondary(
            cause.span,
            format!("in `{}`, {detail}", failing_func.name),
        ));
    }

    // Calls through function values: where the function became the value,
    // and why the checker counts it as reaching this call.
    let mut reach_notes = Vec::new();
    for (instance, creator) in &frames {
        if let Some(via) = &creator.via {
            let def = &decls.funcs[list[instance.index()].func.index()];
            let stored = decls.ty_name(&via.stored_ty);
            let called = decls.ty_name(&via.called_ty);
            diag = diag.with_label(Label::secondary(
                via.stored,
                format!("`{}` becomes a `{stored}` here", def.name),
            ));
            let path = if stored == called {
                String::new()
            } else {
                format!(", and `{stored}` values are used as `{called}`")
            };
            reach_notes.push(format!(
                "`{}` is stored as a `{stored}`{path}: a call through any `{called}` \
                 may run it, so it must accept what each such call passes",
                def.name
            ));
        }
    }

    // Each call between the outer one and the failing function.
    for (instance, creator) in &frames[1..] {
        let def = &decls.funcs[list[instance.index()].func.index()];
        let passed: Vec<String> = creator
            .args
            .iter()
            .map(|a| format!("`{}`", decls.ty_name(&a.ty)))
            .collect();
        diag = diag.with_label(Label::secondary(
            creator.callee,
            format!("which passes {} to `{}`", passed.join(", "), def.name),
        ));
    }

    let failing_info = &list[failing.index()];
    let bound: Vec<String> = failing_func
        .params
        .iter()
        .zip(&failing_info.args)
        .filter(|(p, ty)| **ty != p.ty)
        .map(|(p, ty)| format!("`{}` as `{}`", p.name, decls.ty_name(ty)))
        .collect();
    diag = diag.with_note(format!(
        "`{}` was checked with {}",
        failing_func.name,
        bound.join(", ")
    ));
    for note in reach_notes {
        diag = diag.with_note(note);
    }
    for note in &error.notes {
        diag = diag.with_note(note.clone());
    }
    let others = list[outer_instance.index()].creators.len() - 1;
    if others > 0 {
        let s = if others == 1 { "" } else { "s" };
        diag = diag.with_note(format!("also reached from {others} other call{s}"));
    }
    diag
}
