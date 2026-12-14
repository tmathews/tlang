use std::fmt;

use crate::Span;

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),

    // Keywords
    Sig,
    Enum,
    Union,
    Is,
    Opaque,
    Extern,
    Func,
    Var,
    Const,
    If,
    Else,
    For,
    In,
    Match,
    Return,
    Break,
    Continue,
    True,
    False,
    Test,
    Assert,
    Fail,
    Defer,
    Namespace,
    Task,
    Ready,
    Get,

    // Delimiters
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    /// `::`, in qualified names: `ui::draw`, `::draw`
    ColonColon,
    Dot,
    DotDot,

    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    Hash,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Shl,

    Newline,
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl TokenKind {
    pub fn keyword(word: &str) -> Option<TokenKind> {
        use TokenKind::*;
        Some(match word {
            "sig" => Sig,
            "enum" => Enum,
            "union" => Union,
            "is" => Is,
            "opaque" => Opaque,
            "extern" => Extern,
            "func" => Func,
            "var" => Var,
            "const" => Const,
            "if" => If,
            "else" => Else,
            "for" => For,
            "in" => In,
            "match" => Match,
            "return" => Return,
            "break" => Break,
            "continue" => Continue,
            "true" => True,
            "false" => False,
            "test" => Test,
            "assert" => Assert,
            "fail" => Fail,
            "defer" => Defer,
            "namespace" => Namespace,
            "task" => Task,
            "ready" => Ready,
            "get" => Get,
            _ => return None,
        })
    }

    /// Source spelling of tokens that have a fixed one, empty otherwise.
    pub fn text(&self) -> &'static str {
        use TokenKind::*;
        match self {
            Sig => "sig",
            Enum => "enum",
            Union => "union",
            Is => "is",
            Opaque => "opaque",
            Extern => "extern",
            Func => "func",
            Var => "var",
            Const => "const",
            If => "if",
            Else => "else",
            For => "for",
            In => "in",
            Match => "match",
            Return => "return",
            Break => "break",
            Continue => "continue",
            True => "true",
            False => "false",
            Test => "test",
            Assert => "assert",
            Fail => "fail",
            Defer => "defer",
            Namespace => "namespace",
            Task => "task",
            Ready => "ready",
            Get => "get",
            LParen => "(",
            RParen => ")",
            LBracket => "[",
            RBracket => "]",
            LBrace => "{",
            RBrace => "}",
            Comma => ",",
            Colon => ":",
            ColonColon => "::",
            Dot => ".",
            DotDot => "..",
            Plus => "+",
            Minus => "-",
            Star => "*",
            Slash => "/",
            Percent => "%",
            Bang => "!",
            Hash => "#",
            Eq => "=",
            PlusEq => "+=",
            MinusEq => "-=",
            StarEq => "*=",
            SlashEq => "/=",
            PercentEq => "%=",
            EqEq => "==",
            BangEq => "!=",
            Lt => "<",
            LtEq => "<=",
            Gt => ">",
            GtEq => ">=",
            AndAnd => "&&",
            OrOr => "||",
            Shl => "<<",
            Ident(_) | Int(_) | Float(_) | Str(_) | Newline | Eof => "",
        }
    }

    /// A line that ends with this token continues onto the next line
    /// (`docs/syntax.md` §2, statement termination).
    pub fn continues_line(&self) -> bool {
        use TokenKind::*;
        matches!(
            self,
            Plus | Minus
                | Star
                | Slash
                | Percent
                | Bang
                | Hash
                | Eq
                | PlusEq
                | MinusEq
                | StarEq
                | SlashEq
                | PercentEq
                | EqEq
                | BangEq
                | Lt
                | LtEq
                | Gt
                | GtEq
                | AndAnd
                | OrOr
                | Shl
                | Comma
                | Colon
                | ColonColon
                | Dot
                | DotDot
        )
    }

    /// Whether it is a word the language keeps for itself.
    pub fn is_keyword(&self) -> bool {
        TokenKind::keyword(self.text()).is_some()
    }

    /// Tokens that start a top-level declaration.
    pub fn starts_item(&self) -> bool {
        use TokenKind::*;
        matches!(
            self,
            Sig | Enum | Union | Opaque | Extern | Func | Const | Test | Namespace
        )
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenKind::Ident(name) => write!(f, "`{name}`"),
            TokenKind::Int(value) => write!(f, "`{value}`"),
            TokenKind::Float(value) => write!(f, "`{value:?}`"),
            TokenKind::Str(_) => f.write_str("a string"),
            TokenKind::Newline => f.write_str("end of line"),
            TokenKind::Eof => f.write_str("end of file"),
            other => write!(f, "`{}`", other.text()),
        }
    }
}
