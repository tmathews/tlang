//! Lowers the checked program (HIR) to bytecode.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use tlang_check::Program;
use tlang_check::hir::{self, AssignOp, BinaryOp, UnaryOp};
use tlang_check::ty::*;
use tlang_syntax::Span;

use crate::bytecode::{ASSERT_OPS, Function, Module, Op, Reg};
use crate::value::Str;

pub fn compile(program: &Program) -> Module {
    let decls = &program.decls;
    let instances = program.instances.len() as u32;
    let sig_inits: Vec<u32> = (0..decls.sigs.len() as u32)
        .map(|i| instances + i)
        .collect();
    let const_inits: Vec<u32> = (0..decls.consts.len() as u32)
        .map(|i| instances + decls.sigs.len() as u32 + i)
        .collect();

    let mut module = Module {
        functions: Vec::new(),
        strings: Vec::new(),
        sig_inits,
        const_inits,
        const_order: const_order(program),
        enum_variants: decls
            .enums
            .iter()
            .map(|e| e.variants.iter().map(|v| Str::from(v.as_str())).collect())
            .collect(),
        default_funcs: HashMap::new(),
        value_sites: Vec::new(),
    };
    let mut strings = HashMap::new();
    // Function types needing a do-nothing function, numbered after
    // everything else and compiled last (one may need another).
    let defaults = RefCell::new(Vec::<Ty>::new());
    let default_base = instances + decls.sigs.len() as u32 + decls.consts.len() as u32;

    for instance in &program.instances {
        let def = &decls.funcs[instance.func.index()];
        let locals: Vec<&Ty> = instance.locals.iter().map(|l| &l.ty).collect();
        let mut c = FnCompiler::new(program, &module.sig_inits, &mut strings, &locals);
        c.block(&instance.body);
        c.emit(Op::ReturnUnit);
        module.functions.push(c.finish(def.name.clone()));
    }

    for (id, sig) in decls.sigs.iter().enumerate() {
        let mut c = FnCompiler::new(program, &module.sig_inits, &mut strings, &[]);
        c.span = sig.span;
        let obj = c.alloc();
        c.emit(Op::NewSig(obj, id as u32, sig.fields.len() as u16));
        for (i, field) in sig.fields.iter().enumerate() {
            let mark = c.next;
            let value = c.alloc();
            let filled = match &field.default {
                Some(default) => {
                    c.expr_to(default, value);
                    true
                }
                None => c.type_default(&field.ty, value),
            };
            if filled {
                c.emit(Op::SetField(obj, i as u16, value));
            }
            c.next = mark;
        }
        c.emit(Op::Return(obj));
        module
            .functions
            .push(c.finish(format!("{} (defaults)", sig.name)));
    }

    for def in &decls.consts {
        let mut c = FnCompiler::new(program, &module.sig_inits, &mut strings, &[]);
        let value = def.value.as_ref().expect("checked constants have values");
        let reg = c.expr(value);
        c.emit(Op::Return(reg));
        module.functions.push(c.finish(def.name.clone()));
    }

    // Each call site's table, and the do-nothing function for its type.
    for site in &program.value_sites {
        let mut registry = defaults.borrow_mut();
        let index = match registry.iter().position(|t| *t == site.callee) {
            Some(i) => i,
            None => {
                registry.push(site.callee.clone());
                registry.len() - 1
            }
        };
        module.value_sites.push(crate::bytecode::SiteTable {
            entries: site.table.iter().map(|(f, i)| (f.0, i.0)).collect(),
            default: default_base + index as u32,
        });
    }

    let mut i = 0;
    while i < defaults.borrow().len() {
        let ty = defaults.borrow()[i].clone();
        let Ty::Func(params, ret) = &ty else {
            unreachable!("only function types have do-nothing functions")
        };
        let params: Vec<&Ty> = params.iter().collect();
        let mut c = FnCompiler::new(program, &module.sig_inits, &mut strings, &params);
        if **ret == Ty::Unit {
            c.emit(Op::ReturnUnit);
        } else {
            let r = c.alloc();
            c.type_default(ret, r);
            c.emit(Op::Return(r));
        }
        module
            .functions
            .push(c.finish("(unassigned function)".to_string()));
        module.default_funcs.insert(ty, default_base + i as u32);
        i += 1;
    }

    let mut ordered: Vec<(Rc<str>, u32)> = strings.into_iter().collect();
    ordered.sort_by_key(|(_, i)| *i);
    module.strings = ordered.into_iter().map(|(s, _)| Str::from(&*s)).collect();
    module
}

/// Constants ordered so each is evaluated after the constants it uses.
/// The checker has already rejected cycles.
fn const_order(program: &Program) -> Vec<u32> {
    fn uses(expr: &hir::Expr, out: &mut Vec<ConstId>) {
        use hir::ExprKind::*;
        match &expr.kind {
            Const(id) => out.push(*id),
            List(items) => items.iter().for_each(|e| uses(e, out)),
            Map(entries) => entries.iter().for_each(|(k, v)| {
                uses(k, out);
                uses(v, out);
            }),
            Unary(_, e) | Convert(e) | Field(e, _) | IsSig(e, _) => uses(e, out),
            Binary(_, a, b) | Index(a, b) => {
                uses(a, out);
                uses(b, out);
            }
            Slice(a, b, c) => {
                uses(a, out);
                uses(b, out);
                uses(c, out);
            }
            Construct { copy, fields, .. } => {
                copy.iter().for_each(|e| uses(e, out));
                fields.iter().for_each(|(_, e)| uses(e, out));
            }
            Call(_, args) | CallExtern(_, args) => args.iter().for_each(|e| uses(e, out)),
            CallValue(callee, args, _) => {
                uses(callee, out);
                args.iter().for_each(|e| uses(e, out));
            }
            Int(_) | Float(_) | Str(_) | Bool(_) | Local(_) | Variant(..) | FuncRef(_) | Error => {}
        }
    }

    fn visit(id: ConstId, program: &Program, done: &mut [bool], order: &mut Vec<u32>) {
        if done[id.index()] {
            return;
        }
        done[id.index()] = true;
        let mut deps = Vec::new();
        if let Some(value) = &program.decls.consts[id.index()].value {
            uses(value, &mut deps);
        }
        for dep in deps {
            visit(dep, program, done, order);
        }
        order.push(id.0);
    }

    let mut done = vec![false; program.decls.consts.len()];
    let mut order = Vec::new();
    for id in 0..program.decls.consts.len() {
        visit(ConstId(id as u32), program, &mut done, &mut order);
    }
    order
}

