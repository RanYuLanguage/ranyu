//! 然语词法分析器。
//!
//! 词法规则来自 `docs/grammar.ebnf`。扫描器先整体处理字符串、引用
//! 标识符和可嵌套注释，再识别关键字、普通标识符、字面量及标点。

use unicode_general_category::{GeneralCategory, get_general_category};

use crate::diagnostic::{Diagnostic, Position, Span};

/// 保留关键字。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Keyword {
    Define,
    Variable,
    Constant,
    Assign,
    Equal,
    IntegerType,
    LongIntegerType,
    FloatType,
    StringType,
    BooleanType,
    ExternalVariable,
    DeleteVariable,
    DeleteFunction,
    EndProgram,
    Output,
    True,
    False,
    If,
    IfShort,
    When,
    ElseIf,
    ElseIfShort,
    ElseWhen,
    Then,
    Else,
    WhileMarker,
    Loop,
    InfiniteLoop,
    Increment,
    Decrement,
    Increase,
    Decrease,
    Break,
    Continue,
    NotEqual,
    Greater,
    Less,
    GreaterEqual,
    LessEqual,
    And,
    Or,
    Not,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    DefineFunction,
    ImplementFunction,
    ArgumentsAre,
    Return,
    Type,
    CallFunction,
    Function,
    AssignTo,
    LengthIs,
    Dimension,
    Array,
    Of,
    In,
    SubscriptIs,
    ElementSuffix,
    EveryElementIs,
    EveryElementAllEqual,
    IndexedEveryElementAllEqual,
}

impl Keyword {
    /// 关键字在源码中的规范写法。
    pub const fn lexeme(self) -> &'static str {
        match self {
            Self::Define => "定义",
            Self::Variable => "变量",
            Self::Constant => "常量",
            Self::Assign => "令",
            Self::Equal => "等于",
            Self::IntegerType => "整数",
            Self::LongIntegerType => "长整数",
            Self::FloatType => "浮点数",
            Self::StringType => "字符串",
            Self::BooleanType => "布尔",
            Self::ExternalVariable => "外界变量",
            Self::DeleteVariable => "删除变量",
            Self::DeleteFunction => "删除函数",
            Self::EndProgram => "结束程序",
            Self::Output => "输出",
            Self::True => "真",
            Self::False => "假",
            Self::If => "如果",
            Self::IfShort => "若",
            Self::When => "当",
            Self::ElseIf => "再如果",
            Self::ElseIfShort => "再若",
            Self::ElseWhen => "再当",
            Self::Then => "则",
            Self::Else => "否则",
            Self::WhileMarker => "时",
            Self::Loop => "循环",
            Self::InfiniteLoop => "无限循环",
            Self::Increment => "自增",
            Self::Decrement => "自减",
            Self::Increase => "增加",
            Self::Decrease => "减少",
            Self::Break => "跳出循环",
            Self::Continue => "继续循环",
            Self::NotEqual => "不等于",
            Self::Greater => "大于",
            Self::Less => "小于",
            Self::GreaterEqual => "大于等于",
            Self::LessEqual => "小于等于",
            Self::And => "并且",
            Self::Or => "或者",
            Self::Not => "非",
            Self::Add => "加",
            Self::Subtract => "减",
            Self::Multiply => "乘以",
            Self::Divide => "除以",
            Self::Remainder => "取余",
            Self::DefineFunction => "定义函数",
            Self::ImplementFunction => "实现函数",
            Self::ArgumentsAre => "参数为",
            Self::Return => "返回",
            Self::Type => "类型",
            Self::CallFunction => "调用函数",
            Self::Function => "函数",
            Self::AssignTo => "赋值给",
            Self::LengthIs => "长度为",
            Self::Dimension => "维",
            Self::Array => "数组",
            Self::Of => "的",
            Self::In => "中",
            Self::SubscriptIs => "下标为",
            Self::ElementSuffix => "的元素",
            Self::EveryElementIs => "每个元素都是",
            Self::EveryElementAllEqual => "每个元素都等于",
            Self::IndexedEveryElementAllEqual => "的每个元素都等于",
        }
    }
}

