//! Checks function bodies (and constant expressions) and lowers them to HIR.
//!
//! Types are exact everywhere except function parameters whose type
//! contains a sig: those are matched structurally and the call requests an
//! instance of the callee for the concrete argument types.

use std::collections::HashSet;

use tlang_syntax::{Diagnostic, Label, Span, ast};

use crate::decls::{Decl, Decls, Depth, FuncDef, with_suggestion};
use crate::hir::{self, LocalKind};
use crate::instances::{Creator, CreatorArg, Instances, ValueSite};
use crate::ty::*;

pub(crate) struct FnChecker<'c> {
    decls: &'c Decls,
    /// `None` when checking a constant expression: no calls, no locals.
    instances: Option<&'c mut Instances>,
    this: Option<InstanceId>,
    fn_name: String,
    /// The namespace the checked code is declared in.
    ns: Option<String>,
    ret: Ty,
    locals: Vec<hir::Local>,
    scopes: Vec<Vec<(String, LocalId)>>,
    loops: u32,
    /// The `defer` being checked: its code can't jump out of it.
    deferring: Option<Span>,
    /// The type names the parameters introduced, as this version's types.
    type_names: Vec<(String, Ty)>,
    pub errors: Vec<Diagnostic>,
}

pub(crate) fn check_function(
    decls: &Decls,
    instances: &mut Instances,
    this: InstanceId,
    func: FuncId,
    def: &FuncDef,
    body: &ast::Block,
    args: &[Ty],
) -> (hir::Instance, Vec<Diagnostic>) {
    // With type names, the return type follows the arguments.
    let ret = def.ret_for(args);
    let mut c = FnChecker {
        decls,
        instances: Some(instances),
        this: Some(this),
        fn_name: def.name.clone(),
        ns: def.namespace.clone(),
        ret: ret.clone(),
        locals: Vec::new(),
        scopes: vec![Vec::new()],
        loops: 0,
        deferring: None,
        type_names: Vec::new(),
        errors: Vec::new(),
    };
    let params = def
        .params
        .iter()
        .zip(args)
        .map(|(p, ty)| c.declare_param(&p.name, p.span, ty.clone()))
        .collect();
    if let Some(names) = &def.type_names {
        let types = names.bind(args).unwrap_or_else(|_| names.bounds());
        c.type_names = names
            .names
            .iter()
            .zip(types)
            .map(|((name, ..), ty)| (name.clone(), ty))
            .collect();
    }
    let body = c.block(body);
    if def.ret != Ty::Unit && !def.ret.is_error() && !diverges(&body) {
        c.errors.push(
            Diagnostic::error(format!(
                "`{}` doesn't return a value on every path",
                def.name
            ))
            .with_label(Label::primary(
                def.span,
                format!("must return `{}`", decls.ty_name(&def.ret)),
            )),
        );
    }
    let instance = hir::Instance {
        func,
        args: args.to_vec(),
        params,
        locals: c.locals,
        ret,
        body,
    };
    (instance, c.errors)
}

/// Check a constant expression (top-level `const` or a field default).
pub(crate) fn check_const(
    decls: &Decls,
    ns: Option<&str>,
    expr: &ast::Expr,
    expected: Option<&Ty>,
) -> (hir::Expr, Vec<Diagnostic>) {
    let mut c = FnChecker {
        decls,
        instances: None,
        this: None,
        fn_name: String::new(),
        ns: ns.map(str::to_string),
        ret: Ty::Unit,
        locals: Vec::new(),
        scopes: vec![Vec::new()],
        loops: 0,
        deferring: None,
        type_names: Vec::new(),
        errors: Vec::new(),
    };
    let value = c.expr(expr, expected);
    let value = match expected {
        Some(ty) => c.coerce(value, ty),
        None => value,
    };
    (value, c.errors)
}

/// Whether control never reaches the end of `block`.
fn diverges(block: &hir::Block) -> bool {
    block.stmts.iter().any(|stmt| match stmt {
        hir::Stmt::Return(_) | hir::Stmt::Fail(_) => true,
        hir::Stmt::Block(b) => diverges(b),
        hir::Stmt::If {
            branches,
            else_block,
        } => else_block.as_ref().is_some_and(diverges) && branches.iter().all(|(_, b)| diverges(b)),
        hir::Stmt::Match {
            arms,
            default,
            exhaustive,
            ..
        } => {
            arms.iter().all(|(_, b)| diverges(b))
                && match default {
                    Some(b) => diverges(b),
                    None => *exhaustive,
                }
        }
        hir::Stmt::Loop(hir::Loop::Forever, body) => !breaks(body),
        _ => false,
    })
}

/// Whether `block` contains a `break` for the loop it belongs to.
fn breaks(block: &hir::Block) -> bool {
    block.stmts.iter().any(|stmt| match stmt {
        hir::Stmt::Break => true,
        hir::Stmt::Block(b) => breaks(b),
        hir::Stmt::If {
            branches,
            else_block,
        } => branches.iter().any(|(_, b)| breaks(b)) || else_block.as_ref().is_some_and(breaks),
        hir::Stmt::Match { arms, default, .. } => {
            arms.iter().any(|(_, b)| breaks(b)) || default.as_ref().is_some_and(breaks)
        }
        _ => false,
    })
}

/// Whether a function of type `actual` can be used as an `expected`: the
/// same return type, and every argument the expected type accepts is
/// accepted by `actual` (its parameters satisfy `actual`'s).
pub(crate) fn func_fits(decls: &Decls, actual: &Ty, expected: &Ty) -> bool {
    let (Ty::Func(have, have_ret), Ty::Func(want, want_ret)) = (actual, expected) else {
        return false;
    };
    have_ret == want_ret
        && have.len() == want.len()
        && want.iter().zip(have).all(|(w, h)| {
            if h.contains_sig() {
                decls.satisfies(w, h, Depth::Structural).is_ok()
            } else {
                w == h
            }
        })
}

fn root_name(expr: &ast::Expr) -> Option<&str> {
    match &expr.kind {
        ast::ExprKind::Name(name) => Some(name),
        ast::ExprKind::Field { base, .. } | ast::ExprKind::Index { base, .. } => root_name(base),
        _ => None,
    }
}