struct LoopTargets {
    breaks: Vec<usize>,
    continues: Vec<usize>,
    /// Blocks open outside the loop: `break` and `continue` run the
    /// deferred code of the blocks above this.
    defers: usize,
}

struct FnCompiler<'a> {
    program: &'a Program,
    sig_inits: &'a [u32],
    strings: &'a mut HashMap<Rc<str>, u32>,
    code: Vec<Op>,
    spans: Vec<Span>,
    /// Next free register. Locals occupy the registers below the first temp.
    next: Reg,
    max: Reg,
    loops: Vec<LoopTargets>,
    /// For each block being compiled, its `defer`s so far. Each exit
    /// compiles them again in its own place (`docs/syntax.md` §6).
    defers: Vec<Vec<hir::Block>>,
    /// Number literals the enclosing loops loaded before they start, and
    /// the registers holding them (`hoist`).
    hoisted: Vec<(Literal, Reg)>,
    /// Whether each local's type holds references (`Function::refs`).
    local_refs: Vec<bool>,
    /// Instructions, in order, whose result is known not to be a reference
    /// though the operation could write one: a call returning an int.
    scalar_writes: Vec<usize>,
    span: Span,
}

/// A number literal, as a key. Floats by their bits, so `0.0` and `-0.0`
/// stay apart.
#[derive(Clone, Copy, PartialEq)]
enum Literal {
    Int(i64),
    Float(u64),
}

/// The most literals one loop loads ahead of itself.
const MAX_HOISTED: usize = 16;

impl<'a> FnCompiler<'a> {
    fn new(
        program: &'a Program,
        sig_inits: &'a [u32],
        strings: &'a mut HashMap<Rc<str>, u32>,
        locals: &[&Ty],
    ) -> Self {
        let local_refs = locals.iter().map(|ty| holds_ref(ty)).collect();
        let locals = Reg::try_from(locals.len()).expect("too many locals in one function");
        FnCompiler {
            program,
            sig_inits,
            strings,
            code: Vec::new(),
            spans: Vec::new(),
            next: locals,
            max: locals,
            loops: Vec::new(),
            defers: Vec::new(),
            hoisted: Vec::new(),
            local_refs,
            scalar_writes: Vec::new(),
            span: Span::new(tlang_syntax::FileId::default(), 0, 0),
        }
    }

    fn finish(self, name: String) -> Function {
        // A local holds its type's values. A temporary may hold a
        // reference if any operation that can write one writes it, unless
        // its expression's type says that one writes something else.
        let locals = self.local_refs.len();
        let mut refs = self.local_refs.clone();
        refs.resize(self.max as usize, false);
        let mut scalar = self.scalar_writes.iter().peekable();
        for (at, op) in self.code.iter().enumerate() {
            let known_scalar = scalar.next_if_eq(&&at).is_some();
            if let Some(dst) = may_write_ref(op) {
                if dst as usize >= locals && !known_scalar {
                    refs[dst as usize] = true;
                }
            }
        }
        Function {
            name,
            code: self.code,
            spans: self.spans,
            regs: self.max,
            refs: (0..self.max).filter(|&r| refs[r as usize]).collect(),
        }
    }

    fn emit(&mut self, op: Op) -> usize {
        self.code.push(op);
        self.spans.push(self.span);
        self.code.len() - 1
    }

    fn here(&self) -> u32 {
        self.code.len() as u32
    }

    /// Point the jump at `at` to the current position.
    fn patch(&mut self, at: usize) {
        let target = self.here();
        match &mut self.code[at] {
            Op::Jump(t)
            | Op::JumpIf(_, t)
            | Op::JumpIfNot(_, t)
            | Op::JumpUnlessLtI(_, _, t)
            | Op::JumpUnlessLeI(_, _, t)
            | Op::JumpUnlessLtF(_, _, t)
            | Op::JumpUnlessLeF(_, _, t) => *t = target,
            other => unreachable!("patching a non-jump {other:?}"),
        }
    }

    fn alloc(&mut self) -> Reg {
        let reg = self.next;
        self.next = self
            .next
            .checked_add(1)
            .expect("too many registers in one function");
        self.max = self.max.max(self.next);
        reg
    }

    fn alloc_n(&mut self, n: usize) -> Reg {
        let first = self.next;
        for _ in 0..n {
            self.alloc();
        }
        first
    }

    fn string(&mut self, s: &str) -> u32 {
        let len = self.strings.len() as u32;
        *self.strings.entry(Rc::from(s)).or_insert(len)
    }

    fn local(id: LocalId) -> Reg {
        id.0 as Reg
    }

    /// Load the zero value of `ty` into `dst`. Returns false for opaque
    /// fields, which construction always fills.
    fn type_default(&mut self, ty: &Ty, dst: Reg) -> bool {
        match ty {
            Ty::Int => self.emit(Op::Int(dst, 0)),
            Ty::Float => self.emit(Op::Float(dst, 0.0)),
            Ty::Bool => self.emit(Op::Bool(dst, false)),
            Ty::Str => {
                let s = self.string("");
                self.emit(Op::Str(dst, s))
            }
            Ty::Enum(_) => self.emit(Op::Variant(dst, 0)),
            // A union's default is its first member's.
            Ty::Union(u) => {
                let first = self.program.decls.unions[u.index()].members[0];
                self.emit(Op::Call {
                    dst,
                    func: self.sig_inits[first.index()],
                    args: self.next,
                    argc: 0,
                })
            }
            Ty::List(_) => self.emit(Op::NewList(dst, 0, 0)),
            Ty::Map(..) => self.emit(Op::NewMap(dst, 0, 0)),
            Ty::Sig(sig) => self.emit(Op::Call {
                dst,
                func: self.sig_inits[sig.index()],
                args: self.next,
                argc: 0,
            }),
            Ty::Func(..) => self.emit(Op::FuncRef(dst, crate::value::UNASSIGNED)),
            // An unassigned task is done, holding its type's default.
            Ty::Task(value) if **value == Ty::Unit => self.emit(Op::NewTaskUnit(dst)),
            Ty::Task(value) => {
                let held = self.alloc();
                if !self.type_default(value, held) {
                    return false;
                }
                self.emit(Op::NewTask(dst, held))
            }
            Ty::Opaque(_) | Ty::Unit | Ty::Error => return false,
        };
        true
    }

    // ---- Statements ----