// 长关键字必须排在其前缀之前。
const KEYWORDS: &[Keyword] = &[
    Keyword::IndexedEveryElementAllEqual,
    Keyword::EveryElementAllEqual,
    Keyword::EveryElementIs,
    Keyword::SubscriptIs,
    Keyword::ElementSuffix,
    Keyword::LengthIs,
    Keyword::GreaterEqual,
    Keyword::LessEqual,
    Keyword::ExternalVariable,
    Keyword::DeleteVariable,
    Keyword::DeleteFunction,
    Keyword::EndProgram,
    Keyword::InfiniteLoop,
    Keyword::DefineFunction,
    Keyword::ImplementFunction,
    Keyword::CallFunction,
    Keyword::ArgumentsAre,
    Keyword::AssignTo,
    Keyword::ElseIf,
    Keyword::ElseIfShort,
    Keyword::ElseWhen,
    Keyword::Break,
    Keyword::Continue,
    Keyword::StringType,
    Keyword::NotEqual,
    Keyword::Multiply,
    Keyword::Divide,
    Keyword::Remainder,
    Keyword::LongIntegerType,
    Keyword::IntegerType,
    Keyword::FloatType,
    Keyword::BooleanType,
    Keyword::Variable,
    Keyword::Constant,
    Keyword::Define,
    Keyword::Assign,
    Keyword::Equal,
    Keyword::Output,
    Keyword::True,
    Keyword::False,
    Keyword::If,
    Keyword::IfShort,
    Keyword::When,
    Keyword::Then,
    Keyword::Else,
    Keyword::WhileMarker,
    Keyword::Loop,
    Keyword::Increment,
    Keyword::Decrement,
    Keyword::Increase,
    Keyword::Decrease,
    Keyword::Greater,
    Keyword::Less,
    Keyword::And,
    Keyword::Or,
    Keyword::Not,
    Keyword::Add,
    Keyword::Subtract,
    Keyword::Return,
    Keyword::Type,
    Keyword::Function,
    Keyword::Dimension,
    Keyword::Array,
    Keyword::Of,
    Keyword::In,
];

/// 源码结构标点。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Punctuation {
    Comma,
    FullStop,
    Semicolon,
    Colon,
    ArgumentSeparator,
    LeftParen,
    RightParen,
    AsciiComma,
    Ellipsis,
}

impl Punctuation {
    const fn cannot_be_adjacent(self) -> bool {
        matches!(
            self,
            Self::Comma | Self::FullStop | Self::Semicolon | Self::ArgumentSeparator
        )
    }
}

/// 符号形式运算符。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterEqual,
    LessEqual,
}

/// 一个词法单元的类别和值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Keyword(Keyword),
    Identifier(String),
    QuotedIdentifier(String),
    Integer(String),
    Float(String),
    StringLiteral(String),
    Continuation,
    Punctuation(Punctuation),
    Operator(Operator),
    LineEnd,
    EndOfFile,
}

/// 带源码区间的词法单元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

/// 对一份 UTF-8 源码执行词法分析。
///
/// 成功时末尾总有一个 [`TokenKind::EndOfFile`]。失败时返回本次扫描
/// 能发现的全部词法诊断。
pub fn lex(file: impl Into<String>, source: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    Lexer::new(file.into(), source).scan()
}

const BRACKET_ESCAPES: [(&str, &str); 20] = [
    ("【换行】", "\n"),
    ("【制表】", "\t"),
    ("【顿号】", "、"),
    ("【左方括号】", "【"),
    ("【右方括号】", "】"),
    ("【左书名号】", "《"),
    ("【右书名号】", "》"),
    ("【左双引号】", "“"),
    ("【右双引号】", "”"),
    ("【左单引号】", "‘"),
    ("【右单引号】", "’"),
    ("【【】", "【"),
    ("【】】", "】"),
    ("【《】", "《"),
    ("【》】", "》"),
    ("【“】", "“"),
    ("【”】", "”"),
    ("【‘】", "‘"),
    ("【’】", "’"),
    ("【、】", "、"),
];

pub(crate) fn decode_bracket_escape(source: &str) -> Option<(&'static str, &'static str)> {
    BRACKET_ESCAPES
        .iter()
        .find(|(sequence, _)| source.starts_with(sequence))
        .copied()
}

struct Lexer<'source> {
    file: String,
    source: &'source str,
    offset: usize,
    line: usize,
    column: usize,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
    index_group_style: Option<bool>, // true 表示半角，false 表示中文全角
    index_group_depth: usize,
}

impl<'source> Lexer<'source> {
    fn new(file: String, source: &'source str) -> Self {
        Self {
            file,
            source,
            offset: 0,
            line: 1,
            column: 1,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
            index_group_style: None,
            index_group_depth: 0,
        }
    }

