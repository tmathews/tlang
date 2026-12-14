//! Recursive descent parser with precedence climbing for expressions.
//!
//! Errors never stop the parse: after reporting one, the parser skips to the
//! next statement (inside a block) or the next declaration (at top level) and
//! keeps going, so one file reports all of its syntax errors at once.

use crate::ast::*;
use crate::token::{Token, TokenKind};
use crate::{Diagnostic, FileId, Label, Span};

/// The error has already been reported; the caller should recover.
type PResult<T> = Result<T, ()>;

pub fn parse_tokens(file: FileId, tokens: Vec<Token>, diags: &mut Vec<Diagnostic>) -> File {
    let mut parser = Parser {
        tokens,
        pos: 0,
        diags,
    };
    let namespace = parser.namespace();
    File {
        id: file,
        namespace,
        items: parser.items(),
    }
}

/// Parse a file holding one expression and nothing else: a data file
/// (`docs/serialize.md`). `None` if it had a syntax error.
pub fn parse_value_tokens(tokens: Vec<Token>, diags: &mut Vec<Diagnostic>) -> Option<Expr> {
    let mut parser = Parser {
        tokens,
        pos: 0,
        diags,
    };
    parser.skip_newlines();
    let expr = parser.expr().ok()?;
    parser.skip_newlines();
    if !parser.at(&TokenKind::Eof) {
        let span = parser.span();
        parser.report(
            Diagnostic::error("a data file holds one value")
                .with_label(Label::primary(span, "expected the end of the file")),
        );
        return None;
    }
    Some(expr)
}

struct Parser<'a> {
    tokens: Vec<Token>,
    pos: usize,
    diags: &'a mut Vec<Diagnostic>,
}

/// Binding power of each binary operator, from `docs/syntax.md` §7.
fn binary_op(kind: &TokenKind) -> Option<(BinaryOp, u8)> {
    use TokenKind as T;
    Some(match kind {
        T::OrOr => (BinaryOp::Or, 1),
        T::AndAnd => (BinaryOp::And, 2),
        T::EqEq => (BinaryOp::Eq, 3),
        T::BangEq => (BinaryOp::Ne, 3),
        T::Lt => (BinaryOp::Lt, 3),
        T::LtEq => (BinaryOp::Le, 3),
        T::Gt => (BinaryOp::Gt, 3),
        T::GtEq => (BinaryOp::Ge, 3),
        T::In => (BinaryOp::In, 3),
        T::Plus => (BinaryOp::Add, 4),
        T::Minus => (BinaryOp::Sub, 4),
        T::Star => (BinaryOp::Mul, 5),
        T::Slash => (BinaryOp::Div, 5),
        T::Percent => (BinaryOp::Rem, 5),
        _ => return None,
    })
}

fn assign_op(kind: &TokenKind) -> Option<AssignOp> {
    use TokenKind as T;
    Some(match kind {
        T::Eq => AssignOp::Set,
        T::PlusEq => AssignOp::Add,
        T::MinusEq => AssignOp::Sub,
        T::StarEq => AssignOp::Mul,
        T::SlashEq => AssignOp::Div,
        T::PercentEq => AssignOp::Rem,
        _ => return None,
    })
}

fn is_place(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(_) => true,
        ExprKind::Field { base, .. } | ExprKind::Index { base, .. } => is_place(base),
        _ => false,
    }
}