    fn block(&mut self, block: &hir::Block) {
        self.defers.push(Vec::new());
        for stmt in &block.stmts {
            // Temporaries live for one statement.
            let mark = self.next;
            self.stmt(stmt);
            self.next = mark;
        }
        let deferred = self.defers.pop().expect("pushed above");
        // After a jump the end of the block is never reached.
        let jumped = matches!(
            block.stmts.last(),
            Some(
                hir::Stmt::Return(_) | hir::Stmt::Break | hir::Stmt::Continue | hir::Stmt::Fail(_)
            )
        );
        if !jumped {
            self.run_deferred(deferred);
        }
    }

    /// Compile the deferred code of the open blocks from `depth` in,
    /// innermost first and newest first, for an exit leaving them.
    fn exit_blocks(&mut self, depth: usize) {
        let deferred: Vec<hir::Block> = self.defers[depth..].iter().flatten().cloned().collect();
        self.run_deferred(deferred);
    }

    fn run_deferred(&mut self, deferred: Vec<hir::Block>) {
        for block in deferred.iter().rev() {
            let mark = self.next;
            self.block(block);
            self.next = mark;
        }
    }

    fn stmt(&mut self, stmt: &hir::Stmt) {
        match stmt {
            hir::Stmt::Let(local, value) => self.expr_to(value, Self::local(*local)),
            hir::Stmt::Assign { target, op, value } => self.assign(target, *op, value),
            hir::Stmt::Transfer(t) => self.transfer(t),
            hir::Stmt::If {
                branches,
                else_block,
            } => {
                let mut ends = Vec::new();
                for (cond, block) in branches {
                    let skip = self.jump_unless(cond);
                    self.block(block);
                    ends.push(self.emit(Op::Jump(0)));
                    self.patch(skip);
                }
                if let Some(block) = else_block {
                    self.block(block);
                }
                for end in ends {
                    self.patch(end);
                }
            }
            hir::Stmt::Loop(head, body) => self.loop_stmt(head, body),
            hir::Stmt::Block(block) => self.block(block),
            hir::Stmt::Match {
                value,
                arms,
                default,
                ..
            } => self.match_stmt(value, arms, default.as_ref()),
            hir::Stmt::Return(Some(value)) => {
                // The value first: deferred code runs after it's worked out.
                let r = self.expr(value);
                self.exit_blocks(0);
                self.emit(Op::Return(r));
            }
            hir::Stmt::Return(None) => {
                self.exit_blocks(0);
                self.emit(Op::ReturnUnit);
            }
            hir::Stmt::Defer(block) => {
                self.defers
                    .last_mut()
                    .expect("statements are inside a block")
                    .push(block.clone());
            }
            hir::Stmt::Break => {
                let depth = self.loops.last().expect("checked: break in loop").defers;
                self.exit_blocks(depth);
                let at = self.emit(Op::Jump(0));
                self.loops
                    .last_mut()
                    .expect("checked: break in loop")
                    .breaks
                    .push(at);
            }
            hir::Stmt::Continue => {
                let depth = self.loops.last().expect("checked: continue in loop").defers;
                self.exit_blocks(depth);
                let at = self.emit(Op::Jump(0));
                self.loops
                    .last_mut()
                    .expect("checked: continue in loop")
                    .continues
                    .push(at);
            }
            hir::Stmt::Assert(cond) => self.assert(cond),
            hir::Stmt::Fail(message) => {
                let m = self.expr(message);
                self.emit(Op::Fail(m));
            }
            hir::Stmt::Expr(e) => {
                self.expr(e);
            }
        }
    }

    /// Jump unless `cond` holds, with the comparison and the jump in one op
    /// when it compares numbers. Returns the jump, to patch.
    fn jump_unless(&mut self, cond: &hir::Expr) -> usize {
        use BinaryOp::*;
        if let hir::ExprKind::Binary(op @ (Lt | Le | Gt | Ge), l, r) = &cond.kind {
            if matches!(l.ty, Ty::Int | Ty::Float) {
                let a = self.expr(l);
                let b = self.expr(r);
                self.span = cond.span;
                // `>` and `>=` swap operands, as in `binary`.
                let (a, b) = if matches!(op, Gt | Ge) {
                    (b, a)
                } else {
                    (a, b)
                };
                let float = l.ty == Ty::Float;
                return self.emit(match (op, float) {
                    (Lt | Gt, false) => Op::JumpUnlessLtI(a, b, 0),
                    (Le | Ge, false) => Op::JumpUnlessLeI(a, b, 0),
                    (Lt | Gt, true) => Op::JumpUnlessLtF(a, b, 0),
                    _ => Op::JumpUnlessLeF(a, b, 0),
                });
            }
        }
        let c = self.expr(cond);
        self.emit(Op::JumpIfNot(c, 0))
    }

    /// `dst op= value`, for a compound assignment at `span`.
    fn compound(&mut self, op: AssignOp, ty: &Ty, dst: Reg, value: &hir::Expr, span: Span) {
        let added = match op {
            AssignOp::Add => add_constant(BinaryOp::Add, ty, value),
            AssignOp::Sub => add_constant(BinaryOp::Sub, ty, value),
            _ => None,
        };
        if let Some(k) = added {
            self.span = span;
            self.emit(Op::AddIK(dst, dst, k));
            return;
        }
        let v = self.expr(value);
        self.span = span;
        self.emit(arith(op, ty, dst, dst, v));
    }

    /// Check `cond`, failing with its operands shown when it's a comparison.
    fn assert(&mut self, cond: &hir::Expr) {
        let (c, lhs, rhs, op) = match &cond.kind {
            hir::ExprKind::Binary(op, l, r) if op.is_comparison() => {
                let a = self.expr(l);
                let b = self.expr(r);
                let c = self.alloc();
                self.span = cond.span;
                self.emit(operation(*op, &l.ty, &r.ty, c, a, b));
                let code = ASSERT_OPS
                    .iter()
                    .position(|s| *s == op.symbol())
                    .expect("a comparison") as u8;
                (c, a, b, code)
            }
            _ => (self.expr(cond), 0, 0, 0),
        };
        self.span = cond.span;
        let ok = self.emit(Op::JumpIf(c, 0));
        self.emit(Op::AssertFailed { lhs, rhs, op });
        self.patch(ok);
    }

