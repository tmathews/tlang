//! Typed, name-resolved program produced by the checker and consumed by the
//! VM. Each function appears once per instance, with concrete types.

use tlang_syntax::Span;
pub use tlang_syntax::ast::{AssignOp, BinaryOp, UnaryOp};

use crate::ty::*;

/// A call through a function value: the version of each function that can
/// reach it, for the types it passes.
pub struct ValueSite {
    pub callee: Ty,
    pub table: Vec<(FuncId, InstanceId)>,
}

pub struct Instance {
    pub func: FuncId,
    /// Concrete parameter types for this instance.
    pub args: Vec<Ty>,
    pub params: Vec<LocalId>,
    pub locals: Vec<Local>,
    pub ret: Ty,
    pub body: Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalKind {
    Param,
    Var,
    Const,
    LoopVar,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
    pub kind: LocalKind,
    pub span: Span,
}

#[derive(Clone, Debug, Default)]
pub struct Block {
    pub stmts: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let(LocalId, Expr),
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
    },
    Transfer(Transfer),
    If {
        branches: Vec<(Expr, Block)>,
        else_block: Option<Block>,
    },
    Loop(Loop, Block),
    Match {
        value: Expr,
        arms: Vec<(Vec<Pattern>, Block)>,
        default: Option<Block>,
        /// Every enum variant is covered without a default arm.
        exhaustive: bool,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    /// A runtime error if false. A comparison keeps its operands so the
    /// error can show them.
    Assert(Expr),
    /// A runtime error with the message.
    Fail(Expr),
    /// A nested scope.
    Block(Block),
    /// Code to run when the enclosing block exits, however it exits
    /// (except by a runtime error). The compiler places a copy at each exit.
    Defer(Block),
    Expr(Expr),
}

/// The forms of `<<` (`docs/syntax.md` §6).
#[derive(Clone, Debug)]
pub enum Transfer {
    /// `xs << v`
    Push { list: Expr, value: Source },
    /// `xs[i] << v`
    Insert {
        list: Expr,
        index: Expr,
        value: Source,
    },
    /// `xs << ys`: move every element of `from` to the end of `list`.
    Append { list: Expr, from: Expr },
    /// `v << xs[i]`
    Into {
        target: Expr,
        list: Expr,
        index: Expr,
    },
}

#[derive(Clone, Debug)]
pub enum Source {
    Value(Expr),
    /// `xs[i]` on the right of `<<`: removed from `list`.
    Remove {
        list: Expr,
        index: Expr,
    },
}

#[derive(Clone, Debug)]
pub enum Loop {
    Forever,
    While(Expr),
    Each {
        index: Option<LocalId>,
        item: Option<LocalId>,
        list: Expr,
    },
    Range {
        var: Option<LocalId>,
        start: Expr,
        end: Expr,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    Int(i64),
    Str(String),
    Variant(u32),
    /// A union's member: the value is a sig of this id.
    Sig(SigId),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Local(LocalId),
    Const(ConstId),
    Variant(EnumId, u32),
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    Unary(UnaryOp, Box<Expr>),
    Binary(BinaryOp, Box<Expr>, Box<Expr>),
    Call(InstanceId, Vec<Expr>),
    /// A function as a value. Which version runs is picked per call, by
    /// the call's site.
    FuncRef(FuncId),
    /// A call through a function value, with its site in
    /// `Program::value_sites`.
    CallValue(Box<Expr>, Vec<Expr>, u32),
    CallExtern(ExternId, Vec<Expr>),
    /// `S(...)`. Fields not listed take their defaults, or come from `copy`.
    Construct {
        sig: SigId,
        copy: Option<Box<Expr>>,
        fields: Vec<(u32, Expr)>,
    },
    /// `int(x)`, `float(x)`, `str(x)`; the target is this expression's type.
    Convert(Box<Expr>),
    Field(Box<Expr>, u32),
    Index(Box<Expr>, Box<Expr>),
    Slice(Box<Expr>, Box<Expr>, Box<Expr>),
    /// `v is door`: whether a union's value is that member.
    IsSig(Box<Expr>, SigId),
    /// Already reported; never reaches the VM.
    Error,
}

impl Expr {
    pub fn error(span: Span) -> Expr {
        Expr {
            kind: ExprKind::Error,
            ty: Ty::Error,
            span,
        }
    }
}
