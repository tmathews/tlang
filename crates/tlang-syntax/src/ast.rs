//! Syntax tree for one `.tl` file. Every node keeps the span it was parsed
//! from so later stages can point errors at source.

use crate::{FileId, Span};

#[derive(Clone, Debug, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub id: FileId,
    /// `namespace ui` at the top: every name the file declares is `ui::name`.
    pub namespace: Option<Ident>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Sig(SigDecl),
    Enum(EnumDecl),
    Union(UnionDecl),
    Opaque(OpaqueDecl),
    Extern(ExternDecl),
    Func(FuncDecl),
    Const(Binding),
    Test(TestDecl),
}

/// `test "name" { ... }`: run by `tlang test` and hosts, never by the game.
#[derive(Clone, Debug, PartialEq)]
pub struct TestDecl {
    pub name: String,
    pub name_span: Span,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SigDecl {
    pub name: Ident,
    pub members: Vec<SigMember>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SigMember {
    /// `..other`
    Embed {
        name: Ident,
        span: Span,
    },
    Field(Field),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: Ident,
    pub ty: Type,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumDecl {
    pub name: Ident,
    pub variants: Vec<Ident>,
    pub span: Span,
}

/// `union thing { door, spawn, ..other }`: a value that is one of the
/// member sigs.
#[derive(Clone, Debug, PartialEq)]
pub struct UnionDecl {
    pub name: Ident,
    pub members: Vec<UnionMember>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UnionMember {
    /// A sig by name.
    Sig(Ident),
    /// `..other`: another union's members, flattened in.
    Embed { name: Ident, span: Span },
}

#[derive(Clone, Debug, PartialEq)]
pub struct OpaqueDecl {
    pub name: Ident,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FuncSig {
    pub name: Ident,
    pub params: Vec<Param>,
    pub ret: Option<Type>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub ty: Type,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExternDecl {
    pub sig: FuncSig,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FuncDecl {
    pub sig: FuncSig,
    pub body: Block,
    pub span: Span,
}

/// `var`/`const` in a block, or a top-level `const`.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub name: Ident,
    pub ty: Option<Type>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Named(Ident),
    List(Box<Type>, Span),
    /// `[K: V]`
    Map(Box<Type>, Box<Type>, Span),
    /// `func(T, U) R`: a function value's type.
    Func(Vec<Type>, Option<Box<Type>>, Span),
    /// `task T`, or a bare `task` that produces nothing.
    Task(Option<Box<Type>>, Span),
    /// `T body` in a parameter: names the sig that came in, which must
    /// satisfy `body`, so the return type and other parameters can use it.
    Bound(Ident, Ident),
}

impl Type {
    pub fn span(&self) -> Span {
        match self {
            Type::Named(name) => name.span,
            Type::Bound(name, bound) => name.span.to(bound.span),
            Type::List(_, span)
            | Type::Map(_, _, span)
            | Type::Func(_, _, span)
            | Type::Task(_, span) => *span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    Var(Binding),
    Const(Binding),
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
    },
    /// `target << value`
    Transfer {
        target: Expr,
        value: Expr,
    },
    If {
        /// `if` and each `else if`, in order.
        branches: Vec<(Expr, Block)>,
        else_block: Option<Block>,
    },
    For {
        head: ForHead,
        body: Block,
    },
    Match {
        value: Expr,
        arms: Vec<MatchArm>,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    /// `assert cond`: a runtime error showing the comparison if false.
    Assert(Expr),
    /// `fail message`: a runtime error with the message.
    Fail(Expr),
    /// `{ ... }` on its own: a nested scope. Its names end with it, and its
    /// `defer`s run as it exits.
    Block(Block),
    /// `defer stmt` or `defer { ... }`: run when the enclosing block exits.
    /// The one-statement form is a block of one.
    Defer(Block),
    /// Only calls are allowed; the parser rejects anything else.
    Expr(Expr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

impl AssignOp {
    pub fn symbol(self) -> &'static str {
        match self {
            AssignOp::Set => "=",
            AssignOp::Add => "+=",
            AssignOp::Sub => "-=",
            AssignOp::Mul => "*=",
            AssignOp::Div => "/=",
            AssignOp::Rem => "%=",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ForHead {
    /// `for { }`
    Forever,
    /// `for cond { }`
    While(Expr),
    /// `for x in xs { }` / `for i, x in xs { }`
    Each {
        index: Option<Ident>,
        item: Ident,
        list: Expr,
    },
    /// `for i in a..b { }`
    Range { var: Ident, start: Expr, end: Expr },
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    Wildcard(Span),
    /// One or more comma-separated values. On a union, these are member
    /// names.
    Values(Vec<Expr>),
    /// `door d`: a union's member, with a name for the value as that
    /// member.
    Bind {
        member: Ident,
        name: Ident,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Name(String),
    List(Vec<Expr>),
    /// `["a": 1, "b": 2]`, or `[:]` when empty.
    Map(Vec<(Expr, Expr)>),
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// A call by name: a function, a sig construction, a conversion, or a
    /// local holding a function value. The checker tells which.
    Call {
        callee: Ident,
        args: Vec<Arg>,
    },
    /// A call of a function value that isn't a plain name: `b.on_click(g)`,
    /// `handlers[i](g)`.
    CallValue {
        callee: Box<Expr>,
        args: Vec<Arg>,
    },
    Field {
        base: Box<Expr>,
        name: Ident,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Slice {
        base: Box<Expr>,
        start: Box<Expr>,
        end: Box<Expr>,
    },
    /// `v is door`, or `v is door d` as an `if`'s condition, naming the
    /// value as that member in the branch.
    Is {
        value: Box<Expr>,
        member: Ident,
        name: Option<Ident>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    /// Set for named arguments (`x: 1.0`), only valid in sig construction.
    pub name: Option<Ident>,
    pub value: Expr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    Len,
    /// `ready t`: whether a task is done.
    Ready,
    /// `get t`: a task's value, waiting for it if need be.
    Get,
}

impl UnaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            UnaryOp::Neg => "-",
            UnaryOp::Not => "!",
            UnaryOp::Len => "#",
            UnaryOp::Ready => "ready",
            UnaryOp::Get => "get",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    /// `k in m`, `x in xs`
    In,
}

impl BinaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
            BinaryOp::Eq => "==",
            BinaryOp::Ne => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Le => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Ge => ">=",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
            BinaryOp::In => "in",
        }
    }

    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            BinaryOp::Eq
                | BinaryOp::Ne
                | BinaryOp::Lt
                | BinaryOp::Le
                | BinaryOp::Gt
                | BinaryOp::Ge
                | BinaryOp::In
        )
    }
}
