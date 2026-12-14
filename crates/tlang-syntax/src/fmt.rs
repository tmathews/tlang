//! `tlang fmt`: rewrites the whitespace of a file, nothing else.
//!
//! Line breaks, parentheses and literal spellings stay as written. Each line
//! is reindented (tabs indent, spaces align, `docs/syntax.md` §2) and the
//! spaces inside it are normalized:
//!
//! - A line inside a block gets one tab per level. A `(` or `[` ending its
//!   line opens a level too; its elements go one per line.
//! - Any other continued line lines up with spaces: under the first element
//!   after an open `(` / `[`, or under the expression its statement starts
//!   (after `return`, `if`, `=` ...).
//! - Sig field types line up in a column, as do the `{` of one-line match
//!   arms and trailing comments on consecutive lines. A blank line starts a
//!   new column.
//! - Runs of blank lines become one; none after `{` or before `}`.
//!
//! The parser only supplies what tokens can't say: which `[` starts a type
//! and which identifiers are sig fields, and which `{` start match arms. The output must lex to the same
//! tokens and comments as the input, or the file is left alone.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::lexer::{self, FENCE};
use crate::token::{Token, TokenKind};
use crate::{Diagnostic, FileId, SourceMap, Span, parser};

/// Format one source file. Files with syntax errors aren't formatted;
/// their diagnostics come back instead.
pub fn format(file: FileId, sources: &SourceMap) -> Result<String, Vec<Diagnostic>> {
    let src = sources.text(file);
    let mut diags = Vec::new();
    let (tokens, comments) = lexer::lex_with_comments(file, src, &mut diags);
    let ast = parser::parse_tokens(file, tokens.clone(), &mut diags);
    if !diags.is_empty() {
        return Err(diags);
    }
    let out = Printer::new(src, &tokens, &comments, &ast).print();

    let mut check = SourceMap::default();
    let id = check.add(sources.path(file), out.clone());
    let (out_tokens, out_comments) = lexer::lex_with_comments(id, &out, &mut diags);
    // The output always ends its last line; the input may not.
    let kinds = |tokens: &[Token]| {
        let mut kinds: Vec<TokenKind> = tokens.iter().map(|t| t.kind.clone()).collect();
        if kinds.len() >= 2 && kinds[kinds.len() - 2] == TokenKind::Newline {
            kinds.remove(kinds.len() - 2);
        }
        kinds
    };
    let same_tokens = kinds(&tokens) == kinds(&out_tokens);
    let same_comments = comments.len() == out_comments.len()
        && comments.iter().zip(&out_comments).all(|(a, b)| {
            src[a.start as usize..a.end as usize] == out[b.start as usize..b.end as usize]
        });
    if !diags.is_empty() || !same_tokens || !same_comments {
        return Err(vec![
            Diagnostic::error(format!(
                "formatting {} would change it; left unchanged",
                sources.path(file).display()
            ))
            .with_note("this is a bug in `tlang fmt`"),
        ]);
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Indent {
    tabs: usize,
    spaces: usize,
}

impl Indent {
    fn deeper(self) -> Indent {
        Indent {
            tabs: self.tabs + 1,
            ..self
        }
    }
}

/// An open `{`, `(` or `[` (or the file itself).
struct Group {
    /// Index of the opening token.
    opener: Option<usize>,
    /// Where the closer goes when it starts a line.
    base: Indent,
    /// Where a statement or element starts.
    inner: Indent,
    /// Start of the current statement or element.
    stmt_start: Indent,
    /// Where the current statement's continued lines line up.
    stmt_anchor: Indent,
    /// `(` or `[`: a `,` ends an element.
    list: bool,
}

impl Group {
    fn new(opener: Option<usize>, base: Indent, inner: Indent, list: bool) -> Group {
        Group {
            opener,
            base,
            inner,
            stmt_start: inner,
            stmt_anchor: inner,
            list,
        }
    }
}

#[derive(Clone, Copy)]
enum Piece {
    /// Index into `Printer::tokens`.
    Token(usize),
    Comment(Span),
}

struct Line {
    pieces: Vec<Piece>,
    blank_before: bool,
}

struct OutLine {
    indent: Indent,
    code: String,
    comment: Option<String>,
    blank_before: bool,
    /// A one-line match arm's column, and where its `{` is in `code`.
    arm: Option<(usize, usize)>,
}

struct Printer<'a> {
    src: &'a str,
    /// Tokens without `Newline` and `Eof`.
    tokens: Vec<&'a Token>,
    /// Whether the lexer ended a statement before each token.
    newline_before: Vec<bool>,
    comments: &'a [Span],
    line_starts: Vec<u32>,
    /// Start of every type, so a `[` there isn't taken for indexing.
    type_starts: HashSet<u32>,
    /// Sig field name start → width of the longest name in its column.
    field_widths: HashMap<u32, usize>,
    /// One-line match arm `{` start → its column, numbered from 1.
    arm_columns: HashMap<u32, usize>,
    columns: usize,
}

impl<'a> Printer<'a> {
    fn new(src: &'a str, all: &'a [Token], comments: &'a [Span], ast: &File) -> Printer<'a> {
        let mut tokens = Vec::new();
        let mut newline_before = Vec::new();
        let mut newline = false;
        for token in all {
            match token.kind {
                TokenKind::Newline => newline = true,
                TokenKind::Eof => {}
                _ => {
                    tokens.push(token);
                    newline_before.push(newline);
                    newline = false;
                }
            }
        }
        let line_starts = std::iter::once(0)
            .chain(src.match_indices('\n').map(|(i, _)| i as u32 + 1))
            .collect();
        let mut printer = Printer {
            src,
            tokens,
            newline_before,
            comments,
            line_starts,
            type_starts: HashSet::new(),
            field_widths: HashMap::new(),
            arm_columns: HashMap::new(),
            columns: 0,
        };
        for item in &ast.items {
            printer.scan_item(item);
        }
        printer
    }

    fn line_of(&self, offset: u32) -> usize {
        self.line_starts.partition_point(|&s| s <= offset) - 1
    }

    fn text(&self, span: Span) -> &'a str {
        &self.src[span.start as usize..span.end as usize]
    }

    /// Whether a line strictly between source lines `a` and `b` is blank.
    fn blank_between(&self, a: usize, b: usize) -> bool {
        (a + 1..b).any(|line| {
            let start = self.line_starts[line] as usize;
            let end = self
                .line_starts
                .get(line + 1)
                .map_or(self.src.len(), |&s| s as usize);
            self.src[start..end].trim().is_empty()
        })
    }

    // ---- What the tree knows ----

    fn scan_item(&mut self, item: &Item) {
        match item {
            Item::Sig(sig) => self.scan_sig(sig),
            Item::Extern(ext) => self.scan_func_sig(&ext.sig),
            Item::Func(func) => {
                self.scan_func_sig(&func.sig);
                self.scan_block(&func.body);
            }
            Item::Const(binding) => self.scan_binding(binding),
            Item::Test(test) => self.scan_block(&test.body),
            Item::Enum(_) | Item::Union(_) | Item::Opaque(_) => {}
        }
    }

    /// Field names in one column: consecutive fields, past comment lines,
    /// up to a blank line or an embed.
    fn scan_sig(&mut self, sig: &SigDecl) {
        let mut column: Vec<&Ident> = Vec::new();
        let mut last_line = 0;
        for member in &sig.members {
            match member {
                SigMember::Field(field) => {
                    self.scan_type(&field.ty);
                    let line = self.line_of(field.span.start);
                    if !column.is_empty() && self.blank_between(last_line, line) {
                        self.end_column(&mut column);
                    }
                    column.push(&field.name);
                    last_line = self.line_of(field.span.end);
                }
                SigMember::Embed { .. } => self.end_column(&mut column),
            }
        }
        self.end_column(&mut column);
    }

    fn end_column(&mut self, column: &mut Vec<&Ident>) {
        let width = column
            .iter()
            .map(|name| name.name.chars().count())
            .max()
            .unwrap_or(0);
        for name in column.drain(..) {
            self.field_widths.insert(name.span.start, width);
        }
    }

    fn scan_func_sig(&mut self, sig: &FuncSig) {
        for param in &sig.params {
            self.scan_type(&param.ty);
        }
        if let Some(ret) = &sig.ret {
            self.scan_type(ret);
        }
    }

    fn scan_binding(&mut self, binding: &Binding) {
        if let Some(ty) = &binding.ty {
            self.scan_type(ty);
        }
    }

    fn scan_type(&mut self, ty: &Type) {
        self.type_starts.insert(ty.span().start);
        match ty {
            Type::List(inner, _) => self.scan_type(inner),
            Type::Map(key, value, _) => {
                self.scan_type(key);
                self.scan_type(value);
            }
            Type::Func(params, ret, _) => {
                for param in params {
                    self.scan_type(param);
                }
                if let Some(ret) = ret {
                    self.scan_type(ret);
                }
            }
            Type::Task(Some(inner), _) => self.scan_type(inner),
            Type::Named(_) | Type::Bound(..) | Type::Task(None, _) => {}
        }
    }

    fn scan_block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Var(binding) | StmtKind::Const(binding) => self.scan_binding(binding),
                StmtKind::If {
                    branches,
                    else_block,
                } => {
                    for (_, body) in branches {
                        self.scan_block(body);
                    }
                    if let Some(body) = else_block {
                        self.scan_block(body);
                    }
                }
                StmtKind::For { body, .. } | StmtKind::Block(body) | StmtKind::Defer(body) => {
                    self.scan_block(body)
                }
                StmtKind::Match { arms, .. } => self.scan_arms(arms),
                _ => {}
            }
        }
    }

    /// One-line arms in a column: consecutive, past comment lines, up to a
    /// blank line or an arm over several lines.
    fn scan_arms(&mut self, arms: &[MatchArm]) {
        let mut last_line = None;
        for arm in arms {
            self.scan_block(&arm.body);
            let line = self.line_of(arm.span.start);
            if line != self.line_of(arm.span.end) {
                last_line = None;
                continue;
            }
            if last_line.is_none_or(|last| self.blank_between(last, line)) {
                self.columns += 1;
            }
            self.arm_columns.insert(arm.body.span.start, self.columns);
            last_line = Some(line);
        }
    }

    // ---- Layout ----

    /// Source lines, each holding what starts on it. A `"""` block's
    /// line holds what follows its closing fence too.
    fn lines(&self) -> Vec<Line> {
        let mut pieces: Vec<(u32, u32, Piece)> = self
            .tokens
            .iter()
            .enumerate()
            .map(|(i, t)| (t.span.start, t.span.end, Piece::Token(i)))
            .chain(
                self.comments
                    .iter()
                    .map(|&c| (c.start, c.end, Piece::Comment(c))),
            )
            .collect();
        pieces.sort_by_key(|p| p.0);

        let mut lines: Vec<Line> = Vec::new();
        let mut last_line = None;
        for (start, end, piece) in pieces {
            let line = self.line_of(start);
            match last_line {
                Some(last) if line <= last => lines.last_mut().unwrap().pieces.push(piece),
                _ => lines.push(Line {
                    pieces: vec![piece],
                    blank_before: last_line.is_some_and(|last| line > last + 1),
                }),
            }
            last_line = Some(self.line_of(end.max(start + 1) - 1).max(line));
        }
        lines
    }

    fn print(&self) -> String {
        let mut groups = vec![Group::new(
            None,
            Indent::default(),
            Indent::default(),
            false,
        )];
        let mut out: Vec<OutLine> = Vec::new();
        let mut comments: Vec<(String, bool)> = Vec::new();

        for line in self.lines() {
            let first = match line.pieces[0] {
                Piece::Token(i) => i,
                Piece::Comment(span) => {
                    comments.push((self.text(span).to_string(), line.blank_before));
                    continue;
                }
            };
            let closes = matches!(
                self.tokens[first].kind,
                TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket
            );
            let group = groups.last_mut().unwrap();
            let starts = !closes && self.starts_element(group, first);
            let indent = if closes {
                group.base
            } else if starts {
                group.inner
            } else {
                group.stmt_anchor
            };
            let comment_indent = if closes { group.inner } else { indent };
            for (text, blank_before) in comments.drain(..) {
                out.push(OutLine {
                    indent: comment_indent,
                    code: String::new(),
                    comment: Some(text),
                    blank_before,
                    arm: None,
                });
            }
            if starts {
                group.stmt_start = indent;
                group.stmt_anchor = indent;
            }
            out.push(self.print_line(&line, indent, starts || closes, &mut groups));
            out.last_mut().unwrap().blank_before = line.blank_before;
        }
        let indent = groups.last().unwrap().inner;
        for (text, blank_before) in comments {
            out.push(OutLine {
                indent,
                code: String::new(),
                comment: Some(text),
                blank_before,
                arm: None,
            });
        }
        align_arms(&mut out, self.columns);
        align_comments(&mut out);
        join(&out)
    }

    /// Whether a line starting at token `i` starts a statement or element,
    /// rather than continuing one.
    fn starts_element(&self, group: &Group, i: usize) -> bool {
        i == 0
            || self.newline_before[i]
            || group.opener == Some(i - 1)
            || group.list && self.tokens[i - 1].kind == TokenKind::Comma
    }

    /// One line's code and trailing comment. `heads`: the line starts a
    /// statement (or carries on one after a `}`), so the keywords and `=`
    /// on it say where continued lines line up.
    fn print_line(
        &self,
        line: &Line,
        indent: Indent,
        heads: bool,
        groups: &mut Vec<Group>,
    ) -> OutLine {
        let mut code = String::new();
        let mut comment = None;
        let mut arm = None;
        let mut tabs = indent.tabs;
        let mut col = indent.spaces;
        let mut prev: Option<usize> = None;
        let mut depth = 0usize;
        let mut anchor_next = false;
        let mut saw_for = false;

        let last_token = line
            .pieces
            .iter()
            .rev()
            .find_map(|p| match p {
                Piece::Token(i) => Some(*i),
                Piece::Comment(_) => None,
            })
            .unwrap();

        for piece in &line.pieces {
            let i = match *piece {
                Piece::Token(i) => i,
                Piece::Comment(span) => {
                    comment = Some(self.text(span).to_string());
                    continue;
                }
            };
            let token = self.tokens[i];
            if let Some(p) = prev {
                let spaces = self.space_between(p, i);
                code.extend(std::iter::repeat_n(' ', spaces));
                col += spaces;
            }
            if let Some(&column) = self.arm_columns.get(&token.span.start) {
                arm = Some((column, code.len()));
            }
            if anchor_next {
                anchor_next = false;
                groups.last_mut().unwrap().stmt_anchor = Indent { tabs, spaces: col };
            }

            match &token.kind {
                TokenKind::Str(value) if self.text(token.span).starts_with(FENCE) => {
                    let fence = Indent {
                        tabs: tabs + 1,
                        spaces: indent.spaces,
                    };
                    let fence_text = "\t".repeat(fence.tabs) + &" ".repeat(fence.spaces);
                    code.push_str(FENCE);
                    for text in value.split('\n').filter(|_| !value.is_empty()) {
                        code.push('\n');
                        if !text.is_empty() {
                            code.push_str(&fence_text);
                            code.push_str(text);
                        }
                    }
                    code.push('\n');
                    code.push_str(&fence_text);
                    code.push_str(FENCE);
                    tabs = fence.tabs;
                    col = fence.spaces + FENCE.len();
                }
                _ => {
                    let text = self.text(token.span);
                    code.push_str(text);
                    col += text.chars().count();
                }
            }

            let group = groups.last().unwrap();
            match token.kind {
                TokenKind::LBrace => {
                    let base = group.stmt_start;
                    groups.push(Group::new(Some(i), base, base.deeper(), false));
                    depth += 1;
                }
                TokenKind::LParen | TokenKind::LBracket => {
                    let base = group.stmt_start;
                    let inner = if i == last_token {
                        base.deeper()
                    } else {
                        Indent { tabs, spaces: col }
                    };
                    groups.push(Group::new(Some(i), base, inner, true));
                    depth += 1;
                }
                TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket => {
                    if groups.len() > 1 {
                        groups.pop();
                    }
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }

            if heads && depth == 0 {
                let head = match token.kind {
                    TokenKind::For => {
                        saw_for = true;
                        true
                    }
                    TokenKind::In => saw_for,
                    TokenKind::Return
                    | TokenKind::If
                    | TokenKind::Else
                    | TokenKind::Match
                    | TokenKind::Assert
                    | TokenKind::Fail
                    | TokenKind::Defer
                    | TokenKind::Eq
                    | TokenKind::PlusEq
                    | TokenKind::MinusEq
                    | TokenKind::StarEq
                    | TokenKind::SlashEq
                    | TokenKind::PercentEq
                    | TokenKind::Shl => true,
                    _ => false,
                };
                anchor_next |= head;
            }
            prev = Some(i);
        }

        // `x =` ending the line: the value on the next line goes one deeper.
        if anchor_next {
            let group = groups.last_mut().unwrap();
            group.stmt_anchor = group.stmt_start.deeper();
        }
        OutLine {
            indent,
            code,
            comment,
            blank_before: false,
            arm,
        }
    }

    /// Spaces between tokens `p` and `t` on one line: 0 or 1, or a sig
    /// field name's padding up to its column.
    fn space_between(&self, p: usize, t: usize) -> usize {
        use TokenKind::*;
        let (prev, token) = (self.tokens[p], self.tokens[t]);
        if let Some(width) = self.field_widths.get(&prev.span.start) {
            return width - self.text(prev.span).chars().count() + 1;
        }
        let ends_operand = |i: usize| {
            matches!(
                self.tokens[i].kind,
                Ident(_) | Int(_) | Float(_) | Str(_) | True | False | RParen | RBracket
            )
        };
        let unary = match prev.kind {
            Bang | Hash => true,
            Minus => p == 0 || !ends_operand(p - 1),
            _ => false,
        };
        let none = unary
            || matches!(prev.kind, LParen | LBracket | Dot | DotDot | ColonColon)
            || matches!(token.kind, RParen | RBracket | Comma | Dot | Colon)
            // A range's `..` hugs its start; an embed's follows a space.
            || token.kind == DotDot && ends_operand(p)
            || token.kind == ColonColon && matches!(prev.kind, Ident(_))
            || token.kind == LParen && matches!(prev.kind, Ident(_) | RParen | RBracket | Func)
            || token.kind == LBracket
                && ends_operand(p)
                && !self.type_starts.contains(&token.span.start)
            || token.kind == RBrace && prev.kind == LBrace;
        usize::from(!none)
    }
}