    /// Store the value in `value` into a place.
    fn store(&mut self, target: &hir::Expr, value: Reg) {
        self.span = target.span;
        match &target.kind {
            hir::ExprKind::Local(id) => {
                let dst = Self::local(*id);
                if dst != value {
                    self.emit(Op::Move(dst, value));
                }
            }
            hir::ExprKind::Field(base, index) => {
                let obj = self.inside(base);
                self.span = target.span;
                self.emit(Op::SetField(obj, *index as u16, value));
            }
            hir::ExprKind::Index(base, index) => {
                let list = self.inside_if(quiet(index), base);
                let i = self.expr(index);
                self.span = target.span;
                if let Ty::Map(..) = base.ty {
                    self.emit(Op::MapSet(list, i, value));
                } else {
                    self.emit(Op::SetIndex(list, i, value));
                }
            }
            other => unreachable!("checked: not a place {other:?}"),
        }
    }

    fn assign(&mut self, target: &hir::Expr, op: AssignOp, value: &hir::Expr) {
        if op == AssignOp::Set {
            // Compute into a temporary first: the value may read the target
            // (`p = vec2(x: p.y)`), so it can't be built in place.
            let v = self.expr(value);
            self.store(target, v);
            return;
        }
        // Evaluate the place's object and index once, then read-modify-write.
        match &target.kind {
            hir::ExprKind::Local(id) => {
                let local = Self::local(*id);
                self.compound(op, &target.ty, local, value, target.span);
            }
            hir::ExprKind::Field(base, index) => {
                let obj = self.inside_if(quiet(value), base);
                let current = self.alloc();
                self.span = target.span;
                self.emit(Op::GetField(current, obj, *index as u16));
                self.compound(op, &target.ty, current, value, target.span);
                self.emit(Op::SetField(obj, *index as u16, current));
            }
            hir::ExprKind::Index(base, index) => {
                let list = self.inside_if(quiet(index) && quiet(value), base);
                let i = self.expr(index);
                let current = self.alloc();
                self.span = target.span;
                let is_map = matches!(base.ty, Ty::Map(..));
                self.emit(if is_map {
                    Op::MapGet(current, list, i)
                } else {
                    Op::Index(current, list, i)
                });
                self.compound(op, &target.ty, current, value, target.span);
                self.emit(if is_map {
                    Op::MapSet(list, i, current)
                } else {
                    Op::SetIndex(list, i, current)
                });
            }
            other => unreachable!("checked: not a place {other:?}"),
        }
    }

    fn source(&mut self, source: &hir::Source) -> Reg {
        match source {
            hir::Source::Value(v) => self.expr(v),
            hir::Source::Remove { list, index } => {
                let l = self.expr(list);
                let i = self.expr(index);
                let dst = self.alloc();
                self.span = list.span;
                if let Ty::Map(..) = list.ty {
                    self.emit(Op::MapRemove(dst, l, i));
                } else {
                    self.emit(Op::Remove(dst, l, i));
                }
                dst
            }
        }
    }

    fn transfer(&mut self, transfer: &hir::Transfer) {
        match transfer {
            hir::Transfer::Push { list, value } => {
                let l = self.inside_if(quiet_source(value), list);
                let v = self.source(value);
                self.span = list.span;
                self.emit(Op::Push(l, v));
            }
            hir::Transfer::Insert { list, index, value } => {
                let l = self.inside_if(quiet(index) && quiet_source(value), list);
                let i = self.expr(index);
                let v = self.source(value);
                self.span = list.span;
                self.emit(Op::Insert(l, i, v));
            }
            hir::Transfer::Append { list, from } => {
                let l = self.expr(list);
                let f = self.expr(from);
                self.span = list.span;
                self.emit(Op::Append(l, f));
            }
            hir::Transfer::Into {
                target,
                list,
                index,
            } => {
                let v = self.source(&hir::Source::Remove {
                    list: list.clone(),
                    index: index.clone(),
                });
                self.store(target, v);
            }
        }
    }

    fn loop_stmt(&mut self, head: &hir::Loop, body: &hir::Block) {
        let hoisted = self.hoisted.len();
        self.hoist(head, body);
        self.loops.push(LoopTargets {
            breaks: Vec::new(),
            continues: Vec::new(),
            defers: self.defers.len(),
        });
        let continue_at;
        let mut exit = None;
        match head {
            hir::Loop::Forever => {
                continue_at = self.here();
                self.block(body);
                self.emit(Op::Jump(continue_at));
            }
            hir::Loop::While(cond) => {
                continue_at = self.here();
                exit = Some(self.jump_unless(cond));
                self.block(body);
                self.emit(Op::Jump(continue_at));
            }
            hir::Loop::Each { index, item, list } => {
                // Hold the list in a temp so reassigning the variable inside
                // the loop doesn't change what is iterated.
                let l = self.alloc();
                self.expr_to(list, l);
                let is_map = matches!(list.ty, Ty::Map(..));
                let len = self.alloc();
                self.emit(if is_map {
                    Op::LenMap(len, l)
                } else {
                    Op::LenList(len, l)
                });
                let i = self.alloc();
                self.emit(Op::Int(i, 0));
                exit = Some(self.emit(Op::JumpUnlessLtI(i, len, 0)));
                let top = self.here();
                self.span = list.span;
                if is_map {
                    self.emit(Op::CheckMapLen(l, len));
                    if let Some(key) = index {
                        self.emit(Op::MapKeyAt(Self::local(*key), l, i));
                    }
                    if let Some(item) = item {
                        self.emit(Op::MapValueAt(Self::local(*item), l, i));
                    }
                } else {
                    self.emit(Op::CheckLen(l, len));
                    if let Some(index) = index {
                        self.emit(Op::Move(Self::local(*index), i));
                    }
                    if let Some(item) = item {
                        self.emit(Op::Index(Self::local(*item), l, i));
                    }
                }
                self.block(body);
                continue_at = self.here();
                self.emit(Op::ForLoop(i, len, top));
            }
            hir::Loop::Range { var, start, end } => {
                // The variable is the counter: the body can't assign it.
                let i = match var {
                    Some(var) => Self::local(*var),
                    None => self.alloc(),
                };
                self.expr_to(start, i);
                let last = self.alloc();
                self.expr_to(end, last);
                exit = Some(self.emit(Op::JumpUnlessLtI(i, last, 0)));
                let top = self.here();
                self.block(body);
                continue_at = self.here();
                self.emit(Op::ForLoop(i, last, top));
            }
        }
        let targets = self.loops.pop().expect("pushed above");
        for at in targets.continues {
            match &mut self.code[at] {
                Op::Jump(t) => *t = continue_at,
                _ => unreachable!(),
            }
        }
        for at in targets.breaks.into_iter().chain(exit) {
            self.patch(at);
        }
        self.hoisted.truncate(hoisted);
    }