    fn scan(mut self) -> Result<Vec<Token>, Vec<Diagnostic>> {
        while !self.is_at_end() {
            if self.starts_with("【注释：") {
                self.scan_comment();
                continue;
            }

            let Some(character) = self.peek() else {
                break;
            };
            match character {
                ' ' | '\t' => {
                    self.advance();
                }
                '\n' => self.scan_line_end(1),
                '\r' if self.starts_with("\r\n") => self.scan_line_end(2),
                '“' => self.scan_string(),
                '‘' => self.scan_quoted_identifier(),
                '0'..='9' => self.scan_number(),
                '，' if self.index_group_style == Some(true) => {
                    let start = self.position();
                    self.advance();
                    self.error_from(start, "半角下标组必须使用半角逗号“,”");
                }
                '，' => self.single_char(TokenKind::Punctuation(Punctuation::Comma)),
                '。' => self.single_char(TokenKind::Punctuation(Punctuation::FullStop)),
                '；' => self.single_char(TokenKind::Punctuation(Punctuation::Semicolon)),
                '：' => self.single_char(TokenKind::Punctuation(Punctuation::Colon)),
                '、' => self.single_char(TokenKind::Punctuation(Punctuation::ArgumentSeparator)),
                ',' if self.index_group_style == Some(true) => {
                    self.single_char(TokenKind::Punctuation(Punctuation::AsciiComma))
                }
                ',' => self.scan_invalid_character(),
                '…' if self.starts_with("……") => {
                    self.fixed_token("……".len(), TokenKind::Punctuation(Punctuation::Ellipsis));
                }
                '(' => {
                    if self.index_group_style.is_some() {
                        self.index_group_depth += 1;
                    } else if self.tokens.last().is_some_and(|token| {
                        matches!(token.kind, TokenKind::Keyword(Keyword::SubscriptIs))
                    }) {
                        self.index_group_style = Some(true);
                        self.index_group_depth = 1;
                    }
                    self.single_char(TokenKind::Punctuation(Punctuation::LeftParen));
                }
                '（' => {
                    if self.index_group_style.is_some() {
                        self.index_group_depth += 1;
                    } else if self.tokens.last().is_some_and(|token| {
                        matches!(token.kind, TokenKind::Keyword(Keyword::SubscriptIs))
                    }) {
                        self.index_group_style = Some(false);
                        self.index_group_depth = 1;
                    }
                    self.single_char(TokenKind::Punctuation(Punctuation::LeftParen));
                }
                ')' => {
                    if self.index_group_style.is_some() {
                        if self.index_group_depth == 1 && self.index_group_style == Some(false) {
                            let start = self.position();
                            self.advance();
                            self.error_from(start, "中文下标组必须使用中文右括号“）”");
                            continue;
                        }
                        self.index_group_depth -= 1;
                        if self.index_group_depth == 0 {
                            self.index_group_style = None;
                        }
                    }
                    self.single_char(TokenKind::Punctuation(Punctuation::RightParen));
                }
                '）' => {
                    if self.index_group_style.is_some() {
                        if self.index_group_depth == 1 && self.index_group_style == Some(true) {
                            let start = self.position();
                            self.advance();
                            self.error_from(start, "半角下标组必须使用半角右括号“)”");
                            continue;
                        }
                        self.index_group_depth -= 1;
                        if self.index_group_depth == 0 {
                            self.index_group_style = None;
                        }
                    }
                    self.single_char(TokenKind::Punctuation(Punctuation::RightParen));
                }
                '+' => self.single_char(TokenKind::Operator(Operator::Add)),
                '-' => self.single_char(TokenKind::Operator(Operator::Subtract)),
                '*' => self.single_char(TokenKind::Operator(Operator::Multiply)),
                '/' => self.single_char(TokenKind::Operator(Operator::Divide)),
                '%' => self.single_char(TokenKind::Operator(Operator::Remainder)),
                '=' if self.starts_with("==") => {
                    self.fixed_token(2, TokenKind::Operator(Operator::Equal));
                }
                '!' if self.starts_with("!=") => {
                    self.fixed_token(2, TokenKind::Operator(Operator::NotEqual));
                }
                '>' if self.starts_with(">=") => {
                    self.fixed_token(2, TokenKind::Operator(Operator::GreaterEqual));
                }
                '<' if self.starts_with("<=") => {
                    self.fixed_token(2, TokenKind::Operator(Operator::LessEqual));
                }
                '>' => self.single_char(TokenKind::Operator(Operator::Greater)),
                '<' => self.single_char(TokenKind::Operator(Operator::Less)),
                _ if self.starts_with("【续下文】") => {
                    self.fixed_token("【续下文】".len(), TokenKind::Continuation);
                }
                _ if self.starts_with("【续】") => {
                    self.fixed_token("【续】".len(), TokenKind::Continuation);
                }
                _ if self.match_keyword().is_some() => self.scan_keyword(),
                '_' => self.scan_identifier(),
                _ if character.is_alphabetic() => self.scan_identifier(),
                _ => self.scan_invalid_character(),
            }
        }

        let position = self.position();
        self.tokens.push(Token {
            kind: TokenKind::EndOfFile,
            span: Span::new(position, position),
        });

        if self.diagnostics.is_empty() {
            Ok(self.tokens)
        } else {
            Err(self.diagnostics)
        }
    }

