//! 然语源码的文章式断行格式化器。

use crate::{diagnostic::Diagnostic, lexer};

const OPENING_PUNCTUATION: &str = "（《【“‘";
const CLOSING_PUNCTUATION: &str = "，。、；：！？）》】”’";

/// 格式化选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatOptions {
    /// 每行的基本字数；中文计 1，ASCII 字符计 0.5。
    pub width: usize,
    /// 不添加四空格段首缩进。
    pub no_indent: bool,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            width: 50,
            no_indent: false,
        }
    }
}

/// 格式化源码，并验证格式化前后的词法单元种类完全一致。
pub fn format_source(
    file: impl Into<String>,
    source: &str,
    options: FormatOptions,
) -> Result<String, Vec<Diagnostic>> {
    let file = file.into();
    if options.width == 0 {
        return Err(vec![Diagnostic::error(
            file,
            "格式化宽度必须大于0",
            crate::diagnostic::Span::new(
                crate::diagnostic::Position::new(0, 1, 1),
                crate::diagnostic::Position::new(0, 1, 1),
            ),
        )]);
    }

    let before = lexer::lex(file.clone(), source)?;
    let formatted = Formatter::new(source, options).format();
    let after = lexer::lex(file.clone(), &formatted)?;
    let before_kinds = before
        .into_iter()
        .map(|token| token.kind)
        .collect::<Vec<_>>();
    let after_kinds = after
        .into_iter()
        .map(|token| token.kind)
        .collect::<Vec<_>>();
    if before_kinds != after_kinds {
        return Err(vec![Diagnostic::error(
            file,
            "格式化会改变源码含义，已拒绝输出",
            crate::diagnostic::Span::new(
                crate::diagnostic::Position::new(0, 1, 1),
                crate::diagnostic::Position::new(0, 1, 1),
            ),
        )]);
    }
    Ok(formatted)
}

struct Formatter<'source> {
    source: &'source str,
    target: usize,
    paragraph_indent: usize,
}

impl<'source> Formatter<'source> {
    fn new(source: &'source str, options: FormatOptions) -> Self {
        Self {
            source,
            target: options.width.saturating_mul(2),
            paragraph_indent: if options.no_indent { 0 } else { 4 },
        }
    }