    /// Load the number literals a loop's body (and a `while` condition)
    /// uses into registers before the loop, so each pass reuses them
    /// instead of loading them again. Nothing writes these registers: an
    /// operation only writes the register it was given, never an operand.
    fn hoist(&mut self, head: &hir::Loop, body: &hir::Block) {
        let mut found = Vec::new();
        if let hir::Loop::While(cond) = head {
            expr_literals(cond, &mut found);
        }
        block_literals(body, &mut found);
        let mut added = 0;
        for literal in found {
            if added == MAX_HOISTED {
                break;
            }
            if self.hoisted.iter().any(|(l, _)| *l == literal) {
                continue;
            }
            let r = self.alloc();
            self.emit(match literal {
                Literal::Int(v) => Op::Int(r, v),
                Literal::Float(bits) => Op::Float(r, f64::from_bits(bits)),
            });
            self.hoisted.push((literal, r));
            added += 1;
        }
    }

    fn match_stmt(
        &mut self,
        value: &hir::Expr,
        arms: &[(Vec<hir::Pattern>, hir::Block)],
        default: Option<&hir::Block>,
    ) {
        let v = self.alloc();
        self.expr_to(value, v);
        let pattern = self.alloc();
        let hit = self.alloc();
        let mut arm_jumps: Vec<Vec<usize>> = Vec::new();
        for (patterns, _) in arms {
            let mut jumps = Vec::new();
            for p in patterns {
                match p {
                    hir::Pattern::Int(i) => self.emit(Op::Int(pattern, *i)),
                    hir::Pattern::Variant(i) => self.emit(Op::Variant(pattern, *i)),
                    hir::Pattern::Str(s) => {
                        let s = self.string(s);
                        self.emit(Op::Str(pattern, s))
                    }
                    hir::Pattern::Sig(sig) => {
                        self.emit(Op::IsSig(hit, v, sig.0));
                        jumps.push(self.emit(Op::JumpIf(hit, 0)));
                        continue;
                    }
                };
                self.emit(Op::Eq(hit, v, pattern));
                jumps.push(self.emit(Op::JumpIf(hit, 0)));
            }
            arm_jumps.push(jumps);
        }
        let to_default = self.emit(Op::Jump(0));
        let mut ends = Vec::new();
        for ((_, block), jumps) in arms.iter().zip(arm_jumps) {
            for at in jumps {
                self.patch(at);
            }
            self.block(block);
            ends.push(self.emit(Op::Jump(0)));
        }
        self.patch(to_default);
        if let Some(block) = default {
            self.block(block);
        }
        for at in ends {
            self.patch(at);
        }
    }

    // ---- Expressions ----

    /// Evaluate into some register: a local's own register, or a new temp.
    fn expr(&mut self, e: &hir::Expr) -> Reg {
        let literal = match e.kind {
            hir::ExprKind::Local(id) => return Self::local(id),
            hir::ExprKind::Int(v) => Some(Literal::Int(v)),
            hir::ExprKind::Float(v) => Some(Literal::Float(v.to_bits())),
            _ => None,
        };
        if let Some((_, r)) = self.hoisted.iter().find(|(l, _)| Some(*l) == literal) {
            return *r;
        }
        let dst = self.alloc();
        self.expr_to(e, dst);
        dst
    }

    /// Evaluate a sig, list or map that is only looked inside: read or
    /// written through, never copied anywhere. One read from a field or a
    /// list is then not held (`Op::GetFieldRef`), which is sound while the
    /// field or list still holds it. So the caller must use the register
    /// right away, compiling nothing between this and its last use but
    /// `quiet` expressions: only an assignment or a transfer changes a
    /// field or a list, and those are statements, reached from inside an
    /// expression only through a call.
    fn inside(&mut self, e: &hir::Expr) -> Reg {
        use hir::ExprKind as K;
        if !matches!(e.ty, Ty::Sig(_) | Ty::List(_) | Ty::Map(..)) {
            return self.expr(e);
        }
        match &e.kind {
            K::Field(base, index) => {
                let obj = self.inside(base);
                let dst = self.alloc();
                self.span = e.span;
                self.emit(Op::GetFieldRef(dst, obj, *index as u16));
                dst
            }
            K::Index(base, index) if matches!(base.ty, Ty::List(_)) && quiet(index) => {
                let list = self.inside(base);
                let i = self.expr(index);
                let dst = self.alloc();
                self.span = e.span;
                self.emit(Op::IndexRef(dst, list, i));
                dst
            }
            _ => self.expr(e),
        }
    }

    /// `inside` when `quiet`: whether what the caller compiles before the
    /// register's last use is.
    fn inside_if(&mut self, quiet: bool, e: &hir::Expr) -> Reg {
        if quiet { self.inside(e) } else { self.expr(e) }
    }

    fn expr_to(&mut self, e: &hir::Expr, dst: Reg) {
        let start = self.code.len();
        self.value_to(e, dst);
        // The last instruction writes the result, of `e`'s type.
        if self.code.len() > start && !holds_ref(&e.ty) {
            let last = self.code.len() - 1;
            if may_write_ref(&self.code[last]) == Some(dst) {
                self.scalar_writes.push(last);
            }
        }
    }

