//! 然语（RanYu）Rust 实现入口。
//!
//! 词法器、解析器、AST 和解释器将以 `docs/grammar.ebnf`
//! 为事实来源。

pub mod ast;
pub mod diagnostic;
pub mod lexer;
pub mod parser;

/// 当前语言规范草案版本。
pub const LANGUAGE_SPEC_VERSION: &str = "0.1";
