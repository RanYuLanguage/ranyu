//! 然语交互式解释器。

use std::io::{self, BufRead, Write};

use crate::{
    ast::{TopLevelKind, ValueType},
    interpreter::InterpreterSession,
    lexer::{self, TokenKind},
    parser, semantic,
};
use rustyline::{Behavior, Config, DefaultEditor, GraphemeClusterMode, error::ReadlineError};

const FILE_NAME: &str = "<REPL>";
const PRIMARY_PROMPT: &str = "然> ";
const CONTINUATION_PROMPT: &str = "续> ";

/// REPL 退出结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplResult {
    pub exit_code: i32,
}

/// 在真实终端中运行带光标编辑和历史导航的 REPL。
pub fn run_terminal() -> io::Result<ReplResult> {
    let mut editor = DefaultEditor::with_config(terminal_config()).map_err(readline_to_io)?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let stderr = io::stderr();
    let mut errors = stderr.lock();
    let mut accepted_source = String::new();
    let mut accepted_items = 0usize;
    let mut pending = String::new();
    let mut session = InterpreterSession::default();

    loop {
        let prompt = if pending.is_empty() {
            PRIMARY_PROMPT
        } else {
            CONTINUATION_PROMPT
        };
        match editor.readline(prompt) {
            Ok(line) => {
                if !line.trim().is_empty() {
                    editor
                        .add_history_entry(line.as_str())
                        .map_err(readline_to_io)?;
                }
                if line.trim().is_empty() {
                    if pending.trim().is_empty() {
                        continue;
                    }
                    if let Some(result) = attempt(
                        &mut accepted_source,
                        &mut accepted_items,
                        &mut pending,
                        &mut session,
                        &mut stdin.lock(),
                        &mut output,
                        &mut errors,
                        true,
                    )? {
                        return Ok(result);
                    }
                    continue;
                }
                if pending.is_empty()
                    && inspect_identifier(
                        &line,
                        &accepted_source,
                        &session,
                        &mut output,
                        &mut errors,
                    )?
                {
                    continue;
                }

                pending.push_str(&line);
                pending.push('\n');
                if !pending.trim_end().ends_with('。') {
                    continue;
                }
                if let Some(result) = attempt(
                    &mut accepted_source,
                    &mut accepted_items,
                    &mut pending,
                    &mut session,
                    &mut stdin.lock(),
                    &mut output,
                    &mut errors,
                    false,
                )? {
                    return Ok(result);
                }
            }
            Err(ReadlineError::Interrupted) => {
                pending.clear();
            }
            Err(ReadlineError::Eof) => {
                if !pending.trim().is_empty() {
                    let _ = attempt(
                        &mut accepted_source,
                        &mut accepted_items,
                        &mut pending,
                        &mut session,
                        &mut stdin.lock(),
                        &mut output,
                        &mut errors,
                        true,
                    )?;
                }
                return Ok(ReplResult { exit_code: 0 });
            }
            Err(error) => return Err(readline_to_io(error)),
        }
    }
}

fn terminal_config() -> Config {
    Config::builder()
        .behavior(Behavior::PreferTerm)
        .grapheme_cluster_mode(GraphemeClusterMode::Unicode)
        .build()
}

fn readline_to_io(error: ReadlineError) -> io::Error {
    match error {
        ReadlineError::Io(error) => error,
        error => io::Error::other(error),
    }
}

