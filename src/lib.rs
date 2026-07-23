//! 然语（RanYu）Rust 实现入口。
//!
//! 词法器、解析器、AST、解释器和源码格式化器将以
//! `docs/grammar.ebnf` 为事实来源。

pub mod ast;
pub mod diagnostic;
pub mod formatter;
pub mod interpreter;
pub mod lexer;
pub mod parser;
pub mod repl;
pub mod semantic;

use diagnostic::Diagnostic;
use interpreter::ExecutionResult;
use std::io::{BufRead, Write};

/// 当前语言规范草案版本。
pub const LANGUAGE_SPEC_VERSION: &str = "0.2";

/// 解析、检查并执行一份然语源码。
pub fn run(file: impl Into<String>, source: &str) -> Result<ExecutionResult, Vec<Diagnostic>> {
    let file = file.into();
    let program = parser::parse(file.clone(), source)?;
    let checked = semantic::analyze(file, program)?;
    interpreter::interpret(&checked).map_err(|diagnostic| vec![diagnostic])
}

/// 使用指定输入、输出流解析、检查并执行然语源码。
pub fn run_with_io(
    file: impl Into<String>,
    source: &str,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
) -> Result<ExecutionResult, Vec<Diagnostic>> {
    let file = file.into();
    let program = parser::parse(file.clone(), source)?;
    let checked = semantic::analyze(file, program)?;
    interpreter::interpret_with_io(&checked, input, output).map_err(|diagnostic| vec![diagnostic])
}
