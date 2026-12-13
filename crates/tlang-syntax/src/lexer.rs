//! Turns source text into tokens.
//!
//! Newlines are significant: they end statements. The lexer applies the
//! continuation rules from `docs/syntax.md` §2 so the parser never has to:
//! a newline is dropped inside `(` / `[`, after a token that continues the
//! line (a binary operator, `,` ...), and when it would repeat or lead.

use crate::token::{Token, TokenKind};
use crate::{Diagnostic, FileId, Label, Span};

pub fn lex(file: FileId, src: &str, diags: &mut Vec<Diagnostic>) -> Vec<Token> {
    lex_with_comments(file, src, diags).0
}

/// Tokens, and the span of every `//` comment, which the parser never sees.
pub fn lex_with_comments(
    file: FileId,
    src: &str,
    diags: &mut Vec<Diagnostic>,
) -> (Vec<Token>, Vec<Span>) {
    let mut lexer = Lexer {
        file,
        src,
        pos: 0,
        tokens: Vec::new(),
        comments: Vec::new(),
        brackets: Vec::new(),
        diags,
    };
    lexer.run();
    (lexer.tokens, lexer.comments)
}

struct Lexer<'a> {
    file: FileId,
    src: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    comments: Vec<Span>,
    /// Open `(`, `[` and `{`, innermost last.
    brackets: Vec<u8>,
    diags: &'a mut Vec<Diagnostic>,
}

/// Opens and closes a raw text block.
pub(crate) const FENCE: &str = r#"""""#;

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_digit_or_underscore(c: char) -> bool {
    c.is_ascii_digit() || c == '_'
}