/// 运行一个 REPL。完整段落按回车立即执行，未完成输入使用续行提示符。
pub fn run(
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    errors: &mut dyn Write,
) -> io::Result<ReplResult> {
    let mut accepted_source = String::new();
    let mut accepted_items = 0usize;
    let mut pending = String::new();
    let mut session = InterpreterSession::default();

    loop {
        output.write_all(if pending.is_empty() {
            PRIMARY_PROMPT.as_bytes()
        } else {
            CONTINUATION_PROMPT.as_bytes()
        })?;
        output.flush()?;

        let mut line = String::new();
        match input.read_line(&mut line) {
            Ok(0) => {
                output.write_all(b"\n")?;
                if !pending.trim().is_empty() {
                    let _ = attempt(
                        &mut accepted_source,
                        &mut accepted_items,
                        &mut pending,
                        &mut session,
                        input,
                        output,
                        errors,
                        true,
                    )?;
                }
                return Ok(ReplResult { exit_code: 0 });
            }
            Ok(_) if line.trim().is_empty() => {
                if pending.trim().is_empty() {
                    continue;
                }
                if let Some(result) = attempt(
                    &mut accepted_source,
                    &mut accepted_items,
                    &mut pending,
                    &mut session,
                    input,
                    output,
                    errors,
                    true,
                )? {
                    return Ok(result);
                }
            }
            Ok(_) => {
                if pending.is_empty()
                    && inspect_identifier(
                        line.trim_end(),
                        &accepted_source,
                        &session,
                        output,
                        errors,
                    )?
                {
                    continue;
                }
                pending.push_str(&line);
                if !pending.trim_end().ends_with('。') {
                    continue;
                }
                if let Some(result) = attempt(
                    &mut accepted_source,
                    &mut accepted_items,
                    &mut pending,
                    &mut session,
                    input,
                    output,
                    errors,
                    false,
                )? {
                    return Ok(result);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                pending.clear();
                output.write_all(b"\n")?;
                output.flush()?;
            }
            Err(error) => return Err(error),
        }
    }
}

fn inspect_identifier(
    input: &str,
    accepted_source: &str,
    session: &InterpreterSession,
    output: &mut dyn Write,
    errors: &mut dyn Write,
) -> io::Result<bool> {
    let name = match lexer::lex(FILE_NAME, input) {
        Ok(tokens) if tokens.len() == 2 => match &tokens[0].kind {
            TokenKind::Identifier(name) | TokenKind::QuotedIdentifier(name) => name.clone(),
            _ => return Ok(false),
        },
        _ => return Ok(false),
    };

    if let Some(description) = session.inspect_variable(&name) {
        writeln!(output, "{description}")?;
        output.flush()?;
        return Ok(true);
    }

    if let Some(function_id) = session.active_function(&name) {
        let checked = parser::parse(FILE_NAME, accepted_source)
            .and_then(|program| semantic::analyze(FILE_NAME, program))
            .expect("REPL 已接受的源码必须仍能通过解析和语义检查");
        let function = checked
            .functions
            .get(function_id.0)
            .expect("活动函数编号必须指向已检查函数");
        writeln!(output, "{}", format_function_signature(&function.signature))?;
        if let Some(body) = &function.body {
            let implementation = accepted_source
                .get(body.span.start.offset..body.span.end.offset)
                .expect("函数体源码范围必须位于已接受源码内")
                .trim();
            writeln!(output, "{implementation}")?;
        } else {
            writeln!(output, "<尚未实现>")?;
        }
        output.flush()?;
        return Ok(true);
    }

    writeln!(errors, "{FILE_NAME}:1:1：名称“{name}”尚未定义")?;
    errors.flush()?;
    Ok(true)
}

fn format_function_signature(signature: &crate::ast::FunctionSignature) -> String {
    let parameters = if signature.parameters.is_empty() {
        "无参数".to_owned()
    } else {
        signature
            .parameters
            .iter()
            .map(|parameter| {
                format!(
                    "{} {}",
                    type_name(parameter.kind.value_type.kind),
                    parameter.kind.name.kind.name()
                )
            })
            .collect::<Vec<_>>()
            .join("、")
    };
    let return_type = signature.return_type.as_ref().map_or_else(
        || "无返回值".to_owned(),
        |value_type| {
            if signature.return_dimensions.is_some() {
                format!("{}数组", type_name(value_type.kind))
            } else {
                type_name(value_type.kind).to_owned()
            }
        },
    );
    format!(
        "函数 {}（参数：{parameters}；返回：{return_type}）",
        signature.name.kind.name()
    )
}

const fn type_name(value_type: ValueType) -> &'static str {
    match value_type {
        ValueType::Integer => "整数",
        ValueType::LongInteger => "长整数",
        ValueType::Float => "浮点数",
        ValueType::String => "字符串",
        ValueType::Boolean => "布尔",
    }
}

#[allow(clippy::too_many_arguments)]
fn attempt(
    accepted_source: &mut String,
    accepted_items: &mut usize,
    pending: &mut String,
    session: &mut InterpreterSession,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    errors: &mut dyn Write,
    force: bool,
) -> io::Result<Option<ReplResult>> {
    let candidate = if accepted_source.is_empty() {
        pending.clone()
    } else {
        format!("{accepted_source}\n{pending}")
    };
    let program = match parser::parse(FILE_NAME, &candidate) {
        Ok(program) => program,
        Err(diagnostics) => {
            if !force && diagnostics_indicate_incomplete_input(&diagnostics, candidate.len()) {
                return Ok(None);
            }
            write_diagnostics(errors, diagnostics)?;
            pending.clear();
            return Ok(None);
        }
    };
    if !force
        && program.items.len() > *accepted_items
        && matches!(
            program.items.last().map(|item| &item.kind),
            Some(TopLevelKind::FunctionDeclaration(_))
        )
    {
        return Ok(None);
    }
    let checked = match semantic::analyze(FILE_NAME, program) {
        Ok(checked) => checked,
        Err(diagnostics) => {
            write_diagnostics(errors, diagnostics)?;
            pending.clear();
            return Ok(None);
        }
    };

    let result = session.execute(&checked, *accepted_items, input, output);
    if result
        .as_ref()
        .is_ok_and(|execution| !execution.result.output.is_empty())
    {
        output.write_all(b"\n")?;
    }
    output.flush()?;
    *accepted_items = checked.program.items.len();
    *accepted_source = candidate;
    pending.clear();

    match result {
        Ok(execution) if execution.exited => Ok(Some(ReplResult {
            exit_code: execution.result.exit_code,
        })),
        Ok(_) => Ok(None),
        Err(diagnostic) => {
            writeln!(errors, "{diagnostic}")?;
            errors.flush()?;
            Ok(None)
        }
    }
}