    fn scan_comment(&mut self) {
        let start = self.position();
        self.consume_text("【注释：");
        let mut depth = 1usize;

        while !self.is_at_end() {
            if self.starts_with("【注释：") {
                self.consume_text("【注释：");
                depth += 1;
            } else if self.starts_with("】") {
                self.advance();
                depth -= 1;
                if depth == 0 {
                    return;
                }
            } else {
                self.advance();
            }
        }

        self.error_from(start, "注释未闭合，缺少“】”");
    }

    fn scan_line_end(&mut self, byte_length: usize) {
        let start = self.position();
        if byte_length == 2 {
            self.offset += 2;
            self.line += 1;
            self.column = 1;
        } else {
            self.advance();
        }
        self.push(TokenKind::LineEnd, start);
    }

    fn scan_string(&mut self) {
        let start = self.position();
        self.advance();
        let content_start = self.offset;

        while let Some(character) = self.peek() {
            if character == '【' {
                if let Some((sequence, _)) = decode_bracket_escape(&self.source[self.offset..]) {
                    self.consume_text(sequence);
                } else {
                    self.error_at_offset(self.offset, "无效或未闭合的方括号转义");
                    self.advance();
                }
                continue;
            }

            match character {
                '”' => {
                    let content = self.source[content_start..self.offset].to_owned();
                    self.advance();
                    if let Some((relative_offset, message)) =
                        validate_string_interpolations(&content)
                    {
                        let error_offset = content_start + relative_offset;
                        self.error_at_offset(error_offset, message);
                    } else {
                        self.push(TokenKind::StringLiteral(content), start);
                    }
                    return;
                }
                '\n' | '\r' => {
                    self.error_from(start, "字符串字面量不能跨行，缺少右双引号“””");
                    return;
                }
                _ => {
                    self.advance();
                }
            }
        }

        self.error_from(start, "字符串字面量未闭合，缺少右双引号“””");
    }

    fn scan_quoted_identifier(&mut self) {
        let start = self.position();
        self.advance();
        let mut value = String::new();
        let mut has_content = false;

        while let Some(character) = self.peek() {
            match character {
                '’' => {
                    self.advance();
                    if !has_content {
                        self.error_from(start, "引用标识符不能为空");
                    } else {
                        self.push(TokenKind::QuotedIdentifier(value), start);
                    }
                    return;
                }
                '【' => {
                    let escape_start = self.position();
                    if let Some((sequence, decoded)) =
                        decode_bracket_escape(&self.source[self.offset..])
                    {
                        self.consume_text(sequence);
                        value.push_str(decoded);
                        has_content = true;
                    } else {
                        self.error_from(escape_start, "引用标识符含有无效或未闭合的方括号转义");
                        self.advance();
                    }
                }
                '‘' => {
                    let quote_start = self.position();
                    self.advance();
                    self.error_from(quote_start, "引用标识符中的左单引号必须使用方括号转义");
                    has_content = true;
                }
                _ => {
                    let consumed = self.advance().expect("循环中已确认字符存在");
                    value.push(consumed);
                    has_content = true;
                }
            }
        }

        self.error_from(start, "引用标识符未闭合，缺少右单引号“’”");
    }

    fn scan_number(&mut self) {
        let start = self.position();
        let start_offset = self.offset;
        while self
            .peek()
            .is_some_and(|character| character.is_ascii_digit())
        {
            self.advance();
        }

        let is_float = self.starts_with(".")
            && self
                .source
                .get(self.offset + 1..)
                .and_then(|remaining| remaining.chars().next())
                .is_some_and(|character| character.is_ascii_digit());

        if is_float {
            self.advance();
            while self
                .peek()
                .is_some_and(|character| character.is_ascii_digit())
            {
                self.advance();
            }
        }

        let lexeme = self.source[start_offset..self.offset].to_owned();
        let kind = if is_float {
            TokenKind::Float(lexeme)
        } else {
            TokenKind::Integer(lexeme)
        };
        self.push(kind, start);
    }