    fn format(&self) -> String {
        let had_final_newline = self.source.ends_with('\n');
        let physical_lines = self
            .source
            .split_terminator('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .collect::<Vec<_>>();
        let mut output = Vec::new();
        let mut block = Vec::new();
        let mut continuation_carries = false;

        for line in physical_lines {
            if line.trim_matches([' ', '\t']).is_empty() {
                if !block.is_empty() {
                    continuation_carries =
                        self.format_block(&block, continuation_carries, &mut output);
                    block.clear();
                }
                output.push(String::new());
            } else {
                block.push(line);
            }
        }
        if !block.is_empty() {
            self.format_block(&block, continuation_carries, &mut output);
        }

        let mut result = output.join("\n");
        if had_final_newline {
            result.push('\n');
        }
        result
    }

    fn format_block(
        &self,
        lines: &[&str],
        continuation_carries: bool,
        output: &mut Vec<String>,
    ) -> bool {
        let initial_indent = if continuation_carries {
            0
        } else {
            self.paragraph_indent
        };
        let mut next_indent = initial_indent;
        let mut pending = Vec::new();
        let mut wrapped = Vec::new();

        for line in lines {
            if is_comment_only(line) {
                if !pending.is_empty() {
                    let logical = canonicalize(&pending);
                    wrapped.extend(wrap(&logical, self.target, next_indent, 0));
                    pending.clear();
                    next_indent = 0;
                }
                let comment = canonicalize(&[line]);
                wrapped.extend(wrap(&comment, self.target, next_indent, next_indent));
            } else {
                pending.push(*line);
            }
        }
        if !pending.is_empty() {
            let logical = canonicalize(&pending);
            wrapped.extend(wrap(&logical, self.target, next_indent, 0));
        }

        let carries = ends_with_effective_continuation(&canonicalize(lines));
        output.extend(wrapped);
        if lines.iter().all(|line| is_comment_only(line)) {
            continuation_carries
        } else {
            carries
        }
    }
}

fn is_comment_only(line: &str) -> bool {
    let trimmed = line.trim_matches([' ', '\t']);
    trimmed.starts_with("【注释：") && trimmed.ends_with('】')
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CanonicalState {
    Normal,
    String,
    StringEscape,
    QuotedIdentifier,
    QuotedEscape,
    Comment(usize),
}

fn canonicalize(lines: &[&str]) -> String {
    let mut result = String::new();
    let mut state = CanonicalState::Normal;
    for line in lines {
        let mut offset = 0usize;
        while offset < line.len() {
            let remaining = &line[offset..];
            let character = remaining.chars().next().expect("尚未到达行末");
            let begins_comment = remaining.starts_with("【注释：");
            state = match state {
                CanonicalState::Normal if begins_comment => CanonicalState::Comment(1),
                CanonicalState::Normal if character == '“' => CanonicalState::String,
                CanonicalState::Normal if character == '‘' => CanonicalState::QuotedIdentifier,
                CanonicalState::String if character == '【' => CanonicalState::StringEscape,
                CanonicalState::StringEscape if character == '】' => CanonicalState::String,
                CanonicalState::String if character == '”' => CanonicalState::Normal,
                CanonicalState::QuotedIdentifier if character == '【' => {
                    CanonicalState::QuotedEscape
                }
                CanonicalState::QuotedEscape if character == '】' => {
                    CanonicalState::QuotedIdentifier
                }
                CanonicalState::QuotedIdentifier if character == '’' => CanonicalState::Normal,
                CanonicalState::Comment(depth) if begins_comment => {
                    CanonicalState::Comment(depth + 1)
                }
                CanonicalState::Comment(1) if character == '】' => CanonicalState::Normal,
                CanonicalState::Comment(depth) if character == '】' => {
                    CanonicalState::Comment(depth - 1)
                }
                other => other,
            };

            if state != CanonicalState::Normal || !matches!(character, ' ' | '\t') {
                result.push(character);
            }
            offset += character.len_utf8();
        }
    }
    result
}

#[derive(Debug, Clone)]
struct Unit {
    text: String,
    width: usize,
}

fn units(source: &str) -> Vec<Unit> {
    let mut result = Vec::new();
    let mut offset = 0usize;
    while offset < source.len() {
        let remaining = &source[offset..];
        let character = remaining.chars().next().expect("尚未到达源码末尾");

        if character.is_ascii_alphanumeric() || character == '_' {
            let end = remaining
                .char_indices()
                .find_map(|(index, current)| {
                    (!(current.is_ascii_alphanumeric() || current == '_')).then_some(index)
                })
                .unwrap_or(remaining.len());
            let text = remaining[..end].to_owned();
            result.push(Unit {
                width: text.len(),
                text,
            });
            offset += end;
            continue;
        }

        if character == '【' {
            let atomic = if remaining.starts_with("【续下文】") {
                Some("【续下文】")
            } else if remaining.starts_with("【续】") {
                Some("【续】")
            } else {
                lexer::decode_bracket_escape(remaining).map(|(sequence, _)| sequence)
            };
            if let Some(sequence) = atomic {
                let text = sequence.to_owned();
                result.push(Unit {
                    width: display_width(&text),
                    text,
                });
                offset += sequence.len();
                continue;
            }
        }

        if remaining.starts_with("……") || remaining.starts_with("——") {
            let text = remaining[.."……".len()].to_owned();
            result.push(Unit {
                width: display_width(&text),
                text,
            });
            offset += "……".len();
            continue;
        }

        let text = character.to_string();
        result.push(Unit {
            width: display_width(&text),
            text,
        });
        offset += character.len_utf8();
    }
    result
}

fn wrap(source: &str, target: usize, first_indent: usize, following_indent: usize) -> Vec<String> {
    let mut pending = std::collections::VecDeque::from(units(source));
    let mut output = Vec::new();
    let mut indent = first_indent;

    while !pending.is_empty() {
        let capacity = target.saturating_sub(indent);
        let mut line = Vec::new();
        let mut used = 0usize;

        while let Some(unit) = pending.front() {
            let unit_width = unit.width;
            let unit_is_closing = is_closing(&unit.text);
            if unit_width > target && line.is_empty() {
                let unit = pending.pop_front().expect("刚确认存在单元");
                let (head, tail) = split_overlong_ascii(unit, capacity.max(1));
                line.push(head);
                if let Some(tail) = tail {
                    pending.push_front(tail);
                }
                break;
            }

            if !line.is_empty() && used + unit_width > capacity {
                if unit_is_closing {
                    let closing = pending.pop_front().expect("刚确认存在闭合标点");
                    if line.len() > 1 {
                        let mut moved = Vec::new();
                        let mut moved_width = 0usize;
                        let next_capacity = target.saturating_sub(following_indent);
                        while line.len() > 1
                            && (moved.is_empty() || moved_width + unit_width > next_capacity)
                        {
                            let previous = line.pop().expect("行非空");
                            moved_width += previous.width;
                            moved.push(previous);
                        }
                        pending.push_front(closing);
                        for unit in moved {
                            pending.push_front(unit);
                        }
                    } else {
                        line.push(closing);
                    }
                }
                break;
            }

            let unit = pending.pop_front().expect("刚确认存在单元");
            used += unit.width;
            let forces_break = is_continuation(&unit.text);
            line.push(unit);
            if forces_break {
                break;
            }
        }

        while line.len() > 1 && line.last().is_some_and(|unit| is_opening(&unit.text)) {
            let moved = line.pop().expect("行中至少有两个单元");
            pending.push_front(moved);
        }

        let mut rendered = " ".repeat(indent);
        rendered.push_str(&line.into_iter().map(|unit| unit.text).collect::<String>());
        output.push(rendered);
        indent = following_indent;
    }
    output
}

fn split_overlong_ascii(unit: Unit, capacity: usize) -> (Unit, Option<Unit>) {
    if !unit.text.is_ascii() || unit.width <= capacity {
        return (unit, None);
    }
    let split = capacity.min(unit.text.len());
    let head = unit.text[..split].to_owned();
    let tail = unit.text[split..].to_owned();
    (
        Unit {
            width: head.len(),
            text: head,
        },
        (!tail.is_empty()).then_some(Unit {
            width: tail.len(),
            text: tail,
        }),
    )
}

fn display_width(text: &str) -> usize {
    text.chars()
        .map(|character| if character.is_ascii() { 1 } else { 2 })
        .sum()
}

fn is_opening(text: &str) -> bool {
    text.chars().count() == 1 && OPENING_PUNCTUATION.contains(text)
}

fn is_closing(text: &str) -> bool {
    text.chars().count() == 1 && CLOSING_PUNCTUATION.contains(text)
}

fn is_continuation(text: &str) -> bool {
    matches!(text, "【续】" | "【续下文】")
}

fn ends_with_effective_continuation(source: &str) -> bool {
    let mut effective = String::new();
    let mut offset = 0usize;
    let mut comment_depth = 0usize;
    while offset < source.len() {
        let remaining = &source[offset..];
        if comment_depth == 0 && remaining.starts_with("【注释：") {
            comment_depth = 1;
            offset += "【注释：".len();
            continue;
        }
        if comment_depth > 0 && remaining.starts_with("【注释：") {
            comment_depth += 1;
            offset += "【注释：".len();
            continue;
        }
        let character = remaining.chars().next().expect("尚未到达源码末尾");
        offset += character.len_utf8();
        if comment_depth > 0 {
            if character == '】' {
                comment_depth -= 1;
            }
        } else if !matches!(character, ' ' | '\t') {
            effective.push(character);
        }
    }
    effective.ends_with("【续】") || effective.ends_with("【续下文】")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(source: &str, width: usize) -> String {
        format_source(
            "测试.ranyu",
            source,
            FormatOptions {
                width,
                ..FormatOptions::default()
            },
        )
        .expect("格式化应成功")
    }

    #[test]
    fn can_disable_paragraph_indent() {
        let source = "输出一。\n\n输出二。\n";
        let formatted = format_source(
            "测试.ranyu",
            source,
            FormatOptions {
                width: 50,
                no_indent: true,
            },
        )
        .expect("格式化应成功");
        assert_eq!(formatted, source);
    }

    #[test]
    fn wraps_by_half_width_and_preserves_blank_lines() {
        let source = "输出“甲乙丙丁”。\n\n\n输出abcdefghij。\n";
        let formatted = format(source, 5);
        assert_eq!(formatted.matches("\n\n\n").count(), 1);
        assert!(formatted.starts_with("    输出\n"));
        assert!(formatted.contains("abcdefghij"));
    }

    #[test]
    fn keeps_english_and_chinese_punctuation_together() {
        let formatted = format("输出甲乙abcdefghijkl，输出“结果”。\n", 8);
        assert!(
            formatted
                .lines()
                .any(|line| line.contains("abcdefghijkl，"))
        );
        assert!(!formatted.lines().any(|line| line.starts_with('，')));
        assert!(!formatted.lines().any(|line| line.ends_with('“')));
    }

    #[test]
    fn continuation_removes_following_indent() {
        let source = "输出1。【续】\n\n【注释：说明】\n\n输出2。\n";
        let formatted = format(source, 50);
        let lines = formatted.lines().collect::<Vec<_>>();
        assert_eq!(lines[0], "    输出1。【续】");
        assert_eq!(lines[2], "【注释：说明】");
        assert_eq!(lines[4], "输出2。");
    }

    #[test]
    fn comment_and_following_code_use_the_same_indent() {
        let formatted = format("【注释：说明】\n输出1。\n", 50);
        let lines = formatted.lines().collect::<Vec<_>>();
        assert!(lines[0].starts_with("    "));
        assert!(lines[1].starts_with("    "));
    }

    #[test]
    fn only_splits_english_when_it_exceeds_twice_the_basic_width() {
        let fitting = format("输出abcdefghij。\n", 5);
        assert!(fitting.lines().any(|line| line.contains("abcdefghij")));

        let overlong = format("输出abcdefghijk。\n", 5);
        assert!(!overlong.lines().any(|line| line.contains("abcdefghijk")));
    }
}