fn diagnostics_indicate_incomplete_input(
    diagnostics: &[crate::diagnostic::Diagnostic],
    source_length: usize,
) -> bool {
    !diagnostics.is_empty()
        && diagnostics.iter().all(|diagnostic| {
            diagnostic.span.start.offset >= source_length
                || diagnostic.message.contains("未闭合")
                || diagnostic.message.contains("续行标记后需要后续代码")
        })
}

fn write_diagnostics(
    errors: &mut dyn Write,
    diagnostics: Vec<crate::diagnostic::Diagnostic>,
) -> io::Result<()> {
    for diagnostic in diagnostics {
        writeln!(errors, "{diagnostic}")?;
    }
    errors.flush()
}

#[cfg(test)]
mod tests {
    use std::io::{self, BufRead, Cursor, Read, Write};

    fn run_repl(input: &str) -> (super::ReplResult, String, String) {
        let mut input = Cursor::new(input.as_bytes());
        let mut output = Vec::new();
        let mut errors = Vec::new();
        let result = super::run(&mut input, &mut output, &mut errors).expect("REPL 应正常运行");
        (
            result,
            String::from_utf8(output).unwrap(),
            String::from_utf8(errors).unwrap(),
        )
    }

    #[test]
    fn preserves_variables_arrays_and_functions_across_paragraphs() {
        let (result, output, errors) = run_repl(
            "定义整数变量A等于2、长度为2的整数数组表。\n\
             令表等于A、3。\n\
             定义函数求后继，参数为整数值，返回整数类型。返回值加1。\n\
             调用函数求后继，参数为A，赋值给A。\n\
             输出A、表中下标为（2）的元素。\n\
             结束程序。\n",
        );
        assert_eq!(result.exit_code, 0);
        assert!(output.contains("33"), "输出：{output:?}；诊断：{errors}");
        assert!(errors.is_empty(), "{errors}");
    }

    #[test]
    fn continues_after_invalid_submission() {
        let (_, output, errors) = run_repl(
            "定义整数变量A等于4。\n\
             这不是合法语句。\n\
             A自增，输出A。\n",
        );
        assert!(output.contains('5'));
        assert!(errors.contains("<REPL>"), "诊断：{errors:?}");
    }

    #[test]
    fn program_input_uses_the_same_standard_input_stream() {
        let (_, output, errors) = run_repl(
            "定义字符串变量姓名，提示“姓名：”，输入姓名，输出“你好，《姓名》”。\n\
             小然\n\
             结束程序。\n",
        );
        assert!(output.contains("姓名：你好，小然"));
        assert!(errors.is_empty(), "{errors}");
    }

    #[test]
    fn eof_submits_pending_paragraph_and_end_program_stops_immediately() {
        let (eof_result, eof_output, eof_errors) = run_repl("输出“已提交”。\n");
        assert_eq!(eof_result.exit_code, 0);
        assert!(eof_output.contains("已提交"));
        assert!(eof_errors.is_empty());

        let (exit_result, exit_output, _) = run_repl("结束程序，返回7。\n输出“不会执行”。\n");
        assert_eq!(exit_result.exit_code, 7);
        assert!(!exit_output.contains("不会执行"));
    }

    #[test]
    fn executes_complete_input_immediately_and_continues_only_when_incomplete() {
        let (_, output, errors) = run_repl("定义整数变量A等于\n2。\n输出A。\n结束程序。\n");
        assert!(
            output.starts_with("然> 续> 然> 2\n然> "),
            "提示符顺序不正确：{output:?}"
        );
        assert!(errors.is_empty(), "{errors}");
    }

    #[test]
    fn waits_for_a_full_stop_before_parsing_non_function_input() {
        let (_, output, errors) = run_repl("输出“跨行\n内容”。\n结束程序。\n");
        assert!(
            output.starts_with("然> 续> 跨行内容\n然> "),
            "句号前不应解析：{output:?}"
        );
        assert!(errors.is_empty(), "{errors}");
    }