    fn value_to(&mut self, e: &hir::Expr, dst: Reg) {
        use hir::ExprKind as K;
        self.span = e.span;
        match &e.kind {
            K::Int(v) => {
                self.emit(Op::Int(dst, *v));
            }
            K::Float(v) => {
                self.emit(Op::Float(dst, *v));
            }
            K::Bool(v) => {
                self.emit(Op::Bool(dst, *v));
            }
            K::Str(s) => {
                let s = self.string(s);
                self.emit(Op::Str(dst, s));
            }
            K::Variant(_, i) => {
                self.emit(Op::Variant(dst, *i));
            }
            K::Const(id) => {
                self.emit(Op::Const(dst, id.0));
            }
            K::Local(id) => {
                let src = Self::local(*id);
                if src != dst {
                    self.emit(Op::Move(dst, src));
                }
            }
            K::List(items) => {
                let first = self.alloc_n(items.len());
                for (i, item) in items.iter().enumerate() {
                    self.expr_to(item, first + i as Reg);
                }
                self.span = e.span;
                self.emit(Op::NewList(dst, first, items.len() as u16));
            }
            K::Map(entries) => {
                let first = self.alloc_n(entries.len() * 2);
                for (i, (k, v)) in entries.iter().enumerate() {
                    self.expr_to(k, first + 2 * i as Reg);
                    self.expr_to(v, first + 2 * i as Reg + 1);
                }
                self.span = e.span;
                self.emit(Op::NewMap(dst, first, entries.len() as u16));
            }
            K::Unary(op, operand) => {
                let r = match op {
                    UnaryOp::Len => self.inside(operand),
                    _ => self.expr(operand),
                };
                self.span = e.span;
                let op = match (op, &operand.ty) {
                    (UnaryOp::Neg, Ty::Int) => Op::NegI(dst, r),
                    (UnaryOp::Neg, _) => Op::NegF(dst, r),
                    (UnaryOp::Not, _) => Op::Not(dst, r),
                    (UnaryOp::Len, Ty::Str) => Op::LenStr(dst, r),
                    (UnaryOp::Len, Ty::Map(..)) => Op::LenMap(dst, r),
                    (UnaryOp::Len, _) => Op::LenList(dst, r),
                    (UnaryOp::Ready, _) => Op::TaskReady(dst, r),
                    (UnaryOp::Get, _) => Op::TaskGet(dst, r),
                };
                self.emit(op);
            }
            K::Binary(op @ (BinaryOp::And | BinaryOp::Or), lhs, rhs) => {
                self.expr_to(lhs, dst);
                let short = if *op == BinaryOp::And {
                    self.emit(Op::JumpIfNot(dst, 0))
                } else {
                    self.emit(Op::JumpIf(dst, 0))
                };
                self.expr_to(rhs, dst);
                self.patch(short);
            }
            K::Binary(op, lhs, rhs) if add_constant(*op, &lhs.ty, rhs).is_some() => {
                let a = self.expr(lhs);
                self.span = e.span;
                let k = add_constant(*op, &lhs.ty, rhs).expect("matched");
                self.emit(Op::AddIK(dst, a, k));
            }
            K::Binary(op, lhs, rhs) => {
                let a = self.expr(lhs);
                let b = match op {
                    BinaryOp::In => self.inside(rhs),
                    _ => self.expr(rhs),
                };
                self.span = e.span;
                self.emit(operation(*op, &lhs.ty, &rhs.ty, dst, a, b));
            }
            K::FuncRef(func) => {
                self.emit(Op::FuncRef(dst, func.0));
            }
            K::CallValue(callee, args, site) => {
                let f = self.expr(callee);
                let first = self.alloc_n(args.len());
                for (i, arg) in args.iter().enumerate() {
                    self.expr_to(arg, first + i as Reg);
                }
                self.span = e.span;
                self.emit(Op::CallValue {
                    dst,
                    callee: f,
                    args: first,
                    argc: args.len() as u16,
                    site: *site,
                });
            }
            K::Call(instance, args) => {
                let first = self.alloc_n(args.len());
                for (i, arg) in args.iter().enumerate() {
                    self.expr_to(arg, first + i as Reg);
                }
                self.span = e.span;
                self.emit(Op::Call {
                    dst,
                    func: instance.0,
                    args: first,
                    argc: args.len() as u16,
                });
            }
            K::CallExtern(ext, args) => {
                let first = self.alloc_n(args.len());
                for (i, arg) in args.iter().enumerate() {
                    self.expr_to(arg, first + i as Reg);
                }
                self.span = e.span;
                self.emit(Op::CallExtern {
                    dst,
                    ext: ext.0,
                    args: first,
                    argc: args.len() as u16,
                });
            }
            K::Construct { sig, copy, fields } => {
                self.construct(*sig, copy.as_deref(), fields, dst, e.span)
            }
            K::Convert(value) => {
                let r = self.expr(value);
                self.span = e.span;
                let op = match (&value.ty, &e.ty) {
                    (Ty::Int, Ty::Float) => Op::IntToFloat(dst, r),
                    (Ty::Float, Ty::Int) => Op::FloatToInt(dst, r),
                    (Ty::Enum(_), Ty::Int) => Op::EnumToInt(dst, r),
                    (Ty::Enum(id), Ty::Str) => Op::EnumToStr(dst, r, id.0),
                    (from, Ty::Str) if *from != Ty::Str => Op::ToStr(dst, r),
                    _ => Op::Move(dst, r),
                };
                self.emit(op);
            }
            K::Field(base, index) => {
                let obj = self.inside(base);
                self.span = e.span;
                self.emit(Op::GetField(dst, obj, *index as u16));
            }
            K::IsSig(value, sig) => {
                let obj = self.inside(value);
                self.span = e.span;
                self.emit(Op::IsSig(dst, obj, sig.0));
            }
            K::Index(base, index) => {
                let list = self.inside_if(quiet(index), base);
                let i = self.expr(index);
                self.span = e.span;
                if let Ty::Map(..) = base.ty {
                    self.emit(Op::MapGet(dst, list, i));
                } else {
                    self.emit(Op::Index(dst, list, i));
                }
            }
            K::Slice(base, start, end) => {
                let list = self.inside_if(quiet(start) && quiet(end), base);
                let s = self.expr(start);
                let t = self.expr(end);
                self.span = e.span;
                self.emit(Op::Slice(dst, list, s, t));
            }
            K::Error => unreachable!("programs with errors never reach the VM"),
        }
    }

    fn construct(
        &mut self,
        sig: SigId,
        copy: Option<&hir::Expr>,
        fields: &[(u32, hir::Expr)],
        dst: Reg,
        span: Span,
    ) {
        // Evaluate everything before building, so field values can't
        // observe the half-built object.
        let src = copy.map(|c| self.expr(c));
        let values: Vec<(u32, Reg)> = fields.iter().map(|(i, v)| (*i, self.expr(v))).collect();
        self.span = span;
        self.emit(Op::Call {
            dst,
            func: self.sig_inits[sig.index()],
            args: self.next,
            argc: 0,
        });
        if let (Some(src), Some(copy)) = (src, copy) {
            let Ty::Sig(from) = copy.ty else {
                unreachable!("checked: copy from a sig")
            };
            let decls = &self.program.decls;
            let tmp = self.alloc();
            for (i, field) in decls.sig(sig).fields.iter().enumerate() {
                let (from_index, _) = decls
                    .sig(from)
                    .field(&field.name)
                    .expect("checked: copy source has every field");
                self.emit(Op::GetField(tmp, src, from_index as u16));
                self.emit(Op::SetField(dst, i as u16, tmp));
            }
        }
        for (index, value) in values {
            self.emit(Op::SetField(dst, index as u16, value));
        }
    }
}