impl Lexer<'_> {
    fn run(&mut self) {
        while let Some(c) = self.peek() {
            let start = self.pos;
            match c {
                ' ' | '\t' | '\r' => self.pos += 1,
                '\n' => {
                    self.pos += 1;
                    self.newline(start);
                }
                '/' if self.peek_at(1) == Some('/') => {
                    self.eat_while(|c| c != '\n');
                    let end = start + self.src[start..self.pos].trim_end().len();
                    self.comments
                        .push(Span::new(self.file, start as u32, end as u32));
                }
                '0'..='9' => self.number(),
                '"' if self.src[self.pos..].starts_with(FENCE) => self.raw_string(),
                '"' => self.string(),
                '`' => self.backtick(),
                c if c.is_ascii_alphabetic() || c == '_' => self.ident(),
                c => self.punct(c),
            }
        }
        // Point "found end of file" errors at the end of the last line with
        // content, not at the empty line after a trailing newline.
        let end = self.src.trim_end().len() as u32;
        self.tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(self.file, end, end),
        });
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.src[self.pos..].chars().nth(n)
    }

    fn eat_while(&mut self, f: impl Fn(char) -> bool) {
        while let Some(c) = self.peek().filter(|&c| f(c)) {
            self.pos += c.len_utf8();
        }
    }

    fn span(&self, start: usize) -> Span {
        Span::new(self.file, start as u32, self.pos as u32)
    }

    fn push(&mut self, kind: TokenKind, start: usize) {
        let span = self.span(start);
        self.tokens.push(Token { kind, span });
    }

    fn error(&mut self, span: Span, message: impl Into<String>, label: impl Into<String>) {
        self.diags
            .push(Diagnostic::error(message).with_label(Label::primary(span, label)));
    }

    fn newline(&mut self, start: usize) {
        let in_group = matches!(self.brackets.last(), Some(b'(' | b'['));
        let continues = match self.tokens.last() {
            None => true,
            Some(t) => t.kind == TokenKind::Newline || t.kind.continues_line(),
        };
        if !in_group && !continues {
            self.push(TokenKind::Newline, start);
        }
    }

    fn ident(&mut self) {
        let start = self.pos;
        self.eat_while(is_ident_char);
        let word = &self.src[start..self.pos];
        let kind = TokenKind::keyword(word).unwrap_or_else(|| TokenKind::Ident(word.to_string()));
        self.push(kind, start);
    }

    fn number(&mut self) {
        let start = self.pos;
        let radix = match (self.peek(), self.peek_at(1)) {
            (Some('0'), Some('x')) => 16,
            (Some('0'), Some('b')) => 2,
            _ => 10,
        };
        if radix != 10 {
            self.pos += 2;
            let digits = self.pos;
            self.eat_while(is_ident_char);
            let text: String = self.src[digits..self.pos]
                .chars()
                .filter(|&c| c != '_')
                .collect();
            let kind = match i64::from_str_radix(&text, radix) {
                Ok(value) => TokenKind::Int(value),
                Err(_) => {
                    let name = if radix == 16 { "hexadecimal" } else { "binary" };
                    self.error(self.span(start), format!("invalid {name} literal"), "");
                    TokenKind::Int(0)
                }
            };
            return self.push(kind, start);
        }

        self.eat_while(is_digit_or_underscore);
        let mut float = false;
        if self.peek() == Some('.') {
            match self.peek_at(1) {
                Some(c) if c.is_ascii_digit() => {
                    float = true;
                    self.pos += 1;
                    self.eat_while(is_digit_or_underscore);
                }
                // `0..10` is a range; `1.x` is a field access the checker rejects.
                Some(c) if c == '.' || is_ident_char(c) => {}
                _ => {
                    float = true;
                    self.pos += 1;
                    let fix = format!("write `{}0`", &self.src[start..self.pos]);
                    self.error(
                        self.span(start),
                        "float literals need digits after `.`",
                        fix,
                    );
                }
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            let sign = matches!(self.peek_at(1), Some('+' | '-')) as usize;
            if self.peek_at(1 + sign).is_some_and(|c| c.is_ascii_digit()) {
                float = true;
                self.pos += 1 + sign;
                self.eat_while(is_digit_or_underscore);
            }
        }

        let text: String = self.src[start..self.pos]
            .chars()
            .filter(|&c| c != '_')
            .collect();
        if self.peek().is_some_and(is_ident_char) {
            let suffix = self.pos;
            self.eat_while(is_ident_char);
            self.error(self.span(suffix), "invalid character in number literal", "");
        }

        let kind = if float {
            TokenKind::Float(text.parse().unwrap_or(0.0))
        } else {
            match text.parse() {
                Ok(value) => TokenKind::Int(value),
                Err(_) => {
                    self.error(
                        self.span(start),
                        "integer literal is too large",
                        format!("the largest int is {}", i64::MAX),
                    );
                    TokenKind::Int(0)
                }
            }
        };
        self.push(kind, start);
    }

    fn string(&mut self) {
        let start = self.pos;
        self.pos += 1;
        let mut value = String::new();
        loop {
            match self.peek() {
                None | Some('\n') => {
                    let span = Span::new(self.file, start as u32, start as u32 + 1);
                    self.diags.push(
                        Diagnostic::error("unterminated string")
                            .with_label(Label::primary(span, "this string is never closed"))
                            .with_note("strings can't span multiple lines"),
                    );
                    break;
                }
                Some('"') => {
                    self.pos += 1;
                    break;
                }
                Some('\\') => {
                    let escape_start = self.pos;
                    self.pos += 1;
                    match self.escape() {
                        Some(c) => value.push(c),
                        None => self.error(
                            self.span(escape_start),
                            "invalid escape sequence",
                            r#"valid escapes are \n \t \r \\ \" \0 \u{...}"#,
                        ),
                    }
                }
                Some(c) => {
                    value.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        self.push(TokenKind::Str(value), start);
    }

    /// A `"""` block: raw text on the lines between the opening `"""`
    /// and a line that holds only indentation and the closing `"""`. That
    /// indentation is removed from every line, so the text can be indented
    /// with the code around it. No escapes; the last newline isn't included.
    fn raw_string(&mut self) {
        let start = self.pos;
        self.pos += FENCE.len();
        self.eat_while(|c| c == ' ' || c == '\t' || c == '\r');
        if !matches!(self.peek(), None | Some('\n')) {
            let text = self.pos;
            self.eat_while(|c| c != '\n');
            self.diags.push(
                Diagnostic::error(r#"text after the opening `"""`"#)
                    .with_label(Label::primary(self.span(text), ""))
                    .with_note(r#"the text starts on the line after `"""`"#)
                    .with_note(r#"help: for one line, use "...""#),
            );
        }
        // Each line: where it starts, and its text without the line end.
        let mut lines: Vec<(usize, &str)> = Vec::new();
        let indent = loop {
            if self.peek().is_none() {
                let span = Span::new(self.file, start as u32, (start + FENCE.len()) as u32);
                self.diags.push(
                    Diagnostic::error("unterminated text block")
                        .with_label(Label::primary(span, "this block is never closed"))
                        .with_note(r#"close it with `"""` on a line of its own"#),
                );
                self.push(TokenKind::Str(String::new()), start);
                return;
            }
            self.pos += 1; // the newline
            let line_start = self.pos;
            let rest = &self.src[line_start..];
            let line = &rest[..rest.find('\n').unwrap_or(rest.len())];
            let trimmed = line.trim_start_matches([' ', '\t']);
            if trimmed.starts_with(FENCE) {
                let indent = &line[..line.len() - trimmed.len()];
                self.pos = line_start + indent.len() + FENCE.len();
                break indent;
            }
            lines.push((line_start, line.strip_suffix('\r').unwrap_or(line)));
            self.pos = line_start + line.len();
        };

        let mut value = String::new();
        for (i, (line_start, line)) in lines.iter().enumerate() {
            if i > 0 {
                value.push('\n');
            }
            match line.strip_prefix(indent) {
                Some(text) => value.push_str(text),
                None if line.trim().is_empty() => {}
                None => {
                    let shown = line.len() - line.trim_start_matches([' ', '\t']).len();
                    let span = Span::new(
                        self.file,
                        *line_start as u32,
                        (*line_start + shown.max(1).min(line.len())) as u32,
                    );
                    self.diags.push(
                        Diagnostic::error(r#"line is indented less than the closing `"""`"#)
                            .with_label(Label::primary(span, ""))
                            .with_note(r#"the closing `"""`'s indentation is removed from every line, so each line must start with it"#),
                    );
                    value.push_str(line.trim_start_matches([' ', '\t']));
                }
            }
        }
        self.push(TokenKind::Str(value), start);
    }

    /// Reads the escape after a `\`. Never consumes a newline, so a bad
    /// escape at the end of a line still reports the string as unterminated.
    fn escape(&mut self) -> Option<char> {
        let c = self.peek().filter(|&c| c != '\n')?;
        self.pos += c.len_utf8();
        Some(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '\\' => '\\',
            '"' => '"',
            '0' => '\0',
            'u' => {
                if self.peek() != Some('{') {
                    return None;
                }
                self.pos += 1;
                let digits = self.pos;
                self.eat_while(|c| c.is_ascii_hexdigit());
                let code = u32::from_str_radix(&self.src[digits..self.pos], 16).ok();
                if self.peek() != Some('}') {
                    return None;
                }
                self.pos += 1;
                char::from_u32(code?)?
            }
            _ => return None,
        })
    }

    fn backtick(&mut self) {
        let start = self.pos;
        self.pos += 1;
        self.eat_while(|c| c != '`' && c != '\n');
        let value = self.src[start + 1..self.pos].to_string();
        if self.peek() == Some('`') {
            self.pos += 1;
        }
        let span = self.span(start);
        self.diags.push(
            Diagnostic::error("tl doesn't use backticks")
                .with_label(Label::primary(span, ""))
                .with_note(r#"help: use double quotes: "...", or a `"""` block for raw text"#),
        );
        self.push(TokenKind::Str(value), start);
    }

    fn punct(&mut self, c: char) {
        use TokenKind::*;
        let start = self.pos;
        let (kind, len) = match (c, self.peek_at(1)) {
            ('.', Some('.')) => (DotDot, 2),
            ('.', Some(d)) if d.is_ascii_digit() => return self.leading_dot_float(),
            ('=', Some('=')) => (EqEq, 2),
            ('!', Some('=')) => (BangEq, 2),
            ('<', Some('=')) => (LtEq, 2),
            ('<', Some('<')) => (Shl, 2),
            ('>', Some('=')) => (GtEq, 2),
            ('&', Some('&')) => (AndAnd, 2),
            ('|', Some('|')) => (OrOr, 2),
            ('+', Some('=')) => (PlusEq, 2),
            ('-', Some('=')) => (MinusEq, 2),
            ('*', Some('=')) => (StarEq, 2),
            ('/', Some('=')) => (SlashEq, 2),
            ('%', Some('=')) => (PercentEq, 2),
            ('(', _) => (LParen, 1),
            (')', _) => (RParen, 1),
            ('[', _) => (LBracket, 1),
            (']', _) => (RBracket, 1),
            ('{', _) => (LBrace, 1),
            ('}', _) => (RBrace, 1),
            (',', _) => (Comma, 1),
            (':', Some(':')) => (ColonColon, 2),
            (':', _) => (Colon, 1),
            ('.', _) => (Dot, 1),
            ('+', _) => (Plus, 1),
            ('-', _) => (Minus, 1),
            ('*', _) => (Star, 1),
            ('/', _) => (Slash, 1),
            ('%', _) => (Percent, 1),
            ('!', _) => (Bang, 1),
            ('#', _) => (Hash, 1),
            ('=', _) => (Eq, 1),
            ('<', _) => (Lt, 1),
            ('>', _) => (Gt, 1),
            _ => {
                self.pos += c.len_utf8();
                let span = self.span(start);
                let message = if c == '&' || c == '|' {
                    "bitwise operators are not supported; use `&&` and `||` for logic".to_string()
                } else {
                    format!("unexpected character `{c}`")
                };
                return self.error(span, message, "");
            }
        };
        self.pos += len;
        self.track_bracket(&kind);
        self.push(kind, start);
    }

    /// `.5`: report it, then lex it as `0.5` so parsing can continue.
    fn leading_dot_float(&mut self) {
        let start = self.pos;
        self.pos += 1;
        self.eat_while(is_digit_or_underscore);
        let digits: String = self.src[start..self.pos]
            .chars()
            .filter(|&c| c != '_')
            .collect();
        let fix = format!("write `0{digits}`");
        self.error(
            self.span(start),
            "float literals need a digit before `.`",
            fix,
        );
        self.push(
            TokenKind::Float(format!("0{digits}").parse().unwrap_or(0.0)),
            start,
        );
    }

    fn track_bracket(&mut self, kind: &TokenKind) {
        match kind {
            TokenKind::LParen => self.brackets.push(b'('),
            TokenKind::LBracket => self.brackets.push(b'['),
            // `{` can't appear inside `(` or `[` in v1, so any still open
            // here were never closed. Dropping them restores newline handling
            // and keeps one missing `)` from swallowing the rest of the file.
            TokenKind::LBrace => {
                while matches!(self.brackets.last(), Some(b'(' | b'[')) {
                    self.brackets.pop();
                }
                self.brackets.push(b'{');
            }
            TokenKind::RParen if self.brackets.last() == Some(&b'(') => {
                self.brackets.pop();
            }
            TokenKind::RBracket if self.brackets.last() == Some(&b'[') => {
                self.brackets.pop();
            }
            TokenKind::RBrace => {
                while let Some(open) = self.brackets.pop() {
                    if open == b'{' {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SourceMap;
    use TokenKind::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        let mut sources = SourceMap::default();
        let file = sources.add("test.tl", src.to_string());
        let mut diags = Vec::new();
        let tokens = lex(file, src, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");
        tokens.into_iter().map(|t| t.kind).collect()
    }

    fn ident(name: &str) -> TokenKind {
        Ident(name.to_string())
    }

    #[test]
    fn newlines_collapse_and_never_lead() {
        assert_eq!(
            kinds("\n\na\n\n\nb\n"),
            [ident("a"), Newline, ident("b"), Newline, Eof]
        );
    }

    #[test]
    fn trailing_operator_continues_line() {
        assert_eq!(
            kinds("a &&\n  b\nc"),
            [ident("a"), AndAnd, ident("b"), Newline, ident("c"), Eof]
        );
    }

    #[test]
    fn comment_does_not_break_continuation() {
        assert_eq!(
            kinds("a + // more\n b"),
            [ident("a"), Plus, ident("b"), Eof]
        );
    }

    #[test]
    fn parens_and_brackets_suppress_newlines_but_braces_do_not() {
        assert_eq!(
            kinds("f(a\n, b)\n[1\n]\n{\n}"),
            [
                ident("f"),
                LParen,
                ident("a"),
                Comma,
                ident("b"),
                RParen,
                Newline,
                LBracket,
                Int(1),
                RBracket,
                Newline,
                LBrace,
                Newline,
                RBrace,
                Eof
            ]
        );
    }

    #[test]
    fn unclosed_paren_is_dropped_at_brace() {
        // The `(` is never closed; the newline after `{` must still appear.
        assert_eq!(
            kinds("f(a {\nb"),
            [
                ident("f"),
                LParen,
                ident("a"),
                LBrace,
                Newline,
                ident("b"),
                Eof
            ]
        );
    }

    #[test]
    fn numbers_and_ranges() {
        assert_eq!(
            kinds("0..10 1.5 1_000 0xff 0b101 2e3 1.5e-2"),
            [
                Int(0),
                DotDot,
                Int(10),
                Float(1.5),
                Int(1000),
                Int(255),
                Int(5),
                Float(2000.0),
                Float(0.015),
                Eof
            ]
        );
    }

    #[test]
    fn string_escapes() {
        assert_eq!(
            kinds(r#""a\n\"b\" \u{41}""#),
            [Str("a\n\"b\" A".to_string()), Eof]
        );
    }

    #[test]
    fn raw_text_blocks() {
        // The closing fence's indentation is removed from every line; blank
        // lines stay; nothing is an escape; `"""` inside a line is text.
        let src = "const T = \"\"\"\n        Icicles\n          by \\n \"you\"\n\n        a \"\"\" b\n        \"\"\")\nx";
        assert_eq!(
            kinds(src),
            [
                Const,
                ident("T"),
                Eq,
                Str("Icicles\n  by \\n \"you\"\n\na \"\"\" b".to_string()),
                RParen,
                Newline,
                ident("x"),
                Eof
            ]
        );
        // Windows line ends, and an empty block.
        assert_eq!(
            kinds("\"\"\"\r\n  a\r\n  \"\"\""),
            [Str("a".to_string()), Eof]
        );
        assert_eq!(kinds("\"\"\"\n\"\"\""), [Str(String::new()), Eof]);
    }
}