    #[test]
    fn terminal_editor_uses_unicode_graphemes_and_the_controlling_terminal() {
        let config = super::terminal_config();
        assert_eq!(
            config.grapheme_cluster_mode(),
            rustyline::GraphemeClusterMode::Unicode
        );
        assert_eq!(config.behavior(), rustyline::Behavior::PreferTerm);
    }

    #[test]
    fn function_header_waits_for_a_body_or_blank_line_confirmation() {
        let (_, definition_output, definition_errors) = run_repl(
            "定义函数F，返回整数类型。\n\
             返回1。\n\
             定义整数变量A。\n\
             调用函数F，赋值给A。\n\
             输出A。\n\
             结束程序。\n",
        );
        assert!(
            definition_output.starts_with("然> 续> 然> "),
            "函数头后应显示续行提示符：{definition_output:?}"
        );
        assert!(definition_output.contains('1'));
        assert!(definition_errors.is_empty(), "{definition_errors}");

        let (_, declaration_output, declaration_errors) =
            run_repl("定义函数G。\n\n删除函数G。\n结束程序。\n");
        assert!(
            declaration_output.starts_with("然> 续> 然> "),
            "空行应确认函数声明：{declaration_output:?}"
        );
        assert!(declaration_errors.is_empty(), "{declaration_errors}");
    }

    #[derive(Default)]
    struct FlushWriter {
        bytes: Vec<u8>,
        flushes: usize,
    }

    impl Write for FlushWriter {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushes += 1;
            Ok(())
        }
    }

    struct InterruptedOnce {
        interrupted: bool,
        rest: Cursor<Vec<u8>>,
    }

    impl Read for InterruptedOnce {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.rest.read(buffer)
        }
    }

    impl BufRead for InterruptedOnce {
        fn read_line(&mut self, buffer: &mut String) -> io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            self.rest.read_line(buffer)
        }

        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            self.rest.fill_buf()
        }

        fn consume(&mut self, amount: usize) {
            self.rest.consume(amount);
        }
    }

    #[test]
    fn flushes_prompts_and_ctrl_c_clears_the_pending_paragraph() {
        let mut input = InterruptedOnce {
            interrupted: false,
            rest: Cursor::new(b"\n".to_vec()),
        };
        let mut output = FlushWriter::default();
        let mut errors = Vec::new();
        super::run(&mut input, &mut output, &mut errors).expect("中断后应继续会话");
        let text = String::from_utf8(output.bytes).unwrap();
        assert!(text.starts_with("然> \n然> "), "实际输出：{text:?}");
        assert!(output.flushes >= 2, "每个提示符都应立即刷新");
        assert!(errors.is_empty());
    }

    #[test]
    fn flushes_program_output_after_each_repl_execution() {
        let mut input = Cursor::new("输出1。\n结束程序。\n".as_bytes());
        let mut output = FlushWriter::default();
        let mut errors = Vec::new();
        super::run(&mut input, &mut output, &mut errors).expect("REPL 应正常运行");
        assert!(output.flushes >= 4, "两个提示符和两次执行完成后都必须刷新");
        assert!(errors.is_empty());
    }

    #[test]
    fn always_adds_a_terminal_separator_after_program_output() {
        let (_, output, errors) = run_repl("输出“【换行】”。\n结束程序。\n");
        assert!(
            output.starts_with("然> \n\n然> "),
            "已有换行的输出后仍应补充分隔换行：{output:?}"
        );
        assert!(errors.is_empty());
    }

    #[test]
    fn inspects_bare_variables_arrays_and_functions_at_the_primary_prompt() {
        let (_, output, errors) = run_repl(
            "定义整数变量x等于3、字符串变量名称等于“然语”、长度为2的整数数组A。\n\
             令A等于1、2。\n\
             x\n\
             名称\n\
             A\n\
             定义函数F，参数为整数值，返回整数类型。\n\
             返回值加1。\n\
             F\n\
             结束程序。\n",
        );
        assert!(output.contains("整数变量 x = 3\n然> "), "{output:?}");
        assert!(
            output.contains("字符串变量 名称 = “然语”\n然> "),
            "{output:?}"
        );
        assert!(output.contains("整数数组 A = [1、2]\n然> "), "{output:?}");
        assert!(
            output.contains("函数 F（参数：整数 值；返回：整数）\n返回值加1。\n然> "),
            "{output:?}"
        );
        assert!(errors.is_empty(), "{errors}");
    }

    #[test]
    fn bare_identifier_is_not_inspected_during_continuation_input() {
        let (_, _, errors) = run_repl("输出\n不存在\n\n结束程序。\n");
        assert!(errors.contains("代码块末尾必须使用中文句号"));
        assert!(!errors.contains("尚未定义"));
    }
}