    fn scan_keyword(&mut self) {
        let start = self.position();
        let keyword = self.match_keyword().expect("调用前已确认当前位置是关键字");
        self.consume_text(keyword.lexeme());
        self.push(TokenKind::Keyword(keyword), start);
    }

    fn scan_identifier(&mut self) {
        let start = self.position();
        let start_offset = self.offset;
        self.advance();

        while let Some(character) = self.peek() {
            if self.match_keyword().is_some() {
                break;
            }
            if character == '_'
                || character.is_alphabetic()
                || get_general_category(character) == GeneralCategory::DecimalNumber
            {
                self.advance();
            } else {
                break;
            }
        }

        let value = self.source[start_offset..self.offset].to_owned();
        self.push(TokenKind::Identifier(value), start);
    }

    fn scan_invalid_character(&mut self) {
        let start = self.position();
        let character = self.advance().expect("调用时尚未到达文件末尾");
        let message = match character {
            ',' => "源码逗号必须使用中文全角“，”".to_owned(),
            '.' => "源码句号必须使用中文全角“。”；半角“.”仅用于小数".to_owned(),
            ';' => "源码分号必须使用中文全角“；”".to_owned(),
            ':' => "源码冒号必须使用中文全角“：”".to_owned(),
            '\'' => "标识符引号必须使用中文单引号“‘’”".to_owned(),
            '"' => "字符串引号必须使用中文双引号““””".to_owned(),
            '=' => "单个“=”不是合法运算符，请使用“==”或“等于”".to_owned(),
            '!' => "单个“!”不是合法运算符，请使用“!=”或“非”".to_owned(),
            '\r' => "不支持单独的回车符，请使用 LF 或 CRLF 换行".to_owned(),
            '】' => "意外的注释结束符“】”".to_owned(),
            _ if character.is_whitespace() => "只允许空格、制表符、LF 或 CRLF 作为空白".to_owned(),
            _ if get_general_category(character) == GeneralCategory::DecimalNumber => {
                "数字字面量只接受 ASCII 数字 0 到 9；Unicode 数字只能用于标识符后续".to_owned()
            }
            _ => format!("无法识别的字符“{character}”"),
        };
        self.error_from(start, message);
    }

    fn match_keyword(&self) -> Option<Keyword> {
        KEYWORDS
            .iter()
            .copied()
            .find(|keyword| self.starts_with(keyword.lexeme()))
    }

    fn single_char(&mut self, kind: TokenKind) {
        let start = self.position();
        self.advance();
        self.push(kind, start);
    }

    fn fixed_token(&mut self, byte_length: usize, kind: TokenKind) {
        let start = self.position();
        let end = self.offset + byte_length;
        while self.offset < end {
            self.advance();
        }
        self.push(kind, start);
    }

    fn consume_text(&mut self, text: &str) {
        let end = self.offset + text.len();
        while self.offset < end {
            self.advance();
        }
    }

    fn advance(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.offset += character.len_utf8();
        if character == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(character)
    }

    fn peek(&self) -> Option<char> {
        self.source.get(self.offset..)?.chars().next()
    }

    fn starts_with(&self, text: &str) -> bool {
        self.source
            .get(self.offset..)
            .is_some_and(|remaining| remaining.starts_with(text))
    }

    fn is_at_end(&self) -> bool {
        self.offset == self.source.len()
    }

    fn position(&self) -> Position {
        Position::new(self.offset, self.line, self.column)
    }

    fn push(&mut self, kind: TokenKind, start: Position) {
        let follows_disallowed_punctuation = matches!(
            &kind,
            TokenKind::Punctuation(punctuation) if punctuation.cannot_be_adjacent()
        ) && self.tokens.last().is_some_and(|token| {
            matches!(
                &token.kind,
                TokenKind::Punctuation(punctuation) if punctuation.cannot_be_adjacent()
            )
        });
        if follows_disallowed_punctuation {
            self.error_from(start, "逗号、句号、顿号和分号不能连续出现");
        }
        self.tokens.push(Token {
            kind,
            span: Span::new(start, self.position()),
        });
    }

    fn error_from(&mut self, start: Position, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic::error(
            self.file.clone(),
            message,
            Span::new(start, self.position()),
        ));
    }

    fn error_at_offset(&mut self, offset: usize, message: impl Into<String>) {
        let start = position_at(self.source, offset);
        let end_offset = self
            .source
            .get(offset..)
            .and_then(|remaining| remaining.chars().next())
            .map_or(offset, |character| offset + character.len_utf8());
        let end = position_at(self.source, end_offset);
        self.diagnostics.push(Diagnostic::error(
            self.file.clone(),
            message,
            Span::new(start, end),
        ));
    }
}