impl FnChecker<'_> {
    /// Report an expression used for a value it doesn't have.
    fn no_value(&mut self, expr: &hir::Expr) {
        let why = match &expr.kind {
            hir::ExprKind::Unary(ast::UnaryOp::Get, _) => {
                "a bare `task` only finishes: there is nothing to get from it"
            }
            _ => "the function called here has no return type",
        };
        self.simple_error(expr.span, "this doesn't produce a value", why);
    }

    fn ty_name(&self, ty: &Ty) -> String {
        self.decls.ty_name(ty)
    }

    fn error(&mut self, diag: Diagnostic) {
        self.errors.push(diag);
    }

    fn simple_error(&mut self, span: Span, message: impl Into<String>, label: impl Into<String>) {
        self.error(Diagnostic::error(message).with_label(Label::primary(span, label)));
    }

    fn const_context(&self) -> bool {
        self.instances.is_none()
    }

    // ---- Locals ----

    fn lookup(&self, name: &str) -> Option<LocalId> {
        self.scopes
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev())
            .find(|(n, _)| n == name)
            .map(|(_, id)| *id)
    }

    /// Duplicate parameter names were already reported with the signature.
    /// A local named like a function would make `name(...)` ambiguous.
    fn check_not_a_function(&mut self, name: &str, span: Span) {
        if let Some(Decl::Func(_) | Decl::Extern(_)) = self.decls.lookup(name, self.ns.as_deref()) {
            self.error(
                Diagnostic::error(format!("`{name}` is already a function"))
                    .with_label(Label::primary(span, ""))
                    .with_note(format!(
                        "a local can't share a function's name: `{name}(...)` would be ambiguous"
                    )),
            );
        }
    }

    fn declare_param(&mut self, name: &str, span: Span, ty: Ty) -> LocalId {
        self.check_not_a_function(name, span);
        let id = LocalId(self.locals.len() as u32);
        self.locals.push(hir::Local {
            name: name.to_string(),
            ty,
            kind: LocalKind::Param,
            span,
        });
        self.scopes.last_mut().unwrap().push((name.to_string(), id));
        id
    }

    fn declare(&mut self, name: &str, span: Span, ty: Ty, kind: LocalKind) -> Option<LocalId> {
        if name == "_" {
            return None;
        }
        if let Some(previous) = self.lookup(name) {
            let previous = self.locals[previous.index()].span;
            self.error(
                Diagnostic::error(format!("`{name}` is already declared"))
                    .with_label(Label::primary(span, ""))
                    .with_label(Label::secondary(previous, "first declared here"))
                    .with_note("tl doesn't allow shadowing; pick a different name"),
            );
        } else if let Some(Decl::Func(_) | Decl::Extern(_)) =
            self.decls.lookup(name, self.ns.as_deref())
        {
            self.check_not_a_function(name, span);
        } else if let Some(Decl::Const(id)) = self.decls.lookup(name, self.ns.as_deref()) {
            let span_const = self.decls.consts[id.index()].span;
            self.error(
                Diagnostic::error(format!("`{name}` is already a constant"))
                    .with_label(Label::primary(span, ""))
                    .with_label(Label::secondary(span_const, "constant declared here")),
            );
        }
        let id = LocalId(self.locals.len() as u32);
        self.locals.push(hir::Local {
            name: name.to_string(),
            ty,
            kind,
            span,
        });
        self.scopes.last_mut().unwrap().push((name.to_string(), id));
        Some(id)
    }

    // ---- Type comparison ----

    /// Require `expr` to have exactly type `expected`.
    fn coerce(&mut self, expr: hir::Expr, expected: &Ty) -> hir::Expr {
        if expr.ty == *expected || expr.ty.is_error() || expected.is_error() {
            return expr;
        }
        // A member is its union wherever the union is expected: the value
        // is the same sig reference, only its type widens.
        if let (Ty::Sig(sig), Ty::Union(union)) = (&expr.ty, expected) {
            if self.decls.unions[union.index()].index_of(*sig).is_some() {
                return hir::Expr {
                    ty: expected.clone(),
                    ..expr
                };
            }
            let diag = Diagnostic::error("mismatched types")
                .with_label(Label::primary(
                    expr.span,
                    format!(
                        "`{}` isn't a member of `{}`",
                        self.ty_name(&expr.ty),
                        self.ty_name(expected)
                    ),
                ))
                .with_note(self.members_note(*union));
            self.error(diag);
            return expr;
        }
        if func_fits(self.decls, &expr.ty, expected) {
            // Anything passed through the expected type also fits the
            // value's own: record the flow, so the value's functions get
            // versions for calls through the expected type.
            if let Some(instances) = self.instances.as_deref_mut() {
                instances
                    .value_edges
                    .push((expr.ty.clone(), expected.clone()));
            }
            return hir::Expr {
                ty: expected.clone(),
                ..expr
            };
        }
        if expr.ty == Ty::Unit {
            self.no_value(&expr);
            return expr;
        }
        let mut diag = Diagnostic::error("mismatched types").with_label(Label::primary(
            expr.span,
            format!(
                "expected `{}`, found `{}`",
                self.ty_name(expected),
                self.ty_name(&expr.ty)
            ),
        ));
        if let (Ty::Func(have, have_ret), Ty::Func(want, want_ret)) = (&expr.ty, expected) {
            // Say which parameter the function can't take everything for.
            if have_ret != want_ret {
                diag = diag.with_note("a function value's return type must match exactly");
            } else if have.len() == want.len() {
                for (h, w) in have.iter().zip(want) {
                    let reason = if h.contains_sig() {
                        self.decls.satisfies(w, h, Depth::Structural).err()
                    } else if h != w {
                        Some(format!(
                            "expected `{}`, found `{}`",
                            self.ty_name(w),
                            self.ty_name(h)
                        ))
                    } else {
                        None
                    };
                    if let Some(reason) = reason {
                        diag = diag.with_note(format!(
                            "a `{}` can be called with any `{}`, but the function needs more: {reason}",
                            self.ty_name(expected),
                            self.ty_name(w)
                        ));
                        break;
                    }
                }
            }
        }
        if *expected == Ty::Float && expr.ty == Ty::Int {
            diag = diag.with_note(match expr.kind {
                hir::ExprKind::Int(v) => format!("help: float literals need a `.`: `{v}.0`"),
                _ => "help: to convert, use `float(...)`".to_string(),
            });
        } else if *expected == Ty::Int && expr.ty == Ty::Float {
            diag = diag.with_note("help: to convert, use `int(...)` (truncates toward zero)");
        } else if expected.contains_sig() && expr.ty.contains_sig() {
            diag = diag.with_note(
                "sig types must match exactly here; structural matching only happens at function parameters",
            );
            if self
                .decls
                .satisfies(&expr.ty, expected, Depth::Exact)
                .is_ok()
            {
                if let Ty::Sig(id) = expected {
                    let arg = match expr.kind {
                        hir::ExprKind::Local(local) => self.locals[local.index()].name.clone(),
                        _ => "...".to_string(),
                    };
                    diag = diag.with_note(format!(
                        "help: copy it into the right sig: `{}({arg})`",
                        self.decls.sig(*id).name
                    ));
                }
            }
        }
        self.error(diag);
        expr
    }

    // ---- Statements ----

    fn block(&mut self, block: &ast::Block) -> hir::Block {
        self.scopes.push(Vec::new());
        let stmts = block.stmts.iter().filter_map(|s| self.stmt(s)).collect();
        self.scopes.pop();
        hir::Block { stmts }
    }

    fn stmt(&mut self, stmt: &ast::Stmt) -> Option<hir::Stmt> {
        Some(match &stmt.kind {
            ast::StmtKind::Var(b) => self.binding(b, LocalKind::Var)?,
            ast::StmtKind::Const(b) => self.binding(b, LocalKind::Const)?,
            ast::StmtKind::Assign { target, op, value } => self.assign(target, *op, value),
            ast::StmtKind::Transfer { target, value } => self.transfer(target, value)?,
            ast::StmtKind::If {
                branches,
                else_block,
            } => self.if_stmt(branches, else_block.as_ref()),
            ast::StmtKind::For { head, body } => self.for_stmt(head, body),
            ast::StmtKind::Block(body) => hir::Stmt::Block(self.block(body)),
            ast::StmtKind::Match { value, arms } => self.match_stmt(value, arms),
            ast::StmtKind::Return(value) => self.return_stmt(value.as_ref(), stmt.span),
            ast::StmtKind::Break | ast::StmtKind::Continue => {
                let is_break = stmt.kind == ast::StmtKind::Break;
                if self.loops == 0 {
                    let word = if is_break { "break" } else { "continue" };
                    match self.deferring {
                        Some(defer) => self.jump_from_defer(stmt.span, word, defer),
                        None => {
                            self.simple_error(stmt.span, format!("`{word}` outside of a loop"), "")
                        }
                    }
                }
                if is_break {
                    hir::Stmt::Break
                } else {
                    hir::Stmt::Continue
                }
            }
            ast::StmtKind::Assert(cond) => {
                let h = self.expr(cond, Some(&Ty::Bool));
                if h.ty != Ty::Bool && !h.ty.is_error() {
                    let name = self.ty_name(&h.ty);
                    self.simple_error(
                        h.span,
                        "`assert` needs a `bool`",
                        format!("this is `{name}`"),
                    );
                }
                hir::Stmt::Assert(h)
            }
            ast::StmtKind::Fail(message) => {
                let h = self.expr(message, Some(&Ty::Str));
                hir::Stmt::Fail(self.coerce(h, &Ty::Str))
            }
            ast::StmtKind::Defer(body) => {
                // Loops outside the deferred code aren't its to leave.
                let loops = std::mem::replace(&mut self.loops, 0);
                let outer = self.deferring.replace(stmt.span);
                let body = self.block(body);
                self.loops = loops;
                self.deferring = outer;
                hir::Stmt::Defer(body)
            }
            ast::StmtKind::Expr(e) => hir::Stmt::Expr(self.expr(e, None)),
        })
    }

    fn jump_from_defer(&mut self, span: Span, word: &str, defer: Span) {
        self.error(
            Diagnostic::error(format!("`{word}` inside `defer`"))
                .with_label(Label::primary(span, ""))
                .with_label(Label::secondary(defer, "this runs as its block exits"))
                .with_note("deferred code can't jump anywhere else: it always runs to its end"),
        );
    }

    fn binding(&mut self, b: &ast::Binding, kind: LocalKind) -> Option<hir::Stmt> {
        let annotated = b.ty.as_ref().map(|t| {
            self.decls
                .resolve_type_with(t, self.ns.as_deref(), &self.type_names, &mut self.errors)
        });
        let value = self.expr(&b.value, annotated.as_ref());
        let ty = match annotated {
            Some(ty) => {
                let _ = self.coerce(value.clone(), &ty);
                ty
            }
            None => {
                if value.ty == Ty::Unit {
                    self.no_value(&value);
                    Ty::Error
                } else {
                    value.ty.clone()
                }
            }
        };
        let id = self.declare(&b.name.name, b.name.span, ty, kind)?;
        Some(hir::Stmt::Let(id, value))
    }

    /// Check an expression being assigned to. `rebind` is true when the
    /// whole variable is replaced (`x = ...`), not a field or element.
    fn place(&mut self, target: &ast::Expr) -> hir::Expr {
        let h = self.expr(target, None);
        let Some(root) = root_name(target) else {
            return h;
        };
        let rebind = matches!(target.kind, ast::ExprKind::Name(_));
        if let Some(id) = self.lookup(root) {
            let local = &self.locals[id.index()];
            if rebind && local.kind != LocalKind::Var {
                let what = match local.kind {
                    LocalKind::Param => "a parameter",
                    LocalKind::Const => "a `const`",
                    _ => "a loop variable",
                };
                let mut diag = Diagnostic::error(format!("can't assign to `{root}`"))
                    .with_label(Label::primary(target.span, format!("`{root}` is {what}")))
                    .with_label(Label::secondary(local.span, "declared here"));
                if local.kind == LocalKind::Const {
                    diag = diag.with_note(format!(
                        "help: declare it with `var {root}` to allow reassigning"
                    ));
                }
                self.error(diag);
            }
        } else if let Some(Decl::Const(_)) = self.decls.lookup(root, self.ns.as_deref()) {
            self.simple_error(
                target.span,
                format!("can't change constant `{root}`"),
                "constants can't be modified",
            );
        }
        h
    }

    /// Lists modified by `<<` must not be top-level constants.
    fn check_list_mutable(&mut self, list: &ast::Expr) {
        if let Some(root) = root_name(list) {
            if self.lookup(root).is_none()
                && matches!(
                    self.decls.lookup(root, self.ns.as_deref()),
                    Some(Decl::Const(_))
                )
            {
                self.simple_error(
                    list.span,
                    format!("can't change constant `{root}`"),
                    "constant lists and maps are frozen",
                );
            }
        }
    }

    fn assign(&mut self, target: &ast::Expr, op: ast::AssignOp, value: &ast::Expr) -> hir::Stmt {
        let target = self.place(target);
        let value = self.expr(value, Some(&target.ty));
        let value = match op {
            ast::AssignOp::Set => self.coerce(value, &target.ty),
            _ => {
                let ok = match op {
                    ast::AssignOp::Add => matches!(target.ty, Ty::Int | Ty::Float | Ty::Str),
                    ast::AssignOp::Rem => target.ty == Ty::Int,
                    _ => target.ty.is_numeric(),
                };
                if !ok && !target.ty.is_error() {
                    self.simple_error(
                        target.span,
                        format!(
                            "can't use `{}` on `{}`",
                            op.symbol(),
                            self.ty_name(&target.ty)
                        ),
                        "",
                    );
                    value
                } else {
                    self.coerce(value, &target.ty)
                }
            }
        };
        hir::Stmt::Assign { target, op, value }
    }

    fn transfer(&mut self, target: &ast::Expr, value: &ast::Expr) -> Option<hir::Stmt> {
        // The source: an indexed list element is removed from its list.
        let source = match &value.kind {
            ast::ExprKind::Index { base, index } => {
                self.check_list_mutable(base);
                let list = self.expr(base, None);
                let key_ty = match &list.ty {
                    Ty::Map(key, _) => (**key).clone(),
                    _ => Ty::Int,
                };
                let index = self.expr(index, Some(&key_ty));
                let index = self.coerce(index, &key_ty);
                if !matches!(list.ty, Ty::List(_) | Ty::Map(..) | Ty::Error) {
                    self.simple_error(
                        list.span,
                        "`<<` can only remove from a list or a map",
                        format!("this is `{}`", self.ty_name(&list.ty)),
                    );
                    return None;
                }
                hir::Source::Remove { list, index }
            }
            _ => hir::Source::Value(self.expr(value, None)),
        };
        let source_ty = match &source {
            hir::Source::Value(v) => v.ty.clone(),
            hir::Source::Remove { list, .. } => match &list.ty {
                Ty::List(elem) | Ty::Map(_, elem) => (**elem).clone(),
                _ => Ty::Error,
            },
        };
        let source_span = value.span;

        // `xs[i] << v`: insert before i.
        if let ast::ExprKind::Index { base, index } = &target.kind {
            self.check_list_mutable(base);
            let list = self.expr(base, None);
            if let Ty::Map(..) = list.ty {
                self.error(
                    Diagnostic::error("`<<` can't insert into a map")
                        .with_label(Label::primary(target.span, ""))
                        .with_note("help: set the key instead: `m[k] = v`"),
                );
                return None;
            }
            let index = self.expr(index, Some(&Ty::Int));
            let index = self.coerce(index, &Ty::Int);
            match list.ty.elem().cloned() {
                Some(elem) if elem.elem() == Some(&source_ty) => {
                    let name = match &base.kind {
                        ast::ExprKind::Name(n) => n.clone(),
                        _ => "list".to_string(),
                    };
                    self.error(
                        Diagnostic::error("mismatched types")
                            .with_label(Label::primary(
                                source_span,
                                format!("expected `{}`, found `{}`", self.ty_name(&elem), self.ty_name(&source_ty)),
                            ))
                            .with_note(format!(
                                "`{name}[i] << v` inserts `v` into `{name}` before index `i`; it doesn't push into `{name}[i]`"
                            ))
                            .with_note(format!(
                                "help: to push into the inner list, name it first: `const row = {name}[i]` then `row << v`"
                            )),
                    );
                }
                Some(elem) if self.widens(&source_ty, &elem) => {}
                Some(elem) => self.require(&source_ty, &elem, source_span),
                None if list.ty.is_error() => {}
                None => {
                    self.simple_error(
                        list.span,
                        "`<<` can only insert into a list",
                        format!("this is `{}`", self.ty_name(&list.ty)),
                    );
                    return None;
                }
            }
            return Some(hir::Stmt::Transfer(hir::Transfer::Insert {
                list,
                index,
                value: source,
            }));
        }

        let target_h = self.expr(target, None);
        match target_h.ty.clone() {
            Ty::List(elem) => {
                self.check_list_mutable(target);
                if source_ty == *elem || source_ty.is_error() || self.widens(&source_ty, &elem) {
                    return Some(hir::Stmt::Transfer(hir::Transfer::Push {
                        list: target_h,
                        value: source,
                    }));
                }
                if source_ty == target_h.ty {
                    if let hir::Source::Value(from) = source {
                        return Some(hir::Stmt::Transfer(hir::Transfer::Append {
                            list: target_h,
                            from,
                        }));
                    }
                }
                let elem_name = self.ty_name(&elem);
                let list_name = self.ty_name(&target_h.ty);
                self.error(
                    Diagnostic::error("mismatched types")
                        .with_label(Label::primary(source_span, format!("found `{}`", self.ty_name(&source_ty))))
                        .with_label(Label::secondary(target.span, format!("this is `{list_name}`")))
                        .with_note(format!(
                            "`<<` into `{list_name}` takes an element (`{elem_name}`) or another `{list_name}` to append"
                        )),
                );
                None
            }
            Ty::Error => None,
            target_ty => match source {
                hir::Source::Remove { list, index } => {
                    let target_h = self.place(target);
                    if !self.widens(&source_ty, &target_ty) {
                        self.require(&source_ty, &target_ty, source_span);
                    }
                    Some(hir::Stmt::Transfer(hir::Transfer::Into {
                        target: target_h,
                        list,
                        index,
                    }))
                }
                hir::Source::Value(_) => {
                    self.error(
                        Diagnostic::error("`<<` needs a list on one side")
                            .with_label(Label::primary(target.span, format!("this is `{}`", self.ty_name(&target_ty))))
                            .with_note("`xs << v` pushes onto a list; `v << xs[i]` removes an element into `v`"),
                    );
                    None
                }
            },
        }
    }

    /// Report a mismatch between two types without an expression to attach.
    fn require(&mut self, found: &Ty, expected: &Ty, span: Span) {
        if found != expected && !found.is_error() && !expected.is_error() {
            self.simple_error(
                span,
                "mismatched types",
                format!(
                    "expected `{}`, found `{}`",
                    self.ty_name(expected),
                    self.ty_name(found)
                ),
            );
        }
    }

    fn condition(&mut self, cond: &ast::Expr) -> hir::Expr {
        let h = self.expr(cond, Some(&Ty::Bool));
        if h.ty != Ty::Bool && !h.ty.is_error() {
            let mut diag = Diagnostic::error("condition must be a `bool`").with_label(
                Label::primary(h.span, format!("this is `{}`", self.ty_name(&h.ty))),
            );
            if h.ty.is_numeric() {
                diag = diag.with_note("help: compare explicitly, e.g. `x != 0`");
            }
            self.error(diag);
        }
        h
    }

    fn for_stmt(&mut self, head: &ast::ForHead, body: &ast::Block) -> hir::Stmt {
        self.scopes.push(Vec::new());
        let lp = match head {
            ast::ForHead::Forever => hir::Loop::Forever,
            ast::ForHead::While(cond) => hir::Loop::While(self.condition(cond)),
            ast::ForHead::Each { index, item, list } => {
                let list = self.expr(list, None);
                let (key, elem) = match &list.ty {
                    Ty::List(elem) => (Ty::Int, (**elem).clone()),
                    Ty::Map(key, value) => {
                        if index.is_none() {
                            self.error(
                                Diagnostic::error("a loop over a map names the key and the value")
                                    .with_label(Label::primary(item.span, ""))
                                    .with_note(format!("help: `for key, {} in ...`", item.name)),
                            );
                        }
                        ((**key).clone(), (**value).clone())
                    }
                    Ty::Error => (Ty::Error, Ty::Error),
                    other => {
                        let mut diag = Diagnostic::error("`for ... in` needs a list or a map")
                            .with_label(Label::primary(
                                list.span,
                                format!("this is `{}`", self.ty_name(other)),
                            ));
                        if *other == Ty::Int {
                            diag = diag.with_note("help: to count, use a range: `for i in 0..n`");
                        }
                        self.error(diag);
                        (Ty::Error, Ty::Error)
                    }
                };
                let index = index
                    .as_ref()
                    .and_then(|i| self.declare(&i.name, i.span, key, LocalKind::LoopVar));
                let item = self.declare(&item.name, item.span, elem, LocalKind::LoopVar);
                hir::Loop::Each { index, item, list }
            }
            ast::ForHead::Range { var, start, end } => {
                let start = self.expr(start, Some(&Ty::Int));
                let start = self.coerce(start, &Ty::Int);
                let end = self.expr(end, Some(&Ty::Int));
                let end = self.coerce(end, &Ty::Int);
                let var = self.declare(&var.name, var.span, Ty::Int, LocalKind::LoopVar);
                hir::Loop::Range { var, start, end }
            }
        };
        self.loops += 1;
        let body = self.block(body);
        self.loops -= 1;
        self.scopes.pop();
        hir::Stmt::Loop(lp, body)
    }

    fn match_stmt(&mut self, value: &ast::Expr, arms: &[ast::MatchArm]) -> hir::Stmt {
        let value = self.expr(value, None);
        if let Ty::Union(union) = value.ty {
            return self.union_match(value, union, arms);
        }
        let enum_id = match &value.ty {
            Ty::Enum(id) => Some(*id),
            Ty::Int | Ty::Str | Ty::Error => None,
            other => {
                let name = self.ty_name(other);
                self.simple_error(
                    value.span,
                    format!("can't match on `{name}`"),
                    "only enums, `int` and `str` can be matched",
                );
                None
            }
        };

        let mut seen: Vec<(hir::Pattern, Span)> = Vec::new();
        let mut out_arms = Vec::new();
        let mut default = None;
        let mut wildcard: Option<Span> = None;
        for arm in arms {
            if let Some(w) = wildcard {
                self.error(
                    Diagnostic::error("unreachable match arm")
                        .with_label(Label::primary(arm.span, ""))
                        .with_label(Label::secondary(w, "`_` above already matches everything")),
                );
            }
            match &arm.pattern {
                ast::Pattern::Wildcard(span) => {
                    let block = self.block(&arm.body);
                    if wildcard.is_none() {
                        wildcard = Some(*span);
                        default = Some(block);
                    }
                }
                ast::Pattern::Bind { member, .. } => {
                    if !value.ty.is_error() {
                        let name = self.ty_name(&value.ty);
                        self.simple_error(
                            member.span,
                            "only a union's arms name its value",
                            format!("the value is `{name}`, not a union"),
                        );
                    }
                    self.block(&arm.body);
                }
                ast::Pattern::Values(values) => {
                    let mut patterns = Vec::new();
                    for v in values {
                        let Some(p) = self.pattern(v, &value.ty, enum_id) else {
                            continue;
                        };
                        if let Some((_, first)) = seen.iter().find(|(q, _)| *q == p) {
                            let first = *first;
                            self.error(
                                Diagnostic::error("this value is already matched")
                                    .with_label(Label::primary(v.span, ""))
                                    .with_label(Label::secondary(first, "matched here first")),
                            );
                            continue;
                        }
                        seen.push((p.clone(), v.span));
                        patterns.push(p);
                    }
                    let block = self.block(&arm.body);
                    out_arms.push((patterns, block));
                }
            }
        }

        let mut exhaustive = false;
        if wildcard.is_none() {
            match (enum_id, &value.ty) {
                (Some(id), _) => {
                    let variants = &self.decls.enums[id.index()].variants;
                    let missing: Vec<String> = variants
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| {
                            !seen
                                .iter()
                                .any(|(p, _)| *p == hir::Pattern::Variant(*i as u32))
                        })
                        .map(|(_, v)| format!("`{}.{v}`", self.decls.enums[id.index()].name))
                        .collect();
                    if missing.is_empty() {
                        exhaustive = true;
                    } else {
                        self.error(
                            Diagnostic::error(format!(
                                "match doesn't handle {}",
                                missing.join(", ")
                            ))
                            .with_label(Label::primary(value.span, ""))
                            .with_note("help: add the missing arms, or a `_` arm"),
                        );
                    }
                }
                (None, Ty::Int | Ty::Str) => {
                    let name = self.ty_name(&value.ty);
                    self.error(
                        Diagnostic::error(format!("matching on `{name}` needs a `_` arm"))
                            .with_label(Label::primary(value.span, ""))
                            .with_note("only enums can be matched exhaustively"),
                    );
                }
                _ => {}
            }
        }
        hir::Stmt::Match {
            value,
            arms: out_arms,
            default,
            exhaustive,
        }
    }

    // ---- Unions ----

    /// Whether a value of `from` is a `to` as it is: a member sig into its
    /// union.
    fn widens(&self, from: &Ty, to: &Ty) -> bool {
        match (from, to) {
            (Ty::Sig(sig), Ty::Union(union)) => {
                self.decls.unions[union.index()].index_of(*sig).is_some()
            }
            _ => false,
        }
    }

    /// "help: construct a member", for a union used as a value.
    fn construct_member_help(&self, union: UnionId) -> String {
        let def = &self.decls.unions[union.index()];
        let first = def.members.first().map_or("", |m| &self.decls.sig(*m).name);
        format!(
            "help: construct one of its members, such as `{first}(...)`: it's a `{}` wherever one is expected",
            def.name
        )
    }

    /// "its members are ...", for a sig that isn't one.
    fn members_note(&self, union: UnionId) -> String {
        let def = &self.decls.unions[union.index()];
        let names: Vec<String> = def
            .members
            .iter()
            .map(|m| format!("`{}`", self.decls.sig(*m).name))
            .collect();
        format!("`{}`'s members are {}", def.name, names.join(", "))
    }

    /// The member of `union` that `name` names, or an error.
    fn member(&mut self, union: UnionId, name: &str, span: Span) -> Option<SigId> {
        match self.decls.lookup(name, self.ns.as_deref()) {
            Some(Decl::Sig(sig)) => {
                let sig = *sig;
                if self.decls.unions[union.index()].index_of(sig).is_some() {
                    return Some(sig);
                }
                let diag = Diagnostic::error(format!(
                    "`{name}` isn't a member of `{}`",
                    self.decls.unions[union.index()].name
                ))
                .with_label(Label::primary(span, ""))
                .with_note(self.members_note(union));
                self.error(diag);
            }
            _ => {
                let def = &self.decls.unions[union.index()];
                let members = def.members.iter().map(|m| self.decls.sig(*m).name.as_str());
                let diag = self.decls.unknown("member", name, span, members);
                self.error(diag.with_note(self.members_note(union)));
            }
        }
        None
    }

    /// A local the checker makes: no name in scope.
    fn hidden_local(&mut self, ty: Ty, span: Span) -> LocalId {
        let id = LocalId(self.locals.len() as u32);
        self.locals.push(hir::Local {
            name: String::new(),
            ty,
            kind: LocalKind::Const,
            span,
        });
        id
    }

    /// An arm's block, with `name` bound to the matched value as `member`
    /// first: `value` is the hidden local holding it.
    fn member_arm(
        &mut self,
        value: LocalId,
        member: SigId,
        name: Option<&ast::Ident>,
        body: &ast::Block,
    ) -> hir::Block {
        self.scopes.push(Vec::new());
        let mut stmts = Vec::new();
        if let Some(name) = name {
            let ty = Ty::Sig(member);
            if let Some(local) = self.declare(&name.name, name.span, ty.clone(), LocalKind::Const) {
                let span = name.span;
                stmts.push(hir::Stmt::Let(
                    local,
                    hir::Expr {
                        kind: hir::ExprKind::Local(value),
                        ty,
                        span,
                    },
                ));
            }
        }
        stmts.push(hir::Stmt::Block(self.block(body)));
        self.scopes.pop();
        hir::Block { stmts }
    }

    /// `match` on a union: arms by member, each naming the value as that
    /// member if it likes. Every member needs an arm, or a `_` arm last.
    fn union_match(
        &mut self,
        value: hir::Expr,
        union: UnionId,
        arms: &[ast::MatchArm],
    ) -> hir::Stmt {
        let span = value.span;
        let held = self.hidden_local(value.ty.clone(), span);
        let mut seen: Vec<(SigId, Span)> = Vec::new();
        let mut out_arms = Vec::new();
        let mut default = None;
        let mut wildcard: Option<Span> = None;
        for arm in arms {
            if let Some(w) = wildcard {
                self.error(
                    Diagnostic::error("unreachable match arm")
                        .with_label(Label::primary(arm.span, ""))
                        .with_label(Label::secondary(w, "`_` above already matches everything")),
                );
            }
            // The members this arm takes, and the name it gives.
            let (members, name): (Vec<(&str, Span)>, Option<&ast::Ident>) = match &arm.pattern {
                ast::Pattern::Wildcard(span) => {
                    let block = self.block(&arm.body);
                    if wildcard.is_none() {
                        wildcard = Some(*span);
                        default = Some(block);
                    }
                    continue;
                }
                ast::Pattern::Bind { member, name } => {
                    (vec![(member.name.as_str(), member.span)], Some(name))
                }
                ast::Pattern::Values(values) => {
                    let mut members = Vec::new();
                    for v in values {
                        match &v.kind {
                            ast::ExprKind::Name(n) => members.push((n.as_str(), v.span)),
                            _ => self.simple_error(
                                v.span,
                                "invalid match pattern",
                                "a union's arms are its members, by name",
                            ),
                        }
                    }
                    (members, None)
                }
            };
            let mut ids = Vec::new();
            for (member, at) in members {
                let Some(sig) = self.member(union, member, at) else {
                    continue;
                };
                if let Some((_, first)) = seen.iter().find(|(s, _)| *s == sig) {
                    let first = *first;
                    self.error(
                        Diagnostic::error(format!("`{member}` is already matched"))
                            .with_label(Label::primary(at, ""))
                            .with_label(Label::secondary(first, "matched here first")),
                    );
                    continue;
                }
                seen.push((sig, at));
                ids.push(sig);
            }
            // A name needs one member to have its type.
            let block = match ids.as_slice() {
                [only] => self.member_arm(held, *only, name, &arm.body),
                _ => self.block(&arm.body),
            };
            out_arms.push((ids.into_iter().map(hir::Pattern::Sig).collect(), block));
        }
        let mut exhaustive = false;
        if wildcard.is_none() {
            let def = &self.decls.unions[union.index()];
            let missing: Vec<String> = def
                .members
                .iter()
                .filter(|m| !seen.iter().any(|(s, _)| s == *m))
                .map(|m| format!("`{}`", self.decls.sig(*m).name))
                .collect();
            if missing.is_empty() {
                exhaustive = true;
            } else {
                self.error(
                    Diagnostic::error(format!("match doesn't handle {}", missing.join(", ")))
                        .with_label(Label::primary(span, ""))
                        .with_note("help: add the missing arms, or a `_` arm"),
                );
            }
        }
        hir::Stmt::Block(hir::Block {
            stmts: vec![
                hir::Stmt::Let(held, value),
                hir::Stmt::Match {
                    value: hir::Expr {
                        kind: hir::ExprKind::Local(held),
                        ty: Ty::Union(union),
                        span,
                    },
                    arms: out_arms,
                    default,
                    exhaustive,
                },
            ],
        })
    }

    /// `v is m`: the value, checked to be a union's, and the member.
    fn is_test(&mut self, value: &ast::Expr, member: &ast::Ident) -> Option<(hir::Expr, SigId)> {
        let value = self.expr(value, None);
        match value.ty {
            Ty::Union(union) => {
                let sig = self.member(union, &member.name, member.span)?;
                Some((value, sig))
            }
            Ty::Error => None,
            _ => {
                let name = self.ty_name(&value.ty);
                self.simple_error(
                    value.span,
                    "`is` tests a union's member",
                    format!("this is `{name}`, not a union"),
                );
                None
            }
        }
    }

    /// `if` and `else if`s. A branch whose condition is `v is m n` becomes
    /// a `match` on `v` in the `else` of the branches before it, with the
    /// rest of the chain as its `_` arm, so `n` is bound only in its block.
    fn if_stmt(
        &mut self,
        branches: &[(ast::Expr, ast::Block)],
        else_block: Option<&ast::Block>,
    ) -> hir::Stmt {
        let mut done = Vec::new();
        for (i, (cond, block)) in branches.iter().enumerate() {
            if let ast::ExprKind::Is {
                value,
                member,
                name: Some(name),
            } = &cond.kind
            {
                let tested = self.is_test(value, member);
                let rest = if i + 1 < branches.len() {
                    Some(hir::Block {
                        stmts: vec![self.if_stmt(&branches[i + 1..], else_block)],
                    })
                } else {
                    else_block.map(|b| self.block(b))
                };
                let lowered = match tested {
                    Some((value, sig)) => {
                        let span = value.span;
                        let ty = value.ty.clone();
                        let held = self.hidden_local(ty.clone(), span);
                        let arm = self.member_arm(held, sig, Some(name), block);
                        hir::Stmt::Block(hir::Block {
                            stmts: vec![
                                hir::Stmt::Let(held, value),
                                hir::Stmt::Match {
                                    value: hir::Expr {
                                        kind: hir::ExprKind::Local(held),
                                        ty,
                                        span,
                                    },
                                    arms: vec![(vec![hir::Pattern::Sig(sig)], arm)],
                                    default: Some(rest.unwrap_or_default()),
                                    exhaustive: false,
                                },
                            ],
                        })
                    }
                    None => {
                        self.block(block);
                        hir::Stmt::Block(rest.unwrap_or_default())
                    }
                };
                if done.is_empty() {
                    return lowered;
                }
                return hir::Stmt::If {
                    branches: done,
                    else_block: Some(hir::Block {
                        stmts: vec![lowered],
                    }),
                };
            }
            done.push((self.condition(cond), self.block(block)));
        }
        hir::Stmt::If {
            branches: done,
            else_block: else_block.map(|b| self.block(b)),
        }
    }

    fn pattern(&mut self, v: &ast::Expr, ty: &Ty, enum_id: Option<EnumId>) -> Option<hir::Pattern> {
        let h = self.expr(v, Some(ty));
        let pattern = match &h.kind {
            hir::ExprKind::Variant(id, index) if Some(*id) == enum_id => {
                Some(hir::Pattern::Variant(*index))
            }
            hir::ExprKind::Int(i) if *ty == Ty::Int => Some(hir::Pattern::Int(*i)),
            hir::ExprKind::Unary(ast::UnaryOp::Neg, inner) if *ty == Ty::Int => match inner.kind {
                hir::ExprKind::Int(i) => Some(hir::Pattern::Int(-i)),
                _ => None,
            },
            hir::ExprKind::Str(s) if *ty == Ty::Str => Some(hir::Pattern::Str(s.clone())),
            _ => None,
        };
        if pattern.is_none() && !h.ty.is_error() && !ty.is_error() {
            let expected = match ty {
                Ty::Enum(id) => format!("a `{}` variant", self.decls.enums[id.index()].name),
                other => format!("a `{}` literal", self.ty_name(other)),
            };
            self.simple_error(
                v.span,
                "invalid match pattern",
                format!("expected {expected}"),
            );
        }
        pattern
    }

    fn return_stmt(&mut self, value: Option<&ast::Expr>, span: Span) -> hir::Stmt {
        if let Some(defer) = self.deferring {
            self.jump_from_defer(span, "return", defer);
        }
        let ret = self.ret.clone();
        let value = match (value, &ret) {
            (None, Ty::Unit) => None,
            (None, ret) => {
                if !ret.is_error() {
                    let name = self.ty_name(ret);
                    self.simple_error(
                        span,
                        format!("`{}` must return `{name}`", self.fn_name),
                        "missing value",
                    );
                }
                None
            }
            (Some(v), Ty::Unit) => {
                let h = self.expr(v, None);
                self.error(
                    Diagnostic::error(format!("`{}` has no return type", self.fn_name))
                        .with_label(Label::primary(v.span, "can't return a value"))
                        .with_note(format!(
                            "help: declare the type after the parameters: `func {}(...) {}`",
                            self.fn_name,
                            self.ty_name(&h.ty)
                        )),
                );
                Some(h)
            }
            (Some(v), ret) => {
                let h = self.expr(v, Some(ret));
                Some(self.coerce(h, ret))
            }
        };
        hir::Stmt::Return(value)
    }

    // ---- Expressions ----

    fn expr(&mut self, e: &ast::Expr, expected: Option<&Ty>) -> hir::Expr {
        let (kind, ty) = match &e.kind {
            ast::ExprKind::Int(v) => (hir::ExprKind::Int(*v), Ty::Int),
            ast::ExprKind::Float(v) => {
                if v.is_infinite() {
                    self.simple_error(
                        e.span,
                        "float literal is too large",
                        format!("the largest float is about {:e}", f64::MAX),
                    );
                }
                (hir::ExprKind::Float(*v), Ty::Float)
            }
            ast::ExprKind::Str(s) => (hir::ExprKind::Str(s.clone()), Ty::Str),
            ast::ExprKind::Bool(b) => (hir::ExprKind::Bool(*b), Ty::Bool),
            ast::ExprKind::Name(name) => self.name(name, e.span, expected),
            ast::ExprKind::List(items) => self.list_literal(items, expected, e.span),
            ast::ExprKind::Map(entries) => self.map_literal(entries, expected, e.span),
            ast::ExprKind::Unary { op, operand } => self.unary(*op, operand, e.span),
            ast::ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, e.span),
            ast::ExprKind::Call { callee, args } => return self.call(callee, args, e.span),
            ast::ExprKind::CallValue { callee, args } => {
                let callee = self.expr(callee, None);
                return self.call_value(callee, args, e.span);
            }
            ast::ExprKind::Field { base, name } => self.field(base, name),
            ast::ExprKind::Index { base, index } => {
                let base = self.expr(base, None);
                if let Ty::Map(key, value) = base.ty.clone() {
                    let index = self.expr(index, Some(&key));
                    let index = self.coerce(index, &key);
                    (
                        hir::ExprKind::Index(Box::new(base), Box::new(index)),
                        *value,
                    )
                } else {
                    let index = self.expr(index, Some(&Ty::Int));
                    let index = self.coerce(index, &Ty::Int);
                    let ty = self.elem_type(&base);
                    (hir::ExprKind::Index(Box::new(base), Box::new(index)), ty)
                }
            }
            ast::ExprKind::Slice { base, start, end } => {
                let base = self.expr(base, None);
                if let Ty::Map(..) = base.ty {
                    let name = self.ty_name(&base.ty);
                    self.simple_error(
                        base.span,
                        "maps can't be sliced",
                        format!("this is `{name}`"),
                    );
                    return hir::Expr::error(e.span);
                }
                let start = self.expr(start, Some(&Ty::Int));
                let start = self.coerce(start, &Ty::Int);
                let end = self.expr(end, Some(&Ty::Int));
                let end = self.coerce(end, &Ty::Int);
                let elem = self.elem_type(&base);
                let ty = if elem.is_error() {
                    Ty::Error
                } else {
                    base.ty.clone()
                };
                (
                    hir::ExprKind::Slice(Box::new(base), Box::new(start), Box::new(end)),
                    ty,
                )
            }
            ast::ExprKind::Is {
                value,
                member,
                name,
            } => {
                if let Some(name) = name {
                    self.simple_error(
                        name.span,
                        "`is` names the value only as an `if`'s whole condition",
                        "",
                    );
                }
                match self.is_test(value, member) {
                    Some((value, sig)) => (hir::ExprKind::IsSig(Box::new(value), sig), Ty::Bool),
                    None => (hir::ExprKind::Error, Ty::Bool),
                }
            }
        };
        hir::Expr {
            kind,
            ty,
            span: e.span,
        }
    }

    fn elem_type(&mut self, base: &hir::Expr) -> Ty {
        match &base.ty {
            Ty::List(elem) => (**elem).clone(),
            Ty::Error => Ty::Error,
            other => {
                let name = self.ty_name(other);
                self.simple_error(
                    base.span,
                    format!("can't index into `{name}`"),
                    "only lists and maps can be indexed",
                );
                Ty::Error
            }
        }
    }

    fn name(&mut self, name: &str, span: Span, expected: Option<&Ty>) -> (hir::ExprKind, Ty) {
        if let Some(id) = self.lookup(name) {
            return (hir::ExprKind::Local(id), self.locals[id.index()].ty.clone());
        }
        let diag = match self.decls.lookup(name, self.ns.as_deref()) {
            Some(Decl::Const(id)) => {
                return (
                    hir::ExprKind::Const(*id),
                    self.decls.consts[id.index()].ty.clone(),
                );
            }
            Some(Decl::Func(id)) => return self.func_value(*id, name, expected, span),
            Some(Decl::Extern(_)) => {
                Diagnostic::error(format!("`{name}` is a function, not a value"))
                    .with_label(Label::primary(span, ""))
                    .with_note(format!("help: call it: `{name}(...)`"))
            }
            Some(Decl::Enum(id)) => Diagnostic::error(format!("`{name}` is an enum, not a value"))
                .with_label(Label::primary(span, ""))
                .with_note(format!(
                    "help: use one of its variants, like `{name}.{}`",
                    self.decls.enums[id.index()]
                        .variants
                        .first()
                        .map_or("", |v| v)
                )),
            Some(Decl::Sig(_)) => Diagnostic::error(format!("`{name}` is a type, not a value"))
                .with_label(Label::primary(span, ""))
                .with_note(format!("help: construct one with `{name}(...)`")),
            Some(Decl::Builtin(_) | Decl::Opaque(_)) => {
                Diagnostic::error(format!("`{name}` is a type, not a value"))
                    .with_label(Label::primary(span, ""))
            }
            Some(Decl::Union(id)) => Diagnostic::error(format!("`{name}` is a union, not a value"))
                .with_label(Label::primary(span, ""))
                .with_note(self.construct_member_help(*id)),
            None => {
                let locals: Vec<&str> = self
                    .scopes
                    .iter()
                    .flatten()
                    .map(|(n, _)| n.as_str())
                    .collect();
                let consts = self.decls.consts.iter().map(|c| c.name.as_str());
                self.decls
                    .unknown("name", name, span, locals.into_iter().chain(consts))
            }
        };
        self.error(diag);
        (hir::ExprKind::Error, Ty::Error)
    }

    fn list_literal(
        &mut self,
        items: &[ast::Expr],
        expected: Option<&Ty>,
        span: Span,
    ) -> (hir::ExprKind, Ty) {
        let expected_elem = expected.and_then(Ty::elem).cloned();
        let Some(first) = items.first() else {
            return match expected_elem {
                Some(elem) => (hir::ExprKind::List(Vec::new()), Ty::list(elem)),
                None => {
                    self.error(
                        Diagnostic::error("can't tell the type of an empty list")
                            .with_label(Label::primary(span, ""))
                            .with_note("help: give the variable a type: `var xs [int] = []`"),
                    );
                    (hir::ExprKind::Error, Ty::Error)
                }
            };
        };
        let first = self.expr(first, expected_elem.as_ref());
        let elem = match expected_elem {
            Some(elem) => elem,
            None if first.ty == Ty::Unit => {
                self.simple_error(first.span, "this doesn't produce a value", "");
                Ty::Error
            }
            None => first.ty.clone(),
        };
        let mut out = vec![self.coerce(first, &elem)];
        for item in &items[1..] {
            let h = self.expr(item, Some(&elem));
            out.push(self.coerce(h, &elem));
        }
        (hir::ExprKind::List(out), Ty::list(elem))
    }

    fn map_literal(
        &mut self,
        entries: &[(ast::Expr, ast::Expr)],
        expected: Option<&Ty>,
        span: Span,
    ) -> (hir::ExprKind, Ty) {
        let expected = match expected {
            Some(Ty::Map(key, value)) => Some(((**key).clone(), (**value).clone())),
            _ => None,
        };
        let Some((first_key, first_value)) = entries.first() else {
            return match expected {
                Some((key, value)) => (hir::ExprKind::Map(Vec::new()), Ty::map(key, value)),
                None => {
                    self.error(
                        Diagnostic::error("can't tell the type of an empty map")
                            .with_label(Label::primary(span, ""))
                            .with_note("help: give the variable a type: `var m [str: int] = [:]`"),
                    );
                    (hir::ExprKind::Error, Ty::Error)
                }
            };
        };
        let k = self.expr(first_key, expected.as_ref().map(|(k, _)| k));
        let v = self.expr(first_value, expected.as_ref().map(|(_, v)| v));
        let (key, value) = match expected {
            Some(types) => types,
            None => {
                if !k.ty.is_map_key() {
                    let name = self.ty_name(&k.ty);
                    self.error(
                        Diagnostic::error(format!("`{name}` can't key a map"))
                            .with_label(Label::primary(k.span, ""))
                            .with_note("map keys are `int`, `str`, `bool` or an enum"),
                    );
                }
                for side in [&k, &v] {
                    if side.ty == Ty::Unit {
                        self.simple_error(side.span, "this doesn't produce a value", "");
                    }
                }
                (k.ty.clone(), v.ty.clone())
            }
        };
        let mut out = vec![(self.coerce(k, &key), self.coerce(v, &value))];
        for (ek, ev) in &entries[1..] {
            let hk = self.expr(ek, Some(&key));
            let hv = self.expr(ev, Some(&value));
            out.push((self.coerce(hk, &key), self.coerce(hv, &value)));
        }
        (hir::ExprKind::Map(out), Ty::map(key, value))
    }

    /// `k in m` (a key of a map) and `x in xs` (an element of a list).
    fn membership(&mut self, lhs: &ast::Expr, rhs: &ast::Expr) -> (hir::ExprKind, Ty) {
        let r = self.expr(rhs, None);
        let wanted = match &r.ty {
            Ty::Map(key, _) => Some((**key).clone()),
            Ty::List(elem) => Some((**elem).clone()),
            Ty::Error => None,
            other => {
                let name = self.ty_name(other);
                self.simple_error(
                    r.span,
                    "`in` needs a list or a map on the right",
                    format!("this is `{name}`"),
                );
                None
            }
        };
        let l = self.expr(lhs, wanted.as_ref());
        let l = match &wanted {
            Some(ty) => self.coerce(l, ty),
            None => l,
        };
        (
            hir::ExprKind::Binary(ast::BinaryOp::In, Box::new(l), Box::new(r)),
            Ty::Bool,
        )
    }

    fn unary(&mut self, op: ast::UnaryOp, operand: &ast::Expr, span: Span) -> (hir::ExprKind, Ty) {
        let h = self.expr(operand, None);
        let ty = match (op, &h.ty) {
            (_, Ty::Error) => Ty::Error,
            (ast::UnaryOp::Neg, Ty::Int | Ty::Float) => h.ty.clone(),
            (ast::UnaryOp::Not, Ty::Bool) => Ty::Bool,
            (ast::UnaryOp::Len, Ty::List(_) | Ty::Map(..) | Ty::Str) => Ty::Int,
            (ast::UnaryOp::Ready, Ty::Task(_)) => Ty::Bool,
            (ast::UnaryOp::Get, Ty::Task(value)) => (**value).clone(),
            (op, ty) => {
                let wants = match op {
                    ast::UnaryOp::Neg => "a number",
                    ast::UnaryOp::Not => "a `bool`",
                    ast::UnaryOp::Len => "a list, a map or `str`",
                    ast::UnaryOp::Ready | ast::UnaryOp::Get => "a task",
                };
                let name = self.ty_name(ty);
                self.simple_error(
                    span,
                    format!("`{}` needs {wants}", op.symbol()),
                    format!("this is `{name}`"),
                );
                Ty::Error
            }
        };
        (hir::ExprKind::Unary(op, Box::new(h)), ty)
    }

    fn binary(
        &mut self,
        op: ast::BinaryOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        span: Span,
    ) -> (hir::ExprKind, Ty) {
        use ast::BinaryOp::*;
        if op == In {
            return self.membership(lhs, rhs);
        }
        let l = self.expr(lhs, None);
        let r = self.expr(rhs, Some(&l.ty));
        let result = match op {
            Eq | Ne | Lt | Le | Gt | Ge | And | Or | In => Ty::Bool,
            _ => l.ty.clone(),
        };
        for side in [&l, &r] {
            if side.ty == Ty::Unit {
                self.no_value(side);
            }
        }
        if l.ty.is_error() || r.ty.is_error() || l.ty == Ty::Unit || r.ty == Ty::Unit {
            let ty = if result == Ty::Bool {
                Ty::Bool
            } else {
                Ty::Error
            };
            return (hir::ExprKind::Binary(op, Box::new(l), Box::new(r)), ty);
        }
        let same = l.ty == r.ty;
        let ok = same
            && match op {
                Add => matches!(l.ty, Ty::Int | Ty::Float | Ty::Str),
                Sub | Mul | Div => l.ty.is_numeric(),
                Rem => l.ty == Ty::Int,
                Eq | Ne => l.ty != Ty::Unit,
                Lt | Le | Gt | Ge => matches!(l.ty, Ty::Int | Ty::Float | Ty::Str),
                And | Or => l.ty == Ty::Bool,
                In => unreachable!("checked by membership"),
            };
        if !ok {
            let (ln, rn) = (self.ty_name(&l.ty), self.ty_name(&r.ty));
            let label = if same {
                format!("`{ln}`")
            } else {
                format!("`{ln}` and `{rn}`")
            };
            let mut diag = Diagnostic::error(format!("can't use `{}` on {label}", op.symbol()))
                .with_label(Label::primary(span, ""));
            if l.ty.is_numeric() && r.ty.is_numeric() {
                diag = diag.with_note("help: convert one side with `float(...)` or `int(...)`");
            } else if op == Add && (l.ty == Ty::Str || r.ty == Ty::Str) {
                diag = diag.with_note("help: convert the other side with `str(...)`");
            }
            self.error(diag);
            let ty = if result == Ty::Bool {
                Ty::Bool
            } else {
                Ty::Error
            };
            return (hir::ExprKind::Binary(op, Box::new(l), Box::new(r)), ty);
        }
        (hir::ExprKind::Binary(op, Box::new(l), Box::new(r)), result)
    }

    fn field(&mut self, base: &ast::Expr, name: &ast::Ident) -> (hir::ExprKind, Ty) {
        // `dir.left`: an enum variant, unless a local shadows the enum name.
        if let ast::ExprKind::Name(enum_name) = &base.kind {
            if self.lookup(enum_name).is_none() {
                if let Some(Decl::Enum(id)) = self.decls.lookup(enum_name, self.ns.as_deref()) {
                    let def = &self.decls.enums[id.index()];
                    if let Some(index) = def.variants.iter().position(|v| *v == name.name) {
                        return (hir::ExprKind::Variant(*id, index as u32), Ty::Enum(*id));
                    }
                    let diag = with_suggestion(
                        Diagnostic::error(format!("`{enum_name}` has no variant `{}`", name.name))
                            .with_label(Label::primary(name.span, "")),
                        &name.name,
                        def.variants.iter().map(String::as_str),
                    );
                    self.error(diag);
                    return (hir::ExprKind::Error, Ty::Error);
                }
            }
        }
        let b = self.expr(base, None);
        match &b.ty {
            Ty::Sig(id) => {
                let sig = self.decls.sig(*id);
                if let Some((index, field)) = sig.field(&name.name) {
                    let ty = field.ty.clone();
                    return (hir::ExprKind::Field(Box::new(b), index), ty);
                }
                let missing =
                    Diagnostic::error(format!("`{}` has no field `{}`", sig.name, name.name))
                        .with_label(Label::primary(name.span, ""));
                let diag = if let Some(Decl::Func(_)) =
                    self.decls.lookup(&name.name, self.ns.as_deref())
                {
                    missing.with_note(format!(
                        "help: tl has no methods; to call the function, pass the value as the first argument: `{}(value, ...)`",
                        name.name
                    ))
                } else {
                    with_suggestion(
                        missing,
                        &name.name,
                        sig.fields.iter().map(|f| f.name.as_str()),
                    )
                };
                self.error(diag);
            }
            Ty::Error => {}
            Ty::Union(id) => {
                let def = &self.decls.unions[id.index()];
                let first = def.members.first().map_or("", |m| &self.decls.sig(*m).name);
                let union = def.name.clone();
                let base_text = match &base.kind {
                    ast::ExprKind::Name(n) => n.clone(),
                    _ => "value".to_string(),
                };
                let help = format!(
                    "help: match it first: `if {base_text} is {first} m {{ m.{} }}`, or a `match` with an arm per member",
                    name.name
                );
                self.error(
                    Diagnostic::error(format!("a `{union}`'s fields are read through its member"))
                        .with_label(Label::primary(name.span, ""))
                        .with_note(help),
                );
            }
            other => {
                let mut diag =
                    Diagnostic::error(format!("`{}` has no fields", self.ty_name(other)))
                        .with_label(Label::primary(name.span, ""));
                if matches!(other, Ty::List(_) | Ty::Str)
                    && ["len", "length", "count", "size"].contains(&name.name.as_str())
                {
                    diag = diag.with_note("help: use the `#` operator for length: `#xs`");
                }
                self.error(diag);
            }
        }
        (hir::ExprKind::Error, Ty::Error)
    }

    // ---- Calls ----

    fn call(&mut self, callee: &ast::Ident, args: &[ast::Arg], span: Span) -> hir::Expr {
        // A local holding a function value.
        if let Some(id) = self.lookup(&callee.name) {
            let local = &self.locals[id.index()];
            if let Ty::Func(..) | Ty::Error = local.ty {
                let value = hir::Expr {
                    kind: hir::ExprKind::Local(id),
                    ty: local.ty.clone(),
                    span: callee.span,
                };
                return self.call_value(value, args, span);
            }
        }
        let decl = self.decls.lookup(&callee.name, self.ns.as_deref()).cloned();
        let failed = match decl {
            Some(Decl::Builtin(ty)) => return self.convert(ty, callee, args, span),
            Some(Decl::Sig(id)) => return self.construct(id, args, span),
            Some(Decl::Func(id)) => return self.call_func(id, callee, args, span),
            Some(Decl::Extern(id)) => return self.call_extern(id, callee, args, span),
            Some(Decl::Enum(id)) => {
                Diagnostic::error(format!("enum `{}` can't be called", callee.name))
                    .with_label(Label::primary(callee.span, ""))
                    .with_note(format!(
                        "help: use a variant: `{}.{}`",
                        callee.name,
                        self.decls.enums[id.index()]
                            .variants
                            .first()
                            .map_or("", |v| v)
                    ))
            }
            Some(Decl::Union(id)) => {
                Diagnostic::error(format!("union `{}` can't be constructed", callee.name))
                    .with_label(Label::primary(callee.span, ""))
                    .with_note(self.construct_member_help(id))
            }
            Some(Decl::Opaque(_)) => Diagnostic::error(format!(
                "`{}` values can't be created by scripts",
                callee.name
            ))
            .with_label(Label::primary(callee.span, ""))
            .with_note("opaque values come from the host, through `extern` functions"),
            Some(Decl::Const(_)) => {
                Diagnostic::error(format!("`{}` is a constant, not a function", callee.name))
                    .with_label(Label::primary(callee.span, ""))
            }
            None if self.lookup(&callee.name).is_some() => {
                Diagnostic::error(format!("`{}` is a variable, not a function", callee.name))
                    .with_label(Label::primary(callee.span, ""))
            }
            None => {
                let callables = self.decls.names.iter().filter_map(|(n, d)| match d {
                    Decl::Func(_) | Decl::Extern(_) | Decl::Sig(_) => Some(n.as_str()),
                    _ => None,
                });
                self.decls
                    .unknown("function", &callee.name, callee.span, callables)
            }
        };
        self.error(failed);
        for arg in args {
            self.expr(&arg.value, None);
        }
        hir::Expr::error(span)
    }

    /// Function arguments are positional; check that and the count.
    fn positional_args(
        &mut self,
        callee: &ast::Ident,
        args: &[ast::Arg],
        params: usize,
        def_span: Span,
    ) -> bool {
        let mut ok = true;
        for arg in args {
            if let Some(name) = &arg.name {
                self.simple_error(
                    name.span,
                    "function arguments can't be named",
                    "only sig construction uses names",
                );
                ok = false;
            }
        }
        if args.len() != params {
            let s = |n: usize| if n == 1 { "" } else { "s" };
            self.error(
                Diagnostic::error(format!(
                    "`{}` takes {params} argument{} but {} {} given",
                    callee.name,
                    s(params),
                    args.len(),
                    if args.len() == 1 { "was" } else { "were" }
                ))
                .with_label(Label::primary(callee.span, ""))
                .with_label(Label::secondary(def_span, "defined here")),
            );
            ok = false;
        }
        if !ok {
            for arg in args {
                self.expr(&arg.value, None);
            }
        }
        ok
    }

    fn no_calls_in_const(&mut self, span: Span) -> bool {
        if self.const_context() {
            self.simple_error(
                span,
                "constants and default values can't call functions",
                "",
            );
            return true;
        }
        false
    }

    fn call_func(
        &mut self,
        id: FuncId,
        callee: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> hir::Expr {
        let decls = self.decls;
        let def = &decls.funcs[id.index()];
        if self.no_calls_in_const(span)
            || !self.positional_args(callee, args, def.params.len(), def.span)
        {
            return hir::Expr {
                ty: def.ret.clone(),
                ..hir::Expr::error(span)
            };
        }
        let mut values = Vec::new();
        let mut concrete = Vec::new();
        let mut creator_args = Vec::new();
        for (arg, param) in args.iter().zip(&def.params) {
            // A structurally matched argument keeps its own type: only use
            // the parameter type to infer an empty `[]`.
            let empty_list =
                matches!(&arg.value.kind, ast::ExprKind::List(items) if items.is_empty());
            let hint = (!param.ty.contains_sig() || empty_list).then_some(&param.ty);
            let h = self.expr(&arg.value, hint);
            if !param.ty.contains_sig() {
                values.push(self.coerce(h, &param.ty));
                concrete.push(param.ty.clone());
                continue;
            }
            match decls.satisfies(&h.ty, &param.ty, Depth::Structural) {
                Err(reason) if h.ty != Ty::Unit => {
                    self.error(
                        Diagnostic::error(format!(
                            "`{}` does not satisfy `{}`",
                            self.ty_name(&h.ty),
                            self.ty_name(&param.ty)
                        ))
                        .with_label(Label::primary(arg.value.span, reason))
                        .with_label(Label::secondary(
                            param.ty_span,
                            format!(
                                "`{}` expects `{} {}`",
                                def.name,
                                param.name,
                                self.ty_name(&param.ty)
                            ),
                        )),
                    );
                    concrete.push(param.ty.clone());
                }
                Err(_) => {
                    // A call with no result; `coerce` explains that.
                    let h = self.coerce(h, &param.ty);
                    values.push(h);
                    concrete.push(param.ty.clone());
                    continue;
                }
                Ok(()) => {
                    let ty = if h.ty.is_error() {
                        param.ty.clone()
                    } else {
                        h.ty.clone()
                    };
                    if ty != param.ty {
                        creator_args.push(CreatorArg {
                            span: arg.value.span,
                            name: match &arg.value.kind {
                                ast::ExprKind::Name(n) => Some(n.clone()),
                                _ => None,
                            },
                            ty: ty.clone(),
                        });
                    }
                    concrete.push(ty);
                }
            }
            values.push(h);
        }
        let creator = (!creator_args.is_empty()).then(|| Creator {
            caller: self.this.expect("calls only happen in functions"),
            callee: callee.span,
            args: creator_args,
            via: None,
        });
        if let Some(Err(conflict)) = def.type_names.as_ref().map(|n| n.bind(&concrete)) {
            let names = def.type_names.as_ref().expect("bound above");
            let name = &names.names[conflict.name as usize].0;
            let (first, second) = conflict.params;
            self.error(
                Diagnostic::error(format!(
                    "`{name}` can't be both `{}` and `{}`",
                    self.ty_name(&conflict.first),
                    self.ty_name(&concrete[second])
                ))
                .with_label(Label::primary(args[second].value.span, ""))
                .with_label(Label::secondary(
                    args[first].value.span,
                    format!("this makes `{name}` `{}`", self.ty_name(&conflict.first)),
                ))
                .with_note(format!(
                    "`{}` takes the same sig for every `{name}`",
                    def.name
                )),
            );
        }
        let ty = def.ret_for(&concrete);
        let instances = self
            .instances
            .as_deref_mut()
            .expect("calls only happen in functions");
        let instance = instances.request(id, concrete, creator);
        hir::Expr {
            kind: hir::ExprKind::Call(instance, values),
            ty,
            span,
        }
    }

    /// A function used as a value. The value is the function itself: each
    /// call through it picks the version for its argument types, as a
    /// direct call does. Its type is the expected function type if the
    /// function fits it (that type's parameters satisfy the function's),
    /// else the function's own signature.
    fn func_value(
        &mut self,
        id: FuncId,
        _name: &str,
        expected: Option<&Ty>,
        span: Span,
    ) -> (hir::ExprKind, Ty) {
        let decls = self.decls;
        let def = &decls.funcs[id.index()];
        if self.const_context() {
            self.simple_error(
                span,
                "constants and default values can't name functions",
                "",
            );
            return (hir::ExprKind::Error, Ty::Error);
        }
        if let Some(names) = &def.type_names {
            let (name, bound, at) = &names.names[0];
            self.error(
                Diagnostic::error(format!("`{}` can't be a function value", def.name))
                    .with_label(Label::primary(span, ""))
                    .with_label(Label::secondary(
                        *at,
                        format!("`{name}` stands for the sig each call passes"),
                    ))
                    .with_note(
                        "a function value has one type, but this function's types follow its arguments",
                    )
                    .with_note(format!(
                        "help: use a function with plain parameters, like `x {}`",
                        self.decls.sig(*bound).name
                    )),
            );
            return (hir::ExprKind::Error, Ty::Error);
        }
        let own = Ty::Func(
            def.params.iter().map(|p| p.ty.clone()).collect(),
            Box::new(def.ret.clone()),
        );
        let ty = match expected {
            Some(want) if func_fits(decls, &own, want) => want.clone(),
            // Mismatches surface when the value meets its expected type.
            _ => own,
        };
        let instances = self.instances.as_deref_mut().expect("not in a constant");
        instances.value_funcs.push((ty.clone(), id, span));
        (hir::ExprKind::FuncRef(id), ty)
    }

    /// A call through a function value. Arguments match the function type
    /// the way they match a named function's parameters; the site records
    /// the types passed, so every function that can reach it gets a version
    /// for them.
    fn call_value(&mut self, callee: hir::Expr, args: &[ast::Arg], span: Span) -> hir::Expr {
        let (params, ret) = match &callee.ty {
            Ty::Func(params, ret) => (params.clone(), (**ret).clone()),
            other => {
                if !other.is_error() {
                    let name = self.ty_name(other);
                    self.simple_error(
                        callee.span,
                        "this can't be called",
                        format!("it's `{name}`, not a function"),
                    );
                }
                for arg in args {
                    self.expr(&arg.value, None);
                }
                return hir::Expr::error(span);
            }
        };
        for arg in args {
            if let Some(name) = &arg.name {
                self.simple_error(name.span, "function arguments can't be named", "");
            }
        }
        if args.len() != params.len() {
            let s = |n: usize| if n == 1 { "" } else { "s" };
            self.simple_error(
                span,
                format!(
                    "this function takes {} argument{} but {} {} given",
                    params.len(),
                    s(params.len()),
                    args.len(),
                    if args.len() == 1 { "was" } else { "were" }
                ),
                "",
            );
            for arg in args {
                self.expr(&arg.value, None);
            }
            return hir::Expr {
                ty: ret,
                ..hir::Expr::error(span)
            };
        }
        let mut values = Vec::new();
        let mut passed = Vec::new();
        for (arg, param) in args.iter().zip(&params) {
            let empty_list =
                matches!(&arg.value.kind, ast::ExprKind::List(items) if items.is_empty());
            let hint = (!param.contains_sig() || empty_list).then_some(param);
            let h = self.expr(&arg.value, hint);
            let name = match &arg.value.kind {
                ast::ExprKind::Name(n) => Some(n.clone()),
                _ => None,
            };
            let mut ty = param.clone();
            let h = if !param.contains_sig() || h.ty == Ty::Unit {
                self.coerce(h, param)
            } else {
                match self.decls.satisfies(&h.ty, param, Depth::Structural) {
                    Err(reason) => {
                        self.error(
                            Diagnostic::error(format!(
                                "`{}` does not satisfy `{}`",
                                self.ty_name(&h.ty),
                                self.ty_name(param)
                            ))
                            .with_label(Label::primary(arg.value.span, reason))
                            .with_label(Label::secondary(
                                callee.span,
                                format!("this is `{}`", self.ty_name(&callee.ty)),
                            )),
                        );
                    }
                    Ok(()) if !h.ty.is_error() => ty = h.ty.clone(),
                    Ok(()) => {}
                }
                h
            };
            passed.push(CreatorArg {
                span: arg.value.span,
                name,
                ty,
            });
            values.push(h);
        }
        let caller = self.this;
        let instances = self
            .instances
            .as_deref_mut()
            .expect("calls only happen in functions");
        let site = instances.sites.len() as u32;
        instances.sites.push(ValueSite {
            callee: callee.ty.clone(),
            caller,
            span,
            args: passed,
            table: Vec::new(),
        });
        hir::Expr {
            kind: hir::ExprKind::CallValue(Box::new(callee), values, site),
            ty: ret,
            span,
        }
    }

    fn call_extern(
        &mut self,
        id: ExternId,
        callee: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> hir::Expr {
        let def = &self.decls.externs[id.index()];
        if self.no_calls_in_const(span)
            || !self.positional_args(callee, args, def.params.len(), def.span)
        {
            return hir::Expr {
                ty: def.ret.clone(),
                ..hir::Expr::error(span)
            };
        }
        // Natives have fixed layouts, so their parameters are always exact.
        let values = args
            .iter()
            .zip(&def.params)
            .map(|(arg, param)| {
                let h = self.expr(&arg.value, Some(&param.ty));
                self.coerce(h, &param.ty)
            })
            .collect();
        hir::Expr {
            kind: hir::ExprKind::CallExtern(id, values),
            ty: def.ret.clone(),
            span,
        }
    }

    fn convert(
        &mut self,
        target: Ty,
        callee: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> hir::Expr {
        if target == Ty::Bool {
            self.error(
                Diagnostic::error("there is no conversion to `bool`")
                    .with_label(Label::primary(callee.span, ""))
                    .with_note("help: compare instead, e.g. `x != 0`"),
            );
            return hir::Expr::error(span);
        }
        let [arg] = args else {
            self.simple_error(
                span,
                format!("`{}(...)` converts exactly one value", callee.name),
                "",
            );
            return hir::Expr::error(span);
        };
        if let Some(name) = &arg.name {
            self.simple_error(name.span, "conversion arguments can't be named", "");
        }
        let value = self.expr(&arg.value, None);
        let ok = matches!(
            (&target, &value.ty),
            (_, Ty::Error)
                | (Ty::Int, Ty::Int | Ty::Float | Ty::Enum(_))
                | (Ty::Float, Ty::Int | Ty::Float)
                | (
                    Ty::Str,
                    Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Enum(_)
                )
        );
        if !ok {
            let (from, to) = (self.ty_name(&value.ty), self.ty_name(&target));
            self.simple_error(value.span, format!("can't convert `{from}` to `{to}`"), "");
        }
        hir::Expr {
            kind: hir::ExprKind::Convert(Box::new(value)),
            ty: target,
            span,
        }
    }

    fn construct(&mut self, id: SigId, args: &[ast::Arg], span: Span) -> hir::Expr {
        let decls = self.decls;
        let sig = decls.sig(id);
        let mut copy = None;
        let mut fields: Vec<(u32, hir::Expr)> = Vec::new();
        let mut given: HashSet<u32> = HashSet::new();
        for (i, arg) in args.iter().enumerate() {
            let Some(name) = &arg.name else {
                let src = (i == 0).then(|| self.expr(&arg.value, None));
                if let Some(src) = src.filter(|s| matches!(s.ty, Ty::Sig(_) | Ty::Error)) {
                    if let Err(reason) = decls.satisfies(&src.ty, &Ty::Sig(id), Depth::Exact) {
                        self.error(
                            Diagnostic::error(format!(
                                "can't copy `{}` into `{}`",
                                self.ty_name(&src.ty),
                                sig.name
                            ))
                            .with_label(Label::primary(src.span, reason)),
                        );
                    }
                    copy = Some(Box::new(src));
                } else {
                    self.error(
                        Diagnostic::error("sig fields must be named")
                            .with_label(Label::primary(arg.value.span, ""))
                            .with_note(format!("help: write `{}(field: value, ...)`", sig.name)),
                    );
                    if i != 0 {
                        self.expr(&arg.value, None);
                    }
                }
                continue;
            };
            let Some((index, field)) = sig.field(&name.name) else {
                let diag = with_suggestion(
                    Diagnostic::error(format!("`{}` has no field `{}`", sig.name, name.name))
                        .with_label(Label::primary(name.span, "")),
                    &name.name,
                    sig.fields.iter().map(|f| f.name.as_str()),
                );
                self.error(diag);
                self.expr(&arg.value, None);
                continue;
            };
            if !given.insert(index) {
                self.simple_error(
                    name.span,
                    format!("field `{}` is given twice", name.name),
                    "",
                );
            }
            let value = self.expr(&arg.value, Some(&field.ty));
            fields.push((index, self.coerce(value, &field.ty)));
        }
        if copy.is_none() {
            let missing: Vec<String> = sig
                .required
                .iter()
                .filter(|i| !given.contains(i))
                .map(|i| {
                    let f = &sig.fields[*i as usize];
                    format!("`{} {}`", f.name, self.ty_name(&f.ty))
                })
                .collect();
            if !missing.is_empty() {
                let s = if missing.len() == 1 { "" } else { "s" };
                self.error(
                    Diagnostic::error(format!(
                        "missing field{s} {} in `{}`",
                        missing.join(", "),
                        sig.name
                    ))
                    .with_label(Label::primary(span, ""))
                    .with_note("fields with no default value must be given when constructing"),
                );
            }
        }
        hir::Expr {
            kind: hir::ExprKind::Construct {
                sig: id,
                copy,
                fields,
            },
            ty: Ty::Sig(id),
            span,
        }
    }
}