/// A binary operation, including `in`, which depends on the right side.
fn operation(op: BinaryOp, lhs: &Ty, rhs: &Ty, dst: Reg, a: Reg, b: Reg) -> Op {
    match (op, rhs) {
        (BinaryOp::In, Ty::Map(..)) => Op::MapHas(dst, a, b),
        (BinaryOp::In, _) => Op::ListHas(dst, a, b),
        _ => binary(op, lhs, dst, a, b),
    }
}

/// Whether evaluating the expression runs no function, of the scripts' or
/// the host's: then it changes no field, list or map (`FnCompiler::inside`).
fn quiet(e: &hir::Expr) -> bool {
    use hir::ExprKind as K;
    match &e.kind {
        K::Call(..) | K::CallValue(..) | K::CallExtern(..) => false,
        // Runs the sig's defaults.
        K::Construct { .. } => false,
        K::Unary(_, x) | K::Convert(x) | K::Field(x, _) | K::IsSig(x, _) => quiet(x),
        K::Binary(_, a, b) | K::Index(a, b) => quiet(a) && quiet(b),
        K::Slice(a, b, c) => quiet(a) && quiet(b) && quiet(c),
        K::List(items) => items.iter().all(quiet),
        K::Map(entries) => entries.iter().all(|(k, v)| quiet(k) && quiet(v)),
        K::Int(_)
        | K::Float(_)
        | K::Bool(_)
        | K::Str(_)
        | K::Local(_)
        | K::Const(_)
        | K::Variant(..)
        | K::FuncRef(_) => true,
        K::Error => unreachable!("programs with errors never reach the VM"),
    }
}

/// `quiet`, for what a transfer moves. Taking it out of another list
/// changes that list, so only a plain value is.
fn quiet_source(source: &hir::Source) -> bool {
    match source {
        hir::Source::Value(v) => quiet(v),
        hir::Source::Remove { .. } => false,
    }
}

/// Whether values of the type are references, or may be.
fn holds_ref(ty: &Ty) -> bool {
    match ty {
        Ty::Int | Ty::Float | Ty::Bool | Ty::Enum(_) | Ty::Func(..) | Ty::Unit => false,
        Ty::Str
        | Ty::Opaque(_)
        | Ty::Sig(_)
        | Ty::Union(_)
        | Ty::List(_)
        | Ty::Map(..)
        | Ty::Task(_)
        | Ty::Error => true,
    }
}

/// The register an instruction writes, if what it writes can be a
/// reference.
fn may_write_ref(op: &Op) -> Option<Reg> {
    match *op {
        Op::Str(d, _)
        | Op::Const(d, _)
        | Op::Move(d, _)
        | Op::Concat(d, ..)
        | Op::ToStr(d, _)
        | Op::EnumToStr(d, ..)
        | Op::Call { dst: d, .. }
        | Op::CallExtern { dst: d, .. }
        | Op::CallValue { dst: d, .. }
        | Op::NewSig(d, ..)
        | Op::GetField(d, ..)
        | Op::NewList(d, ..)
        | Op::Index(d, ..)
        | Op::Slice(d, ..)
        | Op::Remove(d, ..)
        | Op::NewMap(d, ..)
        | Op::MapGet(d, ..)
        | Op::MapRemove(d, ..)
        | Op::MapKeyAt(d, ..)
        | Op::MapValueAt(d, ..)
        | Op::NewTask(d, ..)
        | Op::NewTaskUnit(d)
        | Op::TaskGet(d, ..) => Some(d),
        // Numbers, bools, enums, function values or nothing; `Return`
        // leaves `Unit` behind.
        Op::Int(..)
        | Op::IsSig(..)
        | Op::Float(..)
        | Op::Bool(..)
        | Op::Variant(..)
        | Op::AddI(..)
        | Op::SubI(..)
        | Op::MulI(..)
        | Op::DivI(..)
        | Op::RemI(..)
        | Op::AddF(..)
        | Op::SubF(..)
        | Op::MulF(..)
        | Op::DivF(..)
        | Op::AddIK(..)
        | Op::NegI(..)
        | Op::NegF(..)
        | Op::Not(..)
        | Op::LenList(..)
        | Op::LenStr(..)
        | Op::TaskReady(..)
        | Op::Eq(..)
        | Op::Ne(..)
        | Op::LtI(..)
        | Op::LeI(..)
        | Op::LtF(..)
        | Op::LeF(..)
        | Op::LtS(..)
        | Op::LeS(..)
        | Op::IntToFloat(..)
        | Op::FloatToInt(..)
        | Op::EnumToInt(..)
        | Op::Jump(_)
        | Op::JumpIf(..)
        | Op::JumpIfNot(..)
        | Op::JumpUnlessLtI(..)
        | Op::JumpUnlessLeI(..)
        | Op::JumpUnlessLtF(..)
        | Op::JumpUnlessLeF(..)
        | Op::ForLoop(..)
        | Op::Return(_)
        | Op::ReturnUnit
        | Op::FuncRef(..)
        | Op::Fail(_)
        | Op::AssertFailed { .. }
        // An unowned reference: nothing to let go of.
        | Op::GetFieldRef(..)
        | Op::IndexRef(..)
        | Op::SetField(..)
        | Op::SetIndex(..)
        | Op::Push(..)
        | Op::Insert(..)
        | Op::Append(..)
        | Op::CheckLen(..)
        | Op::MapSet(..)
        | Op::MapHas(..)
        | Op::ListHas(..)
        | Op::LenMap(..)
        | Op::CheckMapLen(..) => None,
    }
}