fn validate_string_interpolations(content: &str) -> Option<(usize, String)> {
    let mut offset = 0usize;
    while offset < content.len() {
        if let Some((sequence, _)) = decode_bracket_escape(&content[offset..]) {
            offset += sequence.len();
            continue;
        }

        let character = content[offset..]
            .chars()
            .next()
            .expect("偏移始终位于字符串字符边界");
        if character != '《' {
            offset += character.len_utf8();
            continue;
        }

        let interpolation_start = offset;
        offset += character.len_utf8();
        if offset == content.len() {
            return Some((interpolation_start, "字符串插值未闭合，缺少“》”".to_owned()));
        }

        if content[offset..].starts_with('‘') {
            offset += '‘'.len_utf8();
            let mut has_content = false;
            let mut closed = false;
            while offset < content.len() {
                let current = content[offset..]
                    .chars()
                    .next()
                    .expect("偏移始终位于字符串字符边界");
                match current {
                    '’' => {
                        offset += current.len_utf8();
                        closed = true;
                        break;
                    }
                    '【' => {
                        if let Some((sequence, _)) = decode_bracket_escape(&content[offset..]) {
                            offset += sequence.len();
                            has_content = true;
                        } else {
                            return Some((
                                offset,
                                "字符串插值中的引用标识符含有无效或未闭合的方括号转义".to_owned(),
                            ));
                        }
                    }
                    '‘' => {
                        return Some((
                            offset,
                            "字符串插值的引用标识符中，左单引号必须使用方括号转义".to_owned(),
                        ));
                    }
                    _ => {
                        offset += current.len_utf8();
                        has_content = true;
                    }
                }
            }
            if !closed {
                return Some((
                    interpolation_start,
                    "字符串插值中的引用标识符未闭合".to_owned(),
                ));
            }
            if !has_content {
                return Some((
                    interpolation_start,
                    "字符串插值中的引用标识符不能为空".to_owned(),
                ));
            }
        } else {
            let identifier_start = offset;
            while offset < content.len() {
                let current = content[offset..]
                    .chars()
                    .next()
                    .expect("偏移始终位于字符串字符边界");
                if current == '》' {
                    break;
                }
                offset += current.len_utf8();
            }
            if offset == content.len() {
                return Some((interpolation_start, "字符串插值未闭合，缺少“》”".to_owned()));
            }
            let identifier = &content[identifier_start..offset];
            if !is_valid_ordinary_identifier(identifier) {
                return Some((
                    interpolation_start,
                    "字符串插值只接受不含保留关键字的变量标识符".to_owned(),
                ));
            }
        }

        if !content[offset..].starts_with('》') {
            return Some((
                interpolation_start,
                "字符串插值的标识符后必须紧跟“》”".to_owned(),
            ));
        }
        offset += '》'.len_utf8();
    }
    None
}

fn is_valid_ordinary_identifier(identifier: &str) -> bool {
    let mut characters = identifier.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if first != '_' && !first.is_alphabetic() {
        return false;
    }
    if !characters.all(|character| {
        character == '_'
            || character.is_alphabetic()
            || get_general_category(character) == GeneralCategory::DecimalNumber
    }) {
        return false;
    }
    !KEYWORDS
        .iter()
        .any(|keyword| identifier.contains(keyword.lexeme()))
}

