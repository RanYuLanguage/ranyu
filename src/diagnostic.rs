//! 源码位置与诊断信息。

use std::fmt;

/// 源码中的一个位置。
///
/// `offset` 是 UTF-8 字节偏移；`line` 和 `column` 从 1 开始，并按
/// Unicode 字符而不是 UTF-8 字节计数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub offset: usize,
    pub line: usize,
    pub column: usize,
}

impl Position {
    pub const fn new(offset: usize, line: usize, column: usize) -> Self {
        Self {
            offset,
            line,
            column,
        }
    }
}

/// 左闭右开的源码区间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: Position,
    pub end: Position,
}

impl Span {
    pub const fn new(start: Position, end: Position) -> Self {
        Self { start, end }
    }
}

/// 一条面向用户的错误诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub file: String,
    pub message: String,
    pub span: Span,
}

impl Diagnostic {
    pub fn error(file: impl Into<String>, message: impl Into<String>, span: Span) -> Self {
        Self {
            file: file.into(),
            message: message.into(),
            span,
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}:{}:{}：{}",
            self.file, self.span.start.line, self.span.start.column, self.message
        )
    }
}

impl std::error::Error for Diagnostic {}