/// Pad before each one-line match arm's `{` so a column's line up.
fn align_arms(out: &mut [OutLine], columns: usize) {
    let mut widths = vec![0; columns + 1];
    for line in out.iter() {
        if let Some((column, at)) = line.arm {
            widths[column] = widths[column].max(line.code[..at].chars().count());
        }
    }
    for line in out.iter_mut() {
        if let Some((column, at)) = line.arm {
            let pad = widths[column] - line.code[..at].chars().count();
            line.code.insert_str(at, &" ".repeat(pad));
        }
    }
}

/// Trailing comments on consecutive lines with the same tabs line up one
/// space past the longest code.
fn align_comments(out: &mut [OutLine]) {
    let aligns = |l: &OutLine| l.comment.is_some() && !l.code.is_empty() && !l.code.contains('\n');
    let width = |l: &OutLine| l.indent.spaces + l.code.chars().count();
    let mut start = 0;
    while start < out.len() {
        if !aligns(&out[start]) {
            start += 1;
            continue;
        }
        let tabs = out[start].indent.tabs;
        let mut end = start + 1;
        while end < out.len()
            && aligns(&out[end])
            && !out[end].blank_before
            && out[end].indent.tabs == tabs
        {
            end += 1;
        }
        let column = out[start..end].iter().map(width).max().unwrap();
        for line in &mut out[start..end] {
            let pad = column - width(line) + 1;
            line.code.extend(std::iter::repeat_n(' ', pad));
        }
        start = end;
    }
}