impl Parser<'_> {
    // ---- Token helpers ----

    fn peek(&self) -> &TokenKind {
        &self.tokens[self.pos].kind
    }

    fn nth(&self, n: usize) -> &TokenKind {
        &self.tokens[(self.pos + n).min(self.tokens.len() - 1)].kind
    }

    fn at(&self, kind: &TokenKind) -> bool {
        self.peek() == kind
    }

    fn span(&self) -> Span {
        self.tokens[self.pos].span
    }

    fn prev_span(&self) -> Span {
        self.tokens[self.pos.saturating_sub(1)].span
    }

    fn bump(&mut self) -> Token {
        let token = self.tokens[self.pos].clone();
        if token.kind != TokenKind::Eof {
            self.pos += 1;
        }
        token
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        let found = self.at(kind);
        if found {
            self.bump();
        }
        found
    }

    fn skip_newlines(&mut self) {
        while self.eat(&TokenKind::Newline) {}
    }

    fn at_line_end(&self) -> bool {
        matches!(
            self.peek(),
            TokenKind::Newline | TokenKind::RBrace | TokenKind::Eof
        )
    }

    // ---- Errors ----

    fn report(&mut self, diag: Diagnostic) {
        self.diags.push(diag);
    }

    fn expected_diag(&self, what: &str) -> Diagnostic {
        Diagnostic::error(format!("expected {what}, found {}", self.peek()))
            .with_label(Label::primary(self.span(), format!("expected {what}")))
    }

    fn expected<T>(&mut self, what: &str) -> PResult<T> {
        let diag = self.expected_diag(what);
        self.report(diag);
        Err(())
    }

    fn expect(&mut self, kind: TokenKind) -> PResult<Span> {
        if self.at(&kind) {
            Ok(self.bump().span)
        } else {
            self.expected(&format!("`{}`", kind.text()))
        }
    }

    /// Expect the closer for `open`, pointing back at the opener if missing.
    fn expect_close(&mut self, close: TokenKind, open: Span) -> PResult<Span> {
        if self.at(&close) {
            return Ok(self.bump().span);
        }
        let opener = match close {
            TokenKind::RParen => "(",
            TokenKind::RBracket => "[",
            _ => "{",
        };
        let diag = self
            .expected_diag(&format!("`{}`", close.text()))
            .with_label(Label::secondary(
                open,
                format!("this `{opener}` is never closed"),
            ));
        self.report(diag);
        Err(())
    }

    fn ident(&mut self, what: &str) -> PResult<Ident> {
        match self.peek() {
            TokenKind::Ident(name) => {
                let name = name.clone();
                let span = self.bump().span;
                Ok(Ident { name, span })
            }
            kind if kind.is_keyword() => {
                let word = kind.text();
                let diag = self.expected_diag(what).with_note(format!(
                    "`{word}` is a keyword, so it can't be used as a name"
                ));
                self.report(diag);
                Err(())
            }
            _ => self.expected(what),
        }
    }

    /// After a statement, declaration or member: the line must end here.
    fn expect_line_end(&mut self, what: &str) -> PResult<()> {
        if self.at_line_end() {
            Ok(())
        } else {
            self.expected(&format!("end of line after {what}"))
        }
    }

    // ---- Recovery ----

    /// Skip to the next top-level declaration: an item keyword at the start
    /// of a line, outside any braces.
    fn recover_item(&mut self) {
        let mut depth = 0u32;
        loop {
            let line_start = self.pos == 0 || self.tokens[self.pos - 1].kind == TokenKind::Newline;
            match self.peek() {
                TokenKind::Eof => return,
                kind if depth == 0 && line_start && kind.starts_item() => return,
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => depth = depth.saturating_sub(1),
                _ => {}
            }
            self.bump();
        }
    }

    /// Skip to the end of the current line (or the `}` closing this block),
    /// stepping over any nested blocks.
    fn recover_line(&mut self) {
        let mut depth = 0u32;
        loop {
            match self.peek() {
                TokenKind::Eof => return,
                TokenKind::Newline | TokenKind::RBrace if depth == 0 => return,
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => depth -= 1,
                _ => {}
            }
            self.bump();
        }
    }

    // ---- Declarations ----

    /// `namespace name`, before any declaration.
    fn namespace(&mut self) -> Option<Ident> {
        self.skip_newlines();
        if !self.at(&TokenKind::Namespace) {
            return None;
        }
        self.bump();
        let name = self.ident("the namespace's name").ok()?;
        if self.expect_line_end("the namespace").is_err() {
            self.recover_item();
        }
        Some(name)
    }

    /// A name, qualified or not: `name`, `ns::name`, or `::name` for a root
    /// name a namespace shadows. Kept as one string the checker resolves.
    fn path(&mut self, what: &str) -> PResult<Ident> {
        let start = self.span();
        let root = self.eat(&TokenKind::ColonColon);
        let first = self.ident(what)?;
        let mut name = if root {
            format!("::{}", first.name)
        } else {
            first.name
        };
        if !root && self.eat(&TokenKind::ColonColon) {
            let second = self.ident(what)?;
            name = format!("{name}::{}", second.name);
        }
        if self.at(&TokenKind::ColonColon) {
            self.report(
                Diagnostic::error("namespaces are one level deep")
                    .with_label(Label::primary(start.to(self.span()), ""))
                    .with_note("a name is `name`, `ns::name`, or `::name` for the root"),
            );
            return Err(());
        }
        Ok(Ident {
            name,
            span: start.to(self.prev_span()),
        })
    }

    fn items(&mut self) -> Vec<Item> {
        let mut items = Vec::new();
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Eof) {
                return items;
            }
            let start = self.pos;
            match self.item() {
                Ok(item) => {
                    items.push(item);
                    if self.expect_line_end("a declaration").is_err() {
                        self.recover_item();
                    }
                }
                Err(()) => self.recover_item(),
            }
            // Every round must consume something, or a recovery bug becomes
            // an endless loop of the same error.
            if self.pos == start {
                debug_assert!(false, "no progress at {:?}", self.peek());
                self.bump();
            }
        }
    }

    fn item(&mut self) -> PResult<Item> {
        match self.peek() {
            TokenKind::Sig => self.sig_decl().map(Item::Sig),
            TokenKind::Enum => self.enum_decl().map(Item::Enum),
            TokenKind::Union => self.union_decl().map(Item::Union),
            TokenKind::Opaque => {
                let start = self.bump().span;
                let name = self.ident("a type name")?;
                let span = start.to(name.span);
                Ok(Item::Opaque(OpaqueDecl { name, span }))
            }
            TokenKind::Extern => self.extern_decl().map(Item::Extern),
            TokenKind::Func => self.func_decl().map(Item::Func),
            TokenKind::Test => self.test_decl().map(Item::Test),
            TokenKind::Namespace => {
                self.report(
                    Diagnostic::error("the `namespace` line must come before any declaration")
                        .with_label(Label::primary(self.span(), ""))
                        .with_note("a file is in one namespace, named on its first line"),
                );
                // Consume it: recovery stops at item keywords, so leaving it
                // would report it again forever.
                self.bump();
                if matches!(self.peek(), TokenKind::Ident(_)) {
                    self.bump();
                }
                Err(())
            }
            TokenKind::Const => self.binding().map(Item::Const),
            TokenKind::Var => {
                let diag = Diagnostic::error("`var` is not allowed at the top level")
                    .with_label(Label::primary(self.span(), "there are no mutable globals"))
                    .with_note("help: use `const`, or keep the state in a sig passed to functions");
                self.report(diag);
                Err(())
            }
            _ => self
                .expected("a declaration (`sig`, `enum`, `func`, `const`, `opaque` or `extern`)"),
        }
    }

    fn sig_decl(&mut self) -> PResult<SigDecl> {
        let start = self.bump().span;
        let name = self.ident("a sig name")?;
        let open = self.expect(TokenKind::LBrace)?;
        if !self.at(&TokenKind::Newline) {
            let diag = self
                .expected_diag("end of line after `{`")
                .with_note("sig fields go one per line:\n    sig vec2 {\n        x float\n        y float\n    }");
            self.report(diag);
            return Err(());
        }
        self.skip_newlines();

        let mut members = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            match self.sig_member() {
                Ok(member) => {
                    members.push(member);
                    if !self.at(&TokenKind::Newline) {
                        let diag = self
                            .expected_diag("end of line after field")
                            .with_note("sig fields go one per line");
                        self.report(diag);
                        self.recover_line();
                    }
                }
                Err(()) => self.recover_line(),
            }
            self.skip_newlines();
        }
        let end = self.expect_close(TokenKind::RBrace, open)?;
        Ok(SigDecl {
            name,
            members,
            span: start.to(end),
        })
    }

    fn sig_member(&mut self) -> PResult<SigMember> {
        if self.at(&TokenKind::DotDot) {
            let start = self.bump().span;
            let name = self.path("a sig name to embed")?;
            let span = start.to(name.span);
            return Ok(SigMember::Embed { name, span });
        }
        let name = self.ident("a field name")?;
        let ty = self.ty_with_help(&format!("fields need a type: `{} int`", name.name), false)?;
        let default = if self.eat(&TokenKind::Eq) {
            Some(self.expr()?)
        } else {
            None
        };
        let span = name.span.to(self.prev_span());
        Ok(SigMember::Field(Field {
            name,
            ty,
            default,
            span,
        }))
    }

    fn enum_decl(&mut self) -> PResult<EnumDecl> {
        let start = self.bump().span;
        let name = self.ident("an enum name")?;
        let open = self.expect(TokenKind::LBrace)?;
        self.skip_newlines();
        let mut variants = Vec::new();
        while !self.at(&TokenKind::RBrace) {
            variants.push(self.ident("a variant name")?);
            self.skip_newlines();
            if !self.eat(&TokenKind::Comma) {
                break;
            }
            self.skip_newlines();
        }
        let end = self.expect_close(TokenKind::RBrace, open)?;
        if variants.is_empty() {
            self.report(
                Diagnostic::error("an enum needs at least one variant")
                    .with_label(Label::primary(name.span, "")),
            );
        }
        Ok(EnumDecl {
            name,
            variants,
            span: start.to(end),
        })
    }

    fn union_decl(&mut self) -> PResult<UnionDecl> {
        let start = self.bump().span;
        let name = self.ident("a union name")?;
        let open = self.expect(TokenKind::LBrace)?;
        self.skip_newlines();
        let mut members = Vec::new();
        while !self.at(&TokenKind::RBrace) {
            if self.at(&TokenKind::DotDot) {
                let from = self.bump().span;
                let other = self.path("a union")?;
                let span = from.to(other.span);
                members.push(UnionMember::Embed { name: other, span });
            } else {
                members.push(UnionMember::Sig(self.path("a sig")?));
            }
            self.skip_newlines();
            if !self.eat(&TokenKind::Comma) {
                break;
            }
            self.skip_newlines();
        }
        let end = self.expect_close(TokenKind::RBrace, open)?;
        if members.is_empty() {
            self.report(
                Diagnostic::error("a union needs at least one member")
                    .with_label(Label::primary(name.span, "")),
            );
        }
        Ok(UnionDecl {
            name,
            members,
            span: start.to(end),
        })
    }

    fn test_decl(&mut self) -> PResult<TestDecl> {
        let start = self.bump().span;
        let TokenKind::Str(name) = self.peek().clone() else {
            let diag = self
                .expected_diag("the test's name, as a string")
                .with_note("help: `test \"what it checks\" { ... }`");
            self.report(diag);
            return Err(());
        };
        let name_span = self.bump().span;
        let body = self.block()?;
        let span = start.to(body.span);
        Ok(TestDecl {
            name,
            name_span,
            body,
            span,
        })
    }

    fn extern_decl(&mut self) -> PResult<ExternDecl> {
        let start = self.bump().span;
        if !self.at(&TokenKind::Func) {
            return self.expected("`func` after `extern`");
        }
        self.bump();
        let sig = self.func_sig()?;
        if self.at(&TokenKind::LBrace) {
            self.report(
                Diagnostic::error("extern functions have no body").with_label(Label::primary(
                    self.span(),
                    "the host provides this function",
                )),
            );
            // Skip the body so the next declaration still parses.
            let _ = self.block();
        }
        Ok(ExternDecl {
            sig,
            span: start.to(self.prev_span()),
        })
    }

    fn func_decl(&mut self) -> PResult<FuncDecl> {
        let start = self.bump().span;
        let sig = self.func_sig()?;
        let body = self.block()?;
        let span = start.to(body.span);
        Ok(FuncDecl { sig, body, span })
    }

    fn func_sig(&mut self) -> PResult<FuncSig> {
        let name = self.ident("a function name")?;
        let open = self.expect(TokenKind::LParen)?;
        let mut params = Vec::new();
        while !self.at(&TokenKind::RParen) {
            let name = self.ident("a parameter name")?;
            let ty = self.ty_with_help(
                &format!("parameters need a type: `{} int`", name.name),
                true,
            )?;
            params.push(Param { name, ty });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect_close(TokenKind::RParen, open)?;
        let ret = if self.at_type() {
            // Type names aren't introduced here, but say so in the checker.
            Some(self.ty_in(true)?)
        } else {
            None
        };
        Ok(FuncSig { name, params, ret })
    }

    /// `const`/`var` name [type] = value
    fn binding(&mut self) -> PResult<Binding> {
        let start = self.bump().span;
        let name = self.ident("a name")?;
        let ty = if self.at(&TokenKind::Eq) {
            None
        } else {
            Some(self.ty()?)
        };
        if !self.at(&TokenKind::Eq) {
            let diag = self.expected_diag("`=`").with_note(format!(
                "help: every variable needs a value: `{} = ...`",
                name.name
            ));
            self.report(diag);
            return Err(());
        }
        self.bump();
        let value = self.expr()?;
        let span = start.to(value.span);
        Ok(Binding {
            name,
            ty,
            value,
            span,
        })
    }

    /// Whether a type starts here.
    fn at_type(&self) -> bool {
        matches!(
            self.peek(),
            TokenKind::Ident(_)
                | TokenKind::ColonColon
                | TokenKind::LBracket
                | TokenKind::Func
                | TokenKind::Task
        )
    }

    fn ty(&mut self) -> PResult<Type> {
        self.ty_in(false)
    }

    /// A type, where `names` allows `T body` (in a function signature, where
    /// nothing else follows a type on its line).
    fn ty_in(&mut self, names: bool) -> PResult<Type> {
        match self.peek() {
            TokenKind::Ident(_) | TokenKind::ColonColon => {
                let name = self.path("a type")?;
                // Two names in a row: `T body` names the type that came in.
                if names && matches!(self.peek(), TokenKind::Ident(_) | TokenKind::ColonColon) {
                    let bound = self.path("a sig")?;
                    return Ok(Type::Bound(name, bound));
                }
                Ok(Type::Named(name))
            }
            TokenKind::Func => {
                let start = self.bump().span;
                let open = self.expect(TokenKind::LParen)?;
                let mut params = Vec::new();
                while !self.at(&TokenKind::RParen) {
                    params.push(self.ty()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let close = self.expect_close(TokenKind::RParen, open)?;
                let ret = if self.at_type() {
                    Some(Box::new(self.ty()?))
                } else {
                    None
                };
                let end = ret.as_ref().map_or(close, |r| r.span());
                Ok(Type::Func(params, ret, start.to(end)))
            }
            TokenKind::Task => {
                let start = self.bump().span;
                // `task` alone produces nothing, as `func()` returns nothing.
                if !self.at_type() {
                    return Ok(Type::Task(None, start));
                }
                let inner = self.ty()?;
                let span = start.to(inner.span());
                Ok(Type::Task(Some(Box::new(inner)), span))
            }
            TokenKind::LBracket => {
                let open = self.bump().span;
                let inner = self.ty_in(names)?;
                if self.eat(&TokenKind::Colon) {
                    let value = self.ty_in(names)?;
                    let close = self.expect_close(TokenKind::RBracket, open)?;
                    return Ok(Type::Map(Box::new(inner), Box::new(value), open.to(close)));
                }
                let close = self.expect_close(TokenKind::RBracket, open)?;
                Ok(Type::List(Box::new(inner), open.to(close)))
            }
            _ => self.expected("a type"),
        }
    }

    fn ty_with_help(&mut self, help: &str, names: bool) -> PResult<Type> {
        if self.at_type() {
            return self.ty_in(names);
        }
        let diag = self
            .expected_diag("a type")
            .with_note(format!("help: {help}"));
        self.report(diag);
        Err(())
    }

    // ---- Statements ----

    fn block(&mut self) -> PResult<Block> {
        let open = self.expect(TokenKind::LBrace)?;
        self.skip_newlines();
        let mut stmts = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            match self.stmt() {
                Ok(stmt) => {
                    stmts.push(stmt);
                    if self.expect_line_end("statement").is_err() {
                        self.recover_line();
                    }
                }
                Err(()) => self.recover_line(),
            }
            self.skip_newlines();
        }
        let close = self.expect_close(TokenKind::RBrace, open)?;
        Ok(Block {
            stmts,
            span: open.to(close),
        })
    }

    fn stmt(&mut self) -> PResult<Stmt> {
        let start = self.span();
        let kind = match self.peek() {
            TokenKind::Var => StmtKind::Var(self.binding()?),
            TokenKind::Const => StmtKind::Const(self.binding()?),
            TokenKind::If => self.if_stmt()?,
            TokenKind::For => self.for_stmt()?,
            TokenKind::Match => self.match_stmt()?,
            TokenKind::LBrace => StmtKind::Block(self.block()?),
            TokenKind::Return => {
                self.bump();
                if self.at_line_end() {
                    StmtKind::Return(None)
                } else {
                    StmtKind::Return(Some(self.expr()?))
                }
            }
            TokenKind::Break => {
                self.bump();
                StmtKind::Break
            }
            TokenKind::Assert => {
                self.bump();
                StmtKind::Assert(self.expr()?)
            }
            TokenKind::Fail => {
                self.bump();
                StmtKind::Fail(self.expr()?)
            }
            TokenKind::Continue => {
                self.bump();
                StmtKind::Continue
            }
            TokenKind::Defer => {
                self.bump();
                if self.at(&TokenKind::LBrace) {
                    StmtKind::Defer(self.block()?)
                } else {
                    let start = self.span();
                    let kind = self.deferred_stmt()?;
                    let span = start.to(self.prev_span());
                    StmtKind::Defer(Block {
                        stmts: vec![Stmt { kind, span }],
                        span,
                    })
                }
            }
            TokenKind::Else => {
                self.report(
                    Diagnostic::error("`else` must be on the same line as the `}` before it")
                        .with_label(Label::primary(self.span(), ""))
                        .with_note("help: write `} else {`"),
                );
                return Err(());
            }
            kind @ (TokenKind::Sig
            | TokenKind::Enum
            | TokenKind::Func
            | TokenKind::Opaque
            | TokenKind::Extern
            | TokenKind::Test) => {
                let message = format!(
                    "`{}` declarations are only allowed at the top level",
                    kind.text()
                );
                self.report(Diagnostic::error(message).with_label(Label::primary(self.span(), "")));
                return Err(());
            }
            _ => self.simple_stmt()?,
        };
        Ok(Stmt {
            kind,
            span: start.to(self.prev_span()),
        })
    }

    /// The one-statement form of `defer`: an assignment, transfer or call.
    /// Anything bigger goes in a block, so where it ends is plain to see.
    fn deferred_stmt(&mut self) -> PResult<StmtKind> {
        if self.at_line_end() {
            self.report(
                Diagnostic::error("expected what to defer")
                    .with_label(Label::primary(self.span(), "after `defer`"))
                    .with_note("help: `defer` takes one assignment, `<<` or call, or a block"),
            );
            return Err(());
        }
        let kind = self.peek().clone();
        let diag = match kind {
            TokenKind::Return | TokenKind::Break | TokenKind::Continue => {
                Diagnostic::error(format!("`{}` can't be deferred", kind.text()))
                    .with_label(Label::primary(self.span(), ""))
                    .with_note("deferred code runs as its block exits, so it can't jump anywhere else")
            }
            TokenKind::Var
            | TokenKind::Const
            | TokenKind::If
            | TokenKind::For
            | TokenKind::Match
            | TokenKind::Assert
            | TokenKind::Fail
            | TokenKind::Defer => Diagnostic::error(format!("`defer {}` needs a block", kind.text()))
                .with_label(Label::primary(self.span(), ""))
                .with_note("`defer` takes one assignment, `<<` or call on its own; anything else goes in a block")
                .with_note(format!("help: write `defer {{ {} ... }}`", kind.text())),
            _ => return self.simple_stmt(),
        };
        self.report(diag);
        Err(())
    }

    /// Assignment, transfer or call.
    fn simple_stmt(&mut self) -> PResult<StmtKind> {
        let target = self.expr()?;
        if let Some(op) = assign_op(self.peek()) {
            self.bump();
            self.check_place(&target, "assign to")?;
            let value = self.expr()?;
            return Ok(StmtKind::Assign { target, op, value });
        }
        if self.at(&TokenKind::Shl) {
            self.bump();
            self.check_place(&target, "transfer into")?;
            let value = self.expr()?;
            return Ok(StmtKind::Transfer { target, value });
        }
        // `get t` waits for a task, which is worth doing for its own sake.
        if !matches!(
            target.kind,
            ExprKind::Call { .. }
                | ExprKind::CallValue { .. }
                | ExprKind::Unary {
                    op: UnaryOp::Get,
                    ..
                }
        ) {
            let mut diag = Diagnostic::error("this expression does nothing on its own").with_label(
                Label::primary(target.span, "only calls can be used as statements"),
            );
            if let ExprKind::Binary {
                op: BinaryOp::Eq, ..
            } = target.kind
            {
                diag = diag.with_note("help: to assign, use `=` instead of `==`");
            }
            self.report(diag);
        }
        Ok(StmtKind::Expr(target))
    }

    fn check_place(&mut self, target: &Expr, action: &str) -> PResult<()> {
        if is_place(target) {
            return Ok(());
        }
        self.report(
            Diagnostic::error(format!("can't {action} this")).with_label(Label::primary(
                target.span,
                "not a variable, field or list element",
            )),
        );
        Err(())
    }

    fn if_stmt(&mut self) -> PResult<StmtKind> {
        self.bump();
        let mut branches = vec![(self.head_expr()?, self.block()?)];
        let mut else_block = None;
        while self.eat(&TokenKind::Else) {
            if self.eat(&TokenKind::If) {
                branches.push((self.head_expr()?, self.block()?));
            } else {
                else_block = Some(self.block()?);
                break;
            }
        }
        Ok(StmtKind::If {
            branches,
            else_block,
        })
    }

    /// The expression before an `if` / `for` block. If it fails to parse,
    /// still parse the block that follows so errors inside it are reported.
    fn head_expr(&mut self) -> PResult<Expr> {
        let expr = self.expr();
        if expr.is_err() {
            while !matches!(
                self.peek(),
                TokenKind::LBrace | TokenKind::Newline | TokenKind::Eof
            ) {
                self.bump();
            }
            if self.at(&TokenKind::LBrace) {
                let _ = self.block();
            }
        }
        expr
    }

    fn for_stmt(&mut self) -> PResult<StmtKind> {
        self.bump();
        let head = if self.at(&TokenKind::LBrace) {
            ForHead::Forever
        } else if matches!(self.peek(), TokenKind::Ident(_))
            && matches!(self.nth(1), TokenKind::In | TokenKind::Comma)
        {
            let first = self.ident("a loop variable")?;
            let second = if self.eat(&TokenKind::Comma) {
                Some(self.ident("a loop variable")?)
            } else {
                None
            };
            self.expect(TokenKind::In)?;
            let start = self.head_expr()?;
            if self.eat(&TokenKind::DotDot) {
                let end = self.head_expr()?;
                if let Some(item) = second {
                    self.report(
                        Diagnostic::error("a range loop has one variable")
                            .with_label(Label::primary(item.span, ""))
                            .with_note(format!("help: write `for {} in ...`", first.name)),
                    );
                    return Err(());
                }
                ForHead::Range {
                    var: first,
                    start,
                    end,
                }
            } else {
                match second {
                    Some(item) => ForHead::Each {
                        index: Some(first),
                        item,
                        list: start,
                    },
                    None => ForHead::Each {
                        index: None,
                        item: first,
                        list: start,
                    },
                }
            }
        } else {
            ForHead::While(self.head_expr()?)
        };
        let body = self.block()?;
        Ok(StmtKind::For { head, body })
    }

    fn match_stmt(&mut self) -> PResult<StmtKind> {
        self.bump();
        let value = self.expr()?;
        let open = self.expect(TokenKind::LBrace)?;
        self.skip_newlines();
        let mut arms = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            match self.match_arm() {
                Ok(arm) => {
                    arms.push(arm);
                    if self.expect_line_end("match arm").is_err() {
                        self.recover_line();
                    }
                }
                Err(()) => self.recover_line(),
            }
            self.skip_newlines();
        }
        self.expect_close(TokenKind::RBrace, open)?;
        Ok(StmtKind::Match { value, arms })
    }

    fn match_arm(&mut self) -> PResult<MatchArm> {
        let start = self.span();
        let pattern = if matches!(self.peek(), TokenKind::Ident(name) if name == "_")
            && self.nth(1) == &TokenKind::LBrace
        {
            Pattern::Wildcard(self.bump().span)
        } else if matches!(self.peek(), TokenKind::Ident(_) | TokenKind::ColonColon)
            && self.binds_member()
        {
            // `door d {`: a union member and a name for it.
            let member = self.path("a member")?;
            let name = self.ident("a name")?;
            Pattern::Bind { member, name }
        } else {
            let mut values = vec![self.expr()?];
            while self.eat(&TokenKind::Comma) {
                values.push(self.expr()?);
            }
            Pattern::Values(values)
        };
        let body = self.block()?;
        let span = start.to(body.span);
        Ok(MatchArm {
            pattern,
            body,
            span,
        })
    }

    // ---- Expressions ----

    fn expr(&mut self) -> PResult<Expr> {
        self.expr_bp(0)
    }

    /// Whether a match arm here is `member name {`: a name, maybe
    /// qualified, then another name, then the block.
    fn binds_member(&self) -> bool {
        let mut i = 0;
        if self.nth(i) == &TokenKind::ColonColon {
            i += 1;
        }
        if !matches!(self.nth(i), TokenKind::Ident(_)) {
            return false;
        }
        i += 1;
        if self.nth(i) == &TokenKind::ColonColon {
            i += 2;
        }
        matches!(self.nth(i), TokenKind::Ident(_)) && self.nth(i + 1) == &TokenKind::LBrace
    }

    fn expr_bp(&mut self, min_bp: u8) -> PResult<Expr> {
        let mut lhs = self.unary()?;
        let mut prev_comparison: Option<Span> = None;
        // `v is door`, `v is door d`: binds as a comparison does.
        if self.at(&TokenKind::Is) && min_bp <= 3 {
            self.bump();
            let member = self.path("a union member")?;
            let name = match self.peek() {
                TokenKind::Ident(_) => Some(self.ident("a name")?),
                _ => None,
            };
            let span = lhs.span.to(self.prev_span());
            lhs = Expr {
                kind: ExprKind::Is {
                    value: Box::new(lhs),
                    member,
                    name,
                },
                span,
            };
            prev_comparison = Some(span);
        }
        while let Some((op, bp)) = binary_op(self.peek()) {
            if bp < min_bp {
                break;
            }
            let op_span = self.bump().span;
            if op.is_comparison() {
                if let Some(prev) = prev_comparison {
                    self.report(
                        Diagnostic::error("comparison operators can't be chained")
                            .with_label(Label::primary(op_span, ""))
                            .with_label(Label::secondary(prev, ""))
                            .with_note("help: split it with `&&`: `a < b && b < c`"),
                    );
                    return Err(());
                }
                prev_comparison = Some(op_span);
            } else {
                prev_comparison = None;
            }
            let rhs = self.expr_bp(bp + 1)?;
            let span = lhs.span.to(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> PResult<Expr> {
        let op = match self.peek() {
            TokenKind::Minus => UnaryOp::Neg,
            TokenKind::Bang => UnaryOp::Not,
            TokenKind::Hash => UnaryOp::Len,
            TokenKind::Ready => UnaryOp::Ready,
            TokenKind::Get => UnaryOp::Get,
            _ => return self.postfix(),
        };
        let start = self.bump().span;
        let operand = self.unary()?;
        let span = start.to(operand.span);
        Ok(Expr {
            kind: ExprKind::Unary {
                op,
                operand: Box::new(operand),
            },
            span,
        })
    }

    fn postfix(&mut self) -> PResult<Expr> {
        let mut expr = self.primary()?;
        loop {
            match self.peek() {
                TokenKind::LParen => expr = self.call(expr)?,
                TokenKind::Dot => {
                    self.bump();
                    let name = self.ident("a field name")?;
                    let span = expr.span.to(name.span);
                    expr = Expr {
                        kind: ExprKind::Field {
                            base: Box::new(expr),
                            name,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    let open = self.bump().span;
                    let index = self.expr()?;
                    let end = if self.eat(&TokenKind::DotDot) {
                        Some(self.expr()?)
                    } else {
                        None
                    };
                    let close = self.expect_close(TokenKind::RBracket, open)?;
                    let span = expr.span.to(close);
                    let base = Box::new(expr);
                    let kind = match end {
                        Some(end) => ExprKind::Slice {
                            base,
                            start: Box::new(index),
                            end: Box::new(end),
                        },
                        None => ExprKind::Index {
                            base,
                            index: Box::new(index),
                        },
                    };
                    expr = Expr { kind, span };
                }
                _ => return Ok(expr),
            }
        }
    }

    fn call(&mut self, callee: Expr) -> PResult<Expr> {
        let start = callee.span;
        let open = self.bump().span;
        let mut args = Vec::new();
        while !self.at(&TokenKind::RParen) {
            let name =
                if matches!(self.peek(), TokenKind::Ident(_)) && self.nth(1) == &TokenKind::Colon {
                    let name = self.ident("an argument name")?;
                    self.bump();
                    Some(name)
                } else {
                    None
                };
            let value = self.expr()?;
            args.push(Arg { name, value });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let close = self.expect_close(TokenKind::RParen, open)?;
        let kind = match callee.kind {
            ExprKind::Name(name) => ExprKind::Call {
                callee: Ident {
                    name,
                    span: callee.span,
                },
                args,
            },
            // A function value in a field, a list, ... (tl has no methods:
            // the checker explains if the callee isn't a function value).
            _ => ExprKind::CallValue {
                callee: Box::new(callee),
                args,
            },
        };
        Ok(Expr {
            span: start.to(close),
            kind,
        })
    }

    /// `[a, b]`, `[k: v, ...]`, or `[:]`: a `:` after the first element
    /// makes it a map.
    fn list_or_map(&mut self, open: Span) -> PResult<Expr> {
        self.bump();
        if self.at(&TokenKind::Colon) && self.nth(1) == &TokenKind::RBracket {
            self.bump();
            let close = self.bump().span;
            return Ok(Expr {
                kind: ExprKind::Map(Vec::new()),
                span: open.to(close),
            });
        }
        let mut items = Vec::new();
        let mut entries = Vec::new();
        let mut is_map = None;
        while !self.at(&TokenKind::RBracket) {
            let item = self.expr()?;
            let entry = self.eat(&TokenKind::Colon);
            match is_map {
                None => is_map = Some(entry),
                Some(was) if was != entry => {
                    let what = if was { "`key: value`" } else { "a value" };
                    self.report(
                        Diagnostic::error(
                            "a literal can't mix list items and `key: value` map entries",
                        )
                        .with_label(Label::primary(
                            item.span,
                            format!("expected {what}, like the first"),
                        )),
                    );
                    return Err(());
                }
                Some(_) => {}
            }
            if entry {
                let value = self.expr()?;
                entries.push((item, value));
            } else {
                items.push(item);
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let close = self.expect_close(TokenKind::RBracket, open)?;
        let kind = if is_map == Some(true) {
            ExprKind::Map(entries)
        } else {
            ExprKind::List(items)
        };
        Ok(Expr {
            kind,
            span: open.to(close),
        })
    }

    fn primary(&mut self) -> PResult<Expr> {
        let span = self.span();
        let kind = match self.peek().clone() {
            TokenKind::Int(value) => ExprKind::Int(value),
            TokenKind::Float(value) => ExprKind::Float(value),
            TokenKind::Str(value) => ExprKind::Str(value),
            TokenKind::True => ExprKind::Bool(true),
            TokenKind::False => ExprKind::Bool(false),
            TokenKind::Ident(name) if name == "_" => {
                self.report(
                    Diagnostic::error("`_` can't be used as a value")
                        .with_label(Label::primary(span, ""))
                        .with_note("`_` is only for discarding a loop variable or as the default match arm"),
                );
                return Err(());
            }
            TokenKind::Ident(_) | TokenKind::ColonColon => {
                let path = self.path("a name")?;
                return Ok(Expr {
                    kind: ExprKind::Name(path.name),
                    span: path.span,
                });
            }
            TokenKind::LParen => {
                self.bump();
                let inner = self.expr()?;
                let close = self.expect_close(TokenKind::RParen, span)?;
                return Ok(Expr {
                    kind: inner.kind,
                    span: span.to(close),
                });
            }
            TokenKind::LBracket => return self.list_or_map(span),
            _ => return self.expected("an expression"),
        };
        self.bump();
        Ok(Expr { kind, span })
    }
}