/// The number literals in a block, in order, for `FnCompiler::hoist`.
/// Leaves out those that `AddIK` takes as its constant, and the ones
/// compiled straight into a loop's own registers (a range's bounds, the
/// list a loop goes over), which are loaded once anyway.
fn block_literals(block: &hir::Block, out: &mut Vec<Literal>) {
    use hir::Stmt as S;
    for stmt in &block.stmts {
        match stmt {
            S::Let(_, e) | S::Return(Some(e)) | S::Assert(e) | S::Fail(e) | S::Expr(e) => {
                expr_literals(e, out)
            }
            S::Assign { target, op, value } => {
                expr_literals(target, out);
                let added = match op {
                    AssignOp::Add => add_constant(BinaryOp::Add, &target.ty, value),
                    AssignOp::Sub => add_constant(BinaryOp::Sub, &target.ty, value),
                    _ => None,
                };
                if added.is_none() {
                    expr_literals(value, out);
                }
            }
            S::Transfer(t) => {
                let source = |s: &hir::Source, out: &mut Vec<Literal>| match s {
                    hir::Source::Value(v) => expr_literals(v, out),
                    hir::Source::Remove { list, index } => {
                        expr_literals(list, out);
                        expr_literals(index, out);
                    }
                };
                match t {
                    hir::Transfer::Push { list, value } => {
                        expr_literals(list, out);
                        source(value, out);
                    }
                    hir::Transfer::Insert { list, index, value } => {
                        expr_literals(list, out);
                        expr_literals(index, out);
                        source(value, out);
                    }
                    hir::Transfer::Append { list, from } => {
                        expr_literals(list, out);
                        expr_literals(from, out);
                    }
                    hir::Transfer::Into {
                        target,
                        list,
                        index,
                    } => {
                        expr_literals(target, out);
                        expr_literals(list, out);
                        expr_literals(index, out);
                    }
                }
            }
            S::If {
                branches,
                else_block,
            } => {
                for (cond, block) in branches {
                    expr_literals(cond, out);
                    block_literals(block, out);
                }
                if let Some(block) = else_block {
                    block_literals(block, out);
                }
            }
            S::Loop(head, body) => {
                if let hir::Loop::While(cond) = head {
                    expr_literals(cond, out);
                }
                block_literals(body, out);
            }
            S::Match {
                value,
                arms,
                default,
                ..
            } => {
                expr_literals(value, out);
                for (_, block) in arms {
                    block_literals(block, out);
                }
                if let Some(block) = default {
                    block_literals(block, out);
                }
            }
            S::Block(block) | S::Defer(block) => block_literals(block, out),
            S::Return(None) | S::Break | S::Continue => {}
        }
    }
}

fn expr_literals(e: &hir::Expr, out: &mut Vec<Literal>) {
    use hir::ExprKind as K;
    match &e.kind {
        K::Int(v) => out.push(Literal::Int(*v)),
        K::Float(v) => out.push(Literal::Float(v.to_bits())),
        K::Binary(op, l, r) => {
            expr_literals(l, out);
            if add_constant(*op, &l.ty, r).is_none() {
                expr_literals(r, out);
            }
        }
        K::Unary(_, x) | K::Convert(x) | K::Field(x, _) | K::IsSig(x, _) => expr_literals(x, out),
        K::Index(a, b) => {
            expr_literals(a, out);
            expr_literals(b, out);
        }
        K::Slice(a, b, c) => {
            expr_literals(a, out);
            expr_literals(b, out);
            expr_literals(c, out);
        }
        K::List(items) | K::Call(_, items) | K::CallExtern(_, items) => {
            items.iter().for_each(|x| expr_literals(x, out))
        }
        K::CallValue(callee, args, _) => {
            expr_literals(callee, out);
            args.iter().for_each(|x| expr_literals(x, out));
        }
        K::Map(entries) => {
            for (k, v) in entries {
                expr_literals(k, out);
                expr_literals(v, out);
            }
        }
        K::Construct { copy, fields, .. } => {
            if let Some(c) = copy {
                expr_literals(c, out);
            }
            fields.iter().for_each(|(_, v)| expr_literals(v, out));
        }
        K::Str(_)
        | K::Bool(_)
        | K::Local(_)
        | K::Const(_)
        | K::Variant(..)
        | K::FuncRef(_)
        | K::Error => {}
    }
}

/// The constant for `AddIK`, when `op` adds or subtracts an int literal
/// that fits in one.
fn add_constant(op: BinaryOp, ty: &Ty, rhs: &hir::Expr) -> Option<i32> {
    let (Ty::Int, hir::ExprKind::Int(v)) = (ty, &rhs.kind) else {
        return None;
    };
    let k = match op {
        BinaryOp::Add => *v,
        BinaryOp::Sub => v.checked_neg()?,
        _ => return None,
    };
    i32::try_from(k).ok()
}

/// The operation behind a compound assignment like `+=`.
fn arith(op: AssignOp, ty: &Ty, dst: Reg, a: Reg, b: Reg) -> Op {
    match (op, ty) {
        (AssignOp::Add, Ty::Str) => Op::Concat(dst, a, b),
        (AssignOp::Add, _) => binary(BinaryOp::Add, ty, dst, a, b),
        (AssignOp::Sub, _) => binary(BinaryOp::Sub, ty, dst, a, b),
        (AssignOp::Mul, _) => binary(BinaryOp::Mul, ty, dst, a, b),
        (AssignOp::Div, _) => binary(BinaryOp::Div, ty, dst, a, b),
        (AssignOp::Rem, _) => binary(BinaryOp::Rem, ty, dst, a, b),
        (AssignOp::Set, _) => unreachable!("plain assignment has no operation"),
    }
}

fn binary(op: BinaryOp, ty: &Ty, dst: Reg, a: Reg, b: Reg) -> Op {
    use BinaryOp::*;
    match (op, ty) {
        (Add, Ty::Int) => Op::AddI(dst, a, b),
        (Add, Ty::Float) => Op::AddF(dst, a, b),
        (Add, _) => Op::Concat(dst, a, b),
        (Sub, Ty::Int) => Op::SubI(dst, a, b),
        (Sub, _) => Op::SubF(dst, a, b),
        (Mul, Ty::Int) => Op::MulI(dst, a, b),
        (Mul, _) => Op::MulF(dst, a, b),
        (Div, Ty::Int) => Op::DivI(dst, a, b),
        (Div, _) => Op::DivF(dst, a, b),
        (Rem, _) => Op::RemI(dst, a, b),
        (Eq, _) => Op::Eq(dst, a, b),
        (Ne, _) => Op::Ne(dst, a, b),
        (Lt, Ty::Int) => Op::LtI(dst, a, b),
        (Lt, Ty::Float) => Op::LtF(dst, a, b),
        (Lt, _) => Op::LtS(dst, a, b),
        (Le, Ty::Int) => Op::LeI(dst, a, b),
        (Le, Ty::Float) => Op::LeF(dst, a, b),
        (Le, _) => Op::LeS(dst, a, b),
        (Gt, Ty::Int) => Op::LtI(dst, b, a),
        (Gt, Ty::Float) => Op::LtF(dst, b, a),
        (Gt, _) => Op::LtS(dst, b, a),
        (Ge, Ty::Int) => Op::LeI(dst, b, a),
        (Ge, Ty::Float) => Op::LeF(dst, b, a),
        (Ge, _) => Op::LeS(dst, b, a),
        (And | Or, _) => unreachable!("short-circuit ops are compiled separately"),
        (In, _) => unreachable!("`in` is compiled by `operation`"),
    }
}