fn position_at(source: &str, target_offset: usize) -> Position {
    let mut position = Position::new(0, 1, 1);
    for character in source[..target_offset].chars() {
        position.offset += character.len_utf8();
        if character == '\n' {
            position.line += 1;
            position.column = 1;
        } else {
            position.column += 1;
        }
    }
    position
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(source: &str) -> Vec<TokenKind> {
        lex("测试.ranyu", source)
            .expect("测试源码应通过词法分析")
            .into_iter()
            .map(|token| token.kind)
            .collect()
    }

    #[test]
    fn lexes_basic_program_and_positions_by_character() {
        let tokens = lex("你好.ranyu", "输出“你好”。\n").expect("源码应合法");
        assert_eq!(
            tokens.iter().map(|token| &token.kind).collect::<Vec<_>>(),
            vec![
                &TokenKind::Keyword(Keyword::Output),
                &TokenKind::StringLiteral("你好".to_owned()),
                &TokenKind::Punctuation(Punctuation::FullStop),
                &TokenKind::LineEnd,
                &TokenKind::EndOfFile,
            ]
        );
        assert_eq!(tokens[1].span.start.column, 3);
        assert_eq!(tokens[2].span.start.column, 7);
        assert_eq!(tokens[4].span.start, Position::new(22, 2, 1));
    }

    #[test]
    fn uses_longest_keywords_and_splits_adjacent_syntax() {
        assert_eq!(
            kinds("再如果A大于等于1，输出A。"),
            vec![
                TokenKind::Keyword(Keyword::ElseIf),
                TokenKind::Identifier("A".to_owned()),
                TokenKind::Keyword(Keyword::GreaterEqual),
                TokenKind::Integer("1".to_owned()),
                TokenKind::Punctuation(Punctuation::Comma),
                TokenKind::Keyword(Keyword::Output),
                TokenKind::Identifier("A".to_owned()),
                TokenKind::Punctuation(Punctuation::FullStop),
                TokenKind::EndOfFile,
            ]
        );
    }

    #[test]
    fn lexes_numbers_operators_and_both_parenthesis_forms() {
        assert_eq!(
            kinds("（12.5+3）==(2*4)%5"),
            vec![
                TokenKind::Punctuation(Punctuation::LeftParen),
                TokenKind::Float("12.5".to_owned()),
                TokenKind::Operator(Operator::Add),
                TokenKind::Integer("3".to_owned()),
                TokenKind::Punctuation(Punctuation::RightParen),
                TokenKind::Operator(Operator::Equal),
                TokenKind::Punctuation(Punctuation::LeftParen),
                TokenKind::Integer("2".to_owned()),
                TokenKind::Operator(Operator::Multiply),
                TokenKind::Integer("4".to_owned()),
                TokenKind::Punctuation(Punctuation::RightParen),
                TokenKind::Operator(Operator::Remainder),
                TokenKind::Integer("5".to_owned()),
                TokenKind::EndOfFile,
            ]
        );
    }

    #[test]
    fn ignores_nested_comments_including_their_newlines() {
        assert_eq!(
            kinds("输出【注释：外层\n【注释：内层】】A。\n"),
            vec![
                TokenKind::Keyword(Keyword::Output),
                TokenKind::Identifier("A".to_owned()),
                TokenKind::Punctuation(Punctuation::FullStop),
                TokenKind::LineEnd,
                TokenKind::EndOfFile,
            ]
        );
    }

    #[test]
    fn decodes_bracket_escapes_in_quoted_identifier_and_suppresses_line_end() {
        assert_eq!(
            kinds("‘甲【右单引号】【左单引号】【左方括号】【右方括号】【换行】【制表】乙\\’"),
            vec![
                TokenKind::QuotedIdentifier("甲’‘【】\n\t乙\\".to_owned()),
                TokenKind::EndOfFile,
            ]
        );
    }

    #[test]
    fn accepts_unicode_identifier_characters_and_continuations() {
        assert_eq!(
            kinds("_甲乙٢。【续下文】\r\n"),
            vec![
                TokenKind::Identifier("_甲乙٢".to_owned()),
                TokenKind::Punctuation(Punctuation::FullStop),
                TokenKind::Continuation,
                TokenKind::LineEnd,
                TokenKind::EndOfFile,
            ]
        );
    }

    #[test]
    fn reports_half_width_structure_punctuation_with_character_column() {
        let diagnostics = lex("错误.ranyu", "输出你,").expect_err("半角逗号应报错");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].span.start.line, 1);
        assert_eq!(diagnostics[0].span.start.column, 4);
        assert!(diagnostics[0].message.contains("中文全角"));
        assert_eq!(
            diagnostics[0].to_string(),
            "错误.ranyu:1:4：源码逗号必须使用中文全角“，”"
        );
    }

    #[test]
    fn rejects_adjacent_sequence_punctuation_outside_atomic_tokens() {
        for first in ["，", "。", "；", "、"] {
            for second in ["，", "。", "；", "、"] {
                let source = format!("输出1{first}{second}");
                let diagnostics =
                    lex("连续标点.ranyu", &source).expect_err("逗号、句号、顿号和分号不得连续出现");
                assert!(
                    diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.message.contains("不能连续出现")),
                    "未报告连续标点：{source}"
                );
            }
        }

        let separated = lex("连续标点.ranyu", "输出1； 【注释：间隔】 。")
            .expect_err("可忽略内容不能使连续结构标点合法");
        assert!(
            separated
                .iter()
                .any(|diagnostic| diagnostic.message.contains("不能连续出现"))
        );

        assert_eq!(
            kinds("“，。；、”‘，。；、’"),
            vec![
                TokenKind::StringLiteral("，。；、".to_owned()),
                TokenKind::QuotedIdentifier("，。；、".to_owned()),
                TokenKind::EndOfFile,
            ]
        );
    }

    #[test]
    fn reports_unclosed_comment_string_and_quoted_identifier() {
        let comment = lex("a", "【注释：未结束").expect_err("注释应报错");
        assert!(comment[0].message.contains("注释未闭合"));

        let string = lex("a", "“未结束").expect_err("字符串应报错");
        assert!(string[0].message.contains("字符串字面量未闭合"));

        let identifier = lex("a", "‘未结束").expect_err("引用标识符应报错");
        assert!(identifier[0].message.contains("引用标识符未闭合"));
    }

    #[test]
    fn validates_string_interpolations_without_splitting_the_string_token() {
        assert_eq!(
            kinds("“结果：《结果》；《‘如果’》”"),
            vec![
                TokenKind::StringLiteral("结果：《结果》；《‘如果’》".to_owned()),
                TokenKind::EndOfFile,
            ]
        );

        let keyword = lex("a", "“《如果》”").expect_err("普通插值标识符不能是关键字");
        assert!(keyword[0].message.contains("保留关键字"));
        assert_eq!(keyword[0].span.start.column, 2);

        let expression = lex("a", "“《A加1》”").expect_err("插值不接受表达式");
        assert!(expression[0].message.contains("变量标识符"));

        let unclosed = lex("a", "“《A”").expect_err("插值应闭合");
        assert!(unclosed[0].message.contains("插值未闭合"));
    }

    #[test]
    fn accepts_chinese_bracket_escapes_and_ignores_escaped_interpolation() {
        assert_eq!(
            kinds(
                "“【左方括号】【右方括号】【换行】【制表】【顿号】【、】【左书名号】变量【右书名号】【左双引号】【右双引号】【左单引号】【右单引号】”"
            ),
            vec![
                TokenKind::StringLiteral(
                    "【左方括号】【右方括号】【换行】【制表】【顿号】【、】【左书名号】变量【右书名号】【左双引号】【右双引号】【左单引号】【右单引号】".to_owned()
                ),
                TokenKind::EndOfFile,
            ]
        );

        assert_eq!(
            kinds("‘甲【顿号】乙【、】丙’"),
            vec![
                TokenKind::QuotedIdentifier("甲、乙、丙".to_owned()),
                TokenKind::EndOfFile,
            ]
        );
    }

    #[test]
    fn reports_invalid_or_unclosed_string_escape() {
        let unknown = lex("a", "“【回车】”").expect_err("未知转义应报错");
        assert_eq!(unknown[0].span.start.column, 2);
        assert!(unknown[0].message.contains("无效或未闭合"));

        let unclosed = lex("a", "“【换行”").expect_err("未闭合转义应报错");
        assert_eq!(unclosed[0].span.start.column, 2);
        assert!(unclosed[0].message.contains("无效或未闭合"));
    }

    #[test]
    fn reports_empty_quoted_identifier_and_invalid_bracket_escape() {
        let empty = lex("a", "‘’").expect_err("空引用标识符应报错");
        assert!(empty[0].message.contains("不能为空"));

        let escape = lex("a", "‘【回车】’").expect_err("未知转义应报错");
        assert!(escape[0].message.contains("方括号转义"));

        let left_quote = lex("a", "‘甲‘乙’").expect_err("裸左单引号应报错");
        assert!(left_quote[0].message.contains("方括号转义"));

        assert_eq!(
            kinds("‘甲\\n乙’"),
            vec![
                TokenKind::QuotedIdentifier("甲\\n乙".to_owned()),
                TokenKind::EndOfFile,
            ]
        );
    }

    #[test]
    fn every_physical_line_end_outside_atomic_tokens_becomes_a_token() {
        assert_eq!(
            kinds("\n\r\n"),
            vec![TokenKind::LineEnd, TokenKind::LineEnd, TokenKind::EndOfFile,]
        );
    }

    #[test]
    fn all_repository_examples_pass_lexing() {
        for (file, source) in [
            ("hello.ranyu", include_str!("../examples/hello.ranyu")),
            ("if.ranyu", include_str!("../examples/if.ranyu")),
            ("repeat.ranyu", include_str!("../examples/repeat.ranyu")),
            ("function.ranyu", include_str!("../examples/function.ranyu")),
            ("scope.ranyu", include_str!("../examples/scope.ranyu")),
            ("numbers.ranyu", include_str!("../examples/numbers.ranyu")),
            ("string.ranyu", include_str!("../examples/string.ranyu")),
        ] {
            if let Err(diagnostics) = lex(file, source) {
                panic!("{file} 词法分析失败：{diagnostics:#?}");
            }
        }
    }
}