fn join(out: &[OutLine]) -> String {
    let mut text = String::new();
    let mut prev: Option<&OutLine> = None;
    for line in out {
        let after_open = prev.is_none_or(|p| p.code.trim_end().ends_with(['{', '(', '[']));
        let at_close = line.code.starts_with(['}', ')', ']']);
        if line.blank_before && !after_open && !at_close {
            text.push('\n');
        }
        text.extend(std::iter::repeat_n('\t', line.indent.tabs));
        text.extend(std::iter::repeat_n(' ', line.indent.spaces));
        text.push_str(&line.code);
        if let Some(comment) = &line.comment {
            if !line.code.is_empty() && !line.code.ends_with(' ') {
                text.push(' ');
            }
            text.push_str(comment);
        }
        text.push('\n');
        prev = Some(line);
    }
    text
}

/// Format the ```` ```tl ```` blocks of a Markdown file. A block that isn't
/// a whole file is formatted as a function body; one that's neither (a mix
/// of declarations and statements, `...` placeholders) stays as written.
pub fn format_markdown(text: &str) -> String {
    let mut out = String::new();
    let mut lines = text.split_inclusive('\n');
    while let Some(line) = lines.next() {
        out.push_str(line);
        if line.trim_end() != "```tl" {
            continue;
        }
        let mut block = String::new();
        let mut fence = None;
        for line in lines.by_ref() {
            if line.trim_end() == "```" {
                fence = Some(line);
                break;
            }
            block.push_str(line);
        }
        out.push_str(&format_snippet(&block).unwrap_or(block));
        out.extend(fence);
    }
    out
}

fn format_snippet(block: &str) -> Option<String> {
    let format_text = |text: String| {
        let mut sources = SourceMap::default();
        let file = sources.add("snippet.tl", text);
        format(file, &sources).ok()
    };
    if let Some(out) = format_text(block.to_string()) {
        return Some(out);
    }
    let mut wrapped = String::from("func snippet() {\n");
    for line in block.lines() {
        if !line.trim().is_empty() {
            wrapped.push('\t');
            wrapped.push_str(line);
        }
        wrapped.push('\n');
    }
    wrapped.push_str("}\n");
    let out = format_text(wrapped)?;
    let body = out
        .strip_prefix("func snippet() {\n")?
        .strip_suffix("}\n")?;
    let mut unwrapped = String::new();
    for line in body.split_inclusive('\n') {
        match line.strip_prefix('\t') {
            Some(line) => unwrapped.push_str(line),
            None if line == "\n" => unwrapped.push('\n'),
            None => return None,
        }
    }
    Some(unwrapped)
}
