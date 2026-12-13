use std::path::{Path, PathBuf};

/// Index of a file in a [`SourceMap`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FileId(u32);

impl FileId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A byte range within one source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    pub file: FileId,
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(file: FileId, start: u32, end: u32) -> Self {
        Self { file, start, end }
    }

    /// A span from the start of `self` to the end of `other`.
    pub fn to(self, other: Span) -> Span {
        debug_assert_eq!(self.file, other.file);
        Span::new(
            self.file,
            self.start.min(other.start),
            self.end.max(other.end),
        )
    }
}

#[derive(Clone)]
struct SourceFile {
    path: PathBuf,
    text: String,
    /// Byte offset of the start of each line.
    line_starts: Vec<u32>,
}

/// Every source file in a program, so spans can be turned back into text and
/// line/column positions for error reporting.
#[derive(Clone, Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn add(&mut self, path: impl Into<PathBuf>, text: String) -> FileId {
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i as u32 + 1))
            .collect();
        self.files.push(SourceFile {
            path: path.into(),
            text,
            line_starts,
        });
        FileId(self.files.len() as u32 - 1)
    }

    pub fn files(&self) -> impl Iterator<Item = FileId> {
        (0..self.files.len() as u32).map(FileId)
    }

    pub fn path(&self, file: FileId) -> &Path {
        &self.files[file.index()].path
    }

    pub fn text(&self, file: FileId) -> &str {
        &self.files[file.index()].text
    }

    /// 1-based line and column (in characters) of a byte offset.
    pub fn line_col(&self, file: FileId, offset: u32) -> (u32, u32) {
        let source = &self.files[file.index()];
        let line = source.line_starts.partition_point(|&s| s <= offset) - 1;
        let start = source.line_starts[line] as usize;
        let end = (offset as usize).min(source.text.len());
        let col = source.text.get(start..end).map_or(0, |s| s.chars().count());
        (line as u32 + 1, col as u32 + 1)
    }

    /// Byte offset where 1-based `line` starts.
    pub fn line_start(&self, file: FileId, line: u32) -> u32 {
        self.files[file.index()].line_starts[line as usize - 1]
    }

    /// Text of 1-based `line`, without its line ending.
    pub fn line_text(&self, file: FileId, line: u32) -> &str {
        let source = &self.files[file.index()];
        let start = source.line_starts[line as usize - 1] as usize;
        let end = source
            .line_starts
            .get(line as usize)
            .map_or(source.text.len(), |&next| next as usize);
        source.text[start..end].trim_end_matches(['\n', '\r'])
    }
}
