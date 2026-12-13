//! Renders diagnostics as text with source snippets, in the format shown in
//! `docs/syntax.md` §10:
//!
//! ```text
//! error: expected a type, found `)`
//!   --> params.tl:1:10
//!    |
//!  1 | func f(a) {
//!    |         ^ expected a type
//!    |
//!    = help: parameters need a type: `a int`
//! ```

use std::fmt::Write;

use crate::{Diagnostic, Label, Severity, SourceMap};

const TAB_WIDTH: usize = 4;

pub fn render(diag: &Diagnostic, sources: &SourceMap) -> String {
    let mut out = String::new();
    let severity = match diag.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    let _ = writeln!(out, "{severity}: {}", diag.message);

    // The primary label's file comes first; within a file, labels go in
    // source order. Each run of labels in one file is a group.
    let primary_file = diag
        .labels
        .iter()
        .find(|l| l.primary)
        .or(diag.labels.first())
        .map(|l| l.span.file);
    let mut labels: Vec<&Label> = diag.labels.iter().collect();
    labels.sort_by_key(|l| {
        (
            Some(l.span.file) != primary_file,
            l.span.file.index(),
            l.span.start,
        )
    });

    let line_of = |l: &Label| sources.line_col(l.span.file, l.span.start).0;
    let gutter = labels
        .iter()
        .map(|l| line_of(l).to_string().len())
        .max()
        .unwrap_or(0);
    let pad = " ".repeat(gutter);

    let mut index = 0;
    let mut first_group = true;
    while index < labels.len() {
        let file = labels[index].span.file;
        let group_len = labels[index..]
            .iter()
            .take_while(|l| l.span.file == file)
            .count();
        let group = &labels[index..index + group_len];
        index += group_len;

        let anchor = group.iter().find(|l| l.primary).unwrap_or(&group[0]);
        let (line, col) = sources.line_col(file, anchor.span.start);
        let arrow = if first_group { "-->" } else { ":::" };
        let path = sources.path(file).display();
        let _ = writeln!(out, "{pad}{arrow} {path}:{line}:{col}");
        let _ = writeln!(out, "{pad} |");
        first_group = false;

        let mut prev_line = None;
        let mut rest = group;
        while let Some(first) = rest.first() {
            let line = line_of(first);
            let on_line = rest.iter().take_while(|l| line_of(l) == line).count();
            let (row, remaining) = rest.split_at(on_line);
            rest = remaining;

            if prev_line.is_some_and(|p| line > p + 1) {
                let _ = writeln!(out, "{pad}...");
            }
            let text = expand_tabs(sources.line_text(file, line));
            let _ = writeln!(out, "{line:>gutter$} | {text}");
            prev_line = Some(line);

            // Labels on one line share an underline row when only the last
            // one has a message; otherwise each gets its own row.
            let shareable = row[..row.len() - 1].iter().all(|l| l.message.is_empty());
            if shareable {
                let mut underline = String::new();
                for label in row {
                    let (before, marked) = underline_range(sources, label);
                    let width = underline.chars().count();
                    underline.push_str(&" ".repeat(before.saturating_sub(width)));
                    underline.push_str(&marker(label).repeat(marked));
                }
                write_underline(&mut out, &pad, &underline, &row[row.len() - 1].message);
            } else {
                for label in row {
                    let (before, marked) = underline_range(sources, label);
                    let underline =
                        format!("{}{}", " ".repeat(before), marker(label).repeat(marked));
                    write_underline(&mut out, &pad, &underline, &label.message);
                }
            }
        }
    }

    if !diag.notes.is_empty() {
        if !diag.labels.is_empty() {
            let _ = writeln!(out, "{pad} |");
        }
        for note in &diag.notes {
            let note = if note.starts_with("help: ") {
                note.clone()
            } else {
                format!("note: {note}")
            };
            let note = note.replace('\n', &format!("\n{pad}   "));
            let _ = writeln!(out, "{pad} = {note}");
        }
    }
    out
}

fn marker(label: &Label) -> &'static str {
    if label.primary { "^" } else { "-" }
}

fn write_underline(out: &mut String, pad: &str, underline: &str, message: &str) {
    if message.is_empty() {
        let _ = writeln!(out, "{pad} | {underline}");
    } else {
        let _ = writeln!(out, "{pad} | {underline} {message}");
    }
}

/// Display columns before the label and under it, within the label's first line.
fn underline_range(sources: &SourceMap, label: &Label) -> (usize, usize) {
    let file = label.span.file;
    let line = sources.line_col(file, label.span.start).0;
    let text = sources.line_text(file, line);
    let line_start = sources.line_start(file, line);
    let start = (label.span.start - line_start) as usize;
    let end = ((label.span.end - line_start) as usize).clamp(start, text.len());
    let before = display_width(&text[..start.min(text.len())]);
    let marked = display_width(&text[start.min(text.len())..end]);
    (before, marked.max(1))
}

fn expand_tabs(text: &str) -> String {
    text.replace('\t', &" ".repeat(TAB_WIDTH))
}

fn display_width(text: &str) -> usize {
    text.chars()
        .map(|c| if c == '\t' { TAB_WIDTH } else { 1 })
        .sum()
}
