//! 然语递归下降解析器。

use crate::{
    ast::{
        AdjustOperator, ArrayInitializer, ArrayLength, ArrayLengthKind, BinaryOperator, Block,
        CallArgument, CallArgumentKind, Conditional, ConditionalBranch, Expression, ExpressionKind,
        FunctionBody, FunctionCall, FunctionSignature, Identifier, IdentifierKind, InputTarget,
        Literal, Parameter, ParameterKind, Program, Spanned, Statement, StatementKind,
        StepOperator, StringLiteral, StringPart, TopLevel, TopLevelKind, TypeNode, UnaryOperator,
        ValueType, VariableDeclaration, VariableDeclarationKind,
    },
    diagnostic::{Diagnostic, Position, Span},
    lexer::{self, Keyword, Operator, Punctuation, Token, TokenKind},
};

/// 从 UTF-8 源码完成词法分析和语法分析。
pub fn parse(file: impl Into<String>, source: &str) -> Result<Program, Vec<Diagnostic>> {
    let file = file.into();
    let tokens = lexer::lex(file.clone(), source)?;
    parse_tokens(file, &tokens)
}

/// 从已有词法单元构造 AST。
pub fn parse_tokens(file: impl Into<String>, tokens: &[Token]) -> Result<Program, Vec<Diagnostic>> {
    let file = file.into();
    if tokens.is_empty()
        || !matches!(
            tokens.last().map(|token| &token.kind),
            Some(TokenKind::EndOfFile)
        )
    {
        let position = tokens
            .last()
            .map_or(Position::new(0, 1, 1), |token| token.span.end);
        return Err(vec![Diagnostic::error(
            file,
            "词法单元序列必须以文件结束标记结尾",
            Span::new(position, position),
        )]);
    }
    Parser::new(file, tokens).parse_program()
}

struct Parser<'tokens> {
    file: String,
    tokens: &'tokens [Token],
    current: usize,
    diagnostics: Vec<Diagnostic>,
}

struct ParsedBlock {
    block: Block,
    ends_with_control: bool,
}

impl<'tokens> Parser<'tokens> {
    fn new(file: String, tokens: &'tokens [Token]) -> Self {
        Self {
            file,
            tokens,
            current: 0,
            diagnostics: Vec::new(),
        }
    }

    fn parse_program(mut self) -> Result<Program, Vec<Diagnostic>> {
        let start = self.current_span().start;
        let mut items = Vec::new();

        while !self.at_end() {
            if self.consume_paragraph_end() {
                continue;
            }

            let result = if self.at_keyword(Keyword::DefineFunction) {
                self.parse_function_declaration_or_definition()
            } else if self.at_keyword(Keyword::ImplementFunction) {
                self.parse_function_implementation()
            } else {
                self.parse_anonymous_function()
            };

            match result {
                Ok(item) => items.push(item),
                Err(diagnostic) => {
                    self.diagnostics.push(diagnostic);
                    self.synchronize_line();
                }
            }
        }

        let end = self.current_span().end;
        let program = Program::new(items, Span::new(start, end));
        if self.diagnostics.is_empty() {
            Ok(program)
        } else {
            Err(self.diagnostics)
        }
    }

    fn parse_function_declaration_or_definition(&mut self) -> ParseResult<TopLevel> {
        let start = self.current_span().start;
        let signature = self.parse_function_signature()?;
        self.expect_punctuation(Punctuation::FullStop, "函数头后必须使用中文句号“。”")?;

        if self.at_paragraph_end() || self.at_end() {
            self.consume_paragraph_end();
            let span = Span::new(start, self.previous_end());
            return Ok(Spanned::new(
                TopLevelKind::FunctionDeclaration(signature),
                span,
            ));
        }

        let body = self.parse_function_body_after_header()?;
        let span = Span::new(start, body.span.end);
        Ok(Spanned::new(
            TopLevelKind::FunctionDefinition { signature, body },
            span,
        ))
    }

    fn parse_function_signature(&mut self) -> ParseResult<FunctionSignature> {
        let start = self
            .expect_keyword(Keyword::DefineFunction, "函数声明必须以“定义函数”开始")?
            .span
            .start;
        let name = self.parse_identifier("“定义函数”后需要函数名")?;
        let mut parameters = Vec::new();
        let mut return_type = None;
        let mut return_dimensions = None;

        if self.consume_punctuation(Punctuation::Comma) {
            if self.consume_keyword(Keyword::ArgumentsAre) {
                parameters.push(self.parse_parameter()?);
                while self.consume_punctuation(Punctuation::ArgumentSeparator) {
                    parameters.push(self.parse_parameter()?);
                }
                if self.consume_punctuation(Punctuation::Comma) {
                    self.expect_keyword(Keyword::Return, "函数参数后只允许“返回……类型”子句")?;
                    let (ty, dimensions) = self.parse_return_type()?;
                    return_type = Some(ty);
                    return_dimensions = dimensions;
                }
            } else if self.consume_keyword(Keyword::Return) {
                let (ty, dimensions) = self.parse_return_type()?;
                return_type = Some(ty);
                return_dimensions = dimensions;
            } else {
                return Err(self.error_current("函数头逗号后需要“参数为”或“返回”"));
            }
        }

        Ok(FunctionSignature {
            name,
            parameters,
            return_type,
            return_dimensions,
            span: Span::new(start, self.previous_end()),
        })
    }

    fn parse_parameter(&mut self) -> ParseResult<Parameter> {
        let value_type = self.parse_type("形参需要类型")?;
        let start = value_type.span.start;
        let name = self.parse_identifier("形参类型后需要名称")?;
        let span = Span::new(start, name.span.end);
        Ok(Spanned::new(ParameterKind { value_type, name }, span))
    }

    fn parse_return_type(&mut self) -> ParseResult<(TypeNode, Option<Vec<ArrayLength>>)> {
        let dimensions = if self.at_keyword(Keyword::LengthIs) {
            Some(self.parse_dimensions()?)
        } else {
            None
        };
        let value_type = self.parse_type("“返回”后需要返回类型")?;
        if dimensions.is_some() {
            self.expect_keyword(Keyword::Array, "数组返回类型需要“数组”")?;
        }
        self.expect_keyword(Keyword::Type, "返回类型后需要“类型”")?;
        Ok((value_type, dimensions))
    }

    fn parse_function_body_after_header(&mut self) -> ParseResult<FunctionBody> {
        self.parse_body("函数体")
    }

    fn parse_function_implementation(&mut self) -> ParseResult<TopLevel> {
        let start = self
            .expect_keyword(Keyword::ImplementFunction, "函数实现必须以“实现函数”开始")?
            .span
            .start;
        let name = self.parse_identifier("“实现函数”后需要函数名")?;
        self.expect_punctuation(Punctuation::FullStop, "函数实现头后必须使用中文句号“。”")?;
        let body = self.parse_function_body_after_header()?;
        let span = Span::new(start, body.span.end);
        Ok(Spanned::new(
            TopLevelKind::FunctionImplementation { name, body },
            span,
        ))
    }

    fn parse_anonymous_function(&mut self) -> ParseResult<TopLevel> {
        let start = self.current_span().start;
        let body = self.parse_body("匿名函数")?;
        let span = Span::new(start, body.span.end);
        Ok(Spanned::new(TopLevelKind::AnonymousFunction(body), span))
    }

    /// 解析一个由空白行或文件末尾结束的源码段落。
    fn parse_body(&mut self, description: &str) -> ParseResult<FunctionBody> {
        let start = self.current_span().start;
        let mut blocks = Vec::new();

        loop {
            if self.at_paragraph_end() || self.at_end() {
                return Err(self.error_current(format!("{description}不能为空")));
            }

            let parsed = self.parse_code_block(true)?;
            blocks.push(parsed.block);
            self.expect_punctuation(Punctuation::FullStop, "代码块末尾必须使用中文句号“。”")?;

            if self.consume_paragraph_end() || self.at_end() {
                break;
            }

            // 同一段落中的下一个句号代码块。
        }

        Ok(FunctionBody {
            blocks,
            span: Span::new(start, self.previous_end()),
        })
    }

    /// 解析代码块内容。`period_is_boundary` 表示句号应留给调用方。
    fn parse_code_block(&mut self, period_is_boundary: bool) -> ParseResult<ParsedBlock> {
        let start = self.current_span().start;
        let mut statements = Vec::new();
        let mut ends_with_control;

        loop {
            let statement = self.parse_statement()?;
            ends_with_control = statement_is_control(&statement.kind);
            statements.push(statement);

            if self.is_branch_separator_ahead() {
                break;
            }
            if (period_is_boundary && self.at_punctuation(Punctuation::FullStop))
                || self.at_paragraph_end()
                || self.at_end()
            {
                break;
            }

            if self.at_punctuation(Punctuation::Comma) {
                if ends_with_control {
                    break;
                }
                self.advance();
                if self.is_block_end() {
                    return Err(self.error_current("中文逗号“，”后需要语句"));
                }
                continue;
            }

            if self.at_punctuation(Punctuation::Semicolon) {
                if !ends_with_control {
                    break;
                }
                if self.next_is_block_end() {
                    return Err(self.error_current("中文分号“；”后需要外层语句"));
                }
                self.advance();
                continue;
            }

            break;
        }

        let end = statements
            .last()
            .map_or(start, |statement| statement.span.end);
        Ok(ParsedBlock {
            block: Block {
                statements,
                span: Span::new(start, end),
            },
            ends_with_control,
        })
    }

    fn parse_statement(&mut self) -> ParseResult<Statement> {
        let start = self.current_span().start;
        let kind = if self.at_keyword(Keyword::Define) {
            self.parse_variable_declaration()?
        } else if self.at_keyword(Keyword::ExternalVariable) {
            self.parse_external_variable_declaration()?
        } else if self.at_keyword(Keyword::DeleteVariable) {
            self.advance();
            StatementKind::DeleteVariable {
                name: self.parse_identifier("“删除变量”后需要变量名")?,
            }
        } else if self.at_keyword(Keyword::DeleteFunction) {
            self.advance();
            StatementKind::DeleteFunction {
                name: self.parse_identifier("“删除函数”后需要函数名")?,
            }
        } else if self.at_keyword(Keyword::Assign) {
            self.parse_assignment()?
        } else if self.at_keyword(Keyword::ImmediateOutput) {
            self.parse_immediate_output()?
        } else if self.at_keyword(Keyword::Output) {
            self.parse_output()?
        } else if self.at_keyword(Keyword::Prompt)
            || self.at_keyword(Keyword::Input)
            || self.at_keyword(Keyword::InputMultiline)
        {
            self.parse_input()?
        } else if self.at_keyword(Keyword::Break) {
            self.advance();
            StatementKind::Break
        } else if self.at_keyword(Keyword::Continue) {
            self.advance();
            StatementKind::Continue
        } else if self.at_keyword(Keyword::Return) {
            self.advance();
            StatementKind::Return {
                value: self.parse_expression()?,
            }
        } else if self.at_keyword(Keyword::EndProgram) {
            self.parse_end_program()?
        } else if self.at_keyword(Keyword::CallFunction) {
            StatementKind::FunctionCall(self.parse_function_call()?)
        } else if self.at_condition_leader() {
            self.parse_condition_or_loop()?
        } else if self.at_keyword(Keyword::InfiniteLoop) {
            self.parse_infinite_loop()?
        } else if self.at_identifier() && self.next_is_mutation_keyword() {
            self.parse_mutation()?
        } else {
            StatementKind::Expression(self.parse_expression()?)
        };

        Ok(Spanned::new(kind, Span::new(start, self.previous_end())))
    }

    fn parse_variable_declaration(&mut self) -> ParseResult<StatementKind> {
        self.expect_keyword(Keyword::Define, "变量声明必须以“定义”开始")?;
        let mut declarations = vec![self.parse_variable_declaration_item()?];
        while self.consume_punctuation(Punctuation::ArgumentSeparator) {
            declarations.push(self.parse_variable_declaration_item()?);
        }
        Ok(StatementKind::VariableDeclaration { declarations })
    }

    fn parse_variable_declaration_item(&mut self) -> ParseResult<VariableDeclaration> {
        let dimensions = if self.at_keyword(Keyword::LengthIs) {
            Some(self.parse_dimensions()?)
        } else {
            None
        };
        let value_type = self.parse_type("“定义”后需要变量或数组的元素类型")?;
        let start = value_type.span.start;
        let is_constant = if dimensions.is_some() {
            self.expect_keyword(Keyword::Array, "数组元素类型后需要“数组”")?;
            false
        } else {
            if self.consume_keyword(Keyword::Variable) {
                false
            } else if self.consume_keyword(Keyword::Constant) {
                true
            } else {
                return Err(self.error_current("类型后需要“变量”或“常量”"));
            }
        };
        let declaration_kind = if dimensions.is_some() {
            "数组"
        } else if is_constant {
            "常量"
        } else {
            "变量"
        };
        let name = self.parse_declaration_name(declaration_kind)?;
        let initializer = if dimensions.is_none() && self.consume_keyword(Keyword::Equal) {
            Some(self.parse_expression()?)
        } else {
            None
        };
        if is_constant && initializer.is_none() {
            return Err(Diagnostic::error(
                self.file.clone(),
                "常量必须在声明时赋值",
                name.span,
            ));
        }
        let fill_initializer = if dimensions.is_some()
            && self.at_punctuation(Punctuation::Comma)
            && self.next_is_keyword(Keyword::EveryElementIs)
        {
            self.advance();
            self.advance();
            Some(self.parse_expression()?)
        } else {
            None
        };
        Ok(Spanned::new(
            VariableDeclarationKind {
                value_type,
                name,
                initializer,
                is_constant,
                dimensions,
                fill_initializer,
            },
            Span::new(start, self.previous_end()),
        ))
    }

    fn parse_dimensions(&mut self) -> ParseResult<Vec<ArrayLength>> {
        self.expect_keyword(Keyword::LengthIs, "数组声明需要“长度为”")?;
        let mut dimensions = vec![self.parse_positive_length()?];
        while self.consume_punctuation(Punctuation::ArgumentSeparator) {
            dimensions.push(self.parse_positive_length()?);
        }
        self.expect_keyword(Keyword::Of, "数组长度后需要“的”")?;
        if matches!(self.current_token().kind, TokenKind::Integer(_)) {
            let rank_token = self.advance().clone();
            let TokenKind::Integer(rank_text) = rank_token.kind else {
                unreachable!()
            };
            let rank = rank_text.parse::<usize>().map_err(|_| {
                Diagnostic::error(self.file.clone(), "数组维数过大", rank_token.span)
            })?;
            self.expect_keyword(Keyword::Dimension, "数组维数后需要“维”")?;
            if rank != dimensions.len() {
                return Err(Diagnostic::error(
                    self.file.clone(),
                    format!("声明为{rank}维，但提供了{}个维度长度", dimensions.len()),
                    rank_token.span,
                ));
            }
        } else if dimensions.len() != 1 {
            return Err(self.error_current("多维数组必须明确写出维数"));
        }
        Ok(dimensions)
    }

    fn parse_positive_length(&mut self) -> ParseResult<ArrayLength> {
        let token = self.advance().clone();
        let kind = match token.kind {
            TokenKind::Integer(text) => {
                let value = text.parse::<usize>().map_err(|_| {
                    Diagnostic::error(self.file.clone(), "数组长度过大", token.span)
                })?;
                if value == 0 {
                    return Err(Diagnostic::error(
                        self.file.clone(),
                        "数组长度必须大于0",
                        token.span,
                    ));
                }
                ArrayLengthKind::Literal(value)
            }
            TokenKind::Identifier(name) => {
                ArrayLengthKind::Constant(Spanned::new(IdentifierKind::Plain(name), token.span))
            }
            TokenKind::QuotedIdentifier(name) => {
                ArrayLengthKind::Constant(Spanned::new(IdentifierKind::Quoted(name), token.span))
            }
            _ => {
                return Err(Diagnostic::error(
                    self.file.clone(),
                    "数组长度必须是正整数字面量或整数常量",
                    token.span,
                ));
            }
        };
        Ok(Spanned::new(kind, token.span))
    }

    fn parse_external_variable_declaration(&mut self) -> ParseResult<StatementKind> {
        self.expect_keyword(Keyword::ExternalVariable, "外界变量声明格式错误")?;
        let mut names = vec![self.parse_identifier("“外界变量”后需要变量名")?];
        while self.consume_punctuation(Punctuation::ArgumentSeparator) {
            names.push(self.parse_identifier("顿号“、”后需要外界变量名")?);
        }
        Ok(StatementKind::ExternalVariableDeclaration { names })
    }

    fn parse_assignment(&mut self) -> ParseResult<StatementKind> {
        self.expect_keyword(Keyword::Assign, "赋值语句必须以“令”开始")?;
        let target = self.parse_name_before_keywords(
            "变量",
            &[Keyword::In, Keyword::Equal],
            "“令”后需要变量名",
        )?;
        if self.consume_keyword(Keyword::In) {
            if self.consume_keyword(Keyword::EveryElementAllEqual) {
                let value = self.parse_expression()?;
                return Ok(StatementKind::ArrayFill {
                    array: target,
                    prefix_indices: Vec::new(),
                    value,
                });
            }
            self.expect_keyword(Keyword::SubscriptIs, "“中”后需要“下标为”或“每个元素都等于”")?;
            let indices = self.parse_index_group()?;
            if self.consume_keyword(Keyword::IndexedEveryElementAllEqual) {
                let value = self.parse_expression()?;
                return Ok(StatementKind::ArrayFill {
                    array: target,
                    prefix_indices: indices,
                    value,
                });
            }
            self.expect_keyword(Keyword::ElementSuffix, "下标组后需要“的元素”")?;
            self.expect_keyword(Keyword::Equal, "数组元素后需要“等于”")?;
            let value = self.parse_expression()?;
            return Ok(StatementKind::ArrayElementAssignment {
                array: target,
                indices,
                value,
            });
        }
        self.expect_keyword(Keyword::Equal, "赋值目标后需要“等于”")?;
        if self.at_punctuation(Punctuation::LeftParen) {
            let initializer = self.parse_array_group()?;
            return Ok(StatementKind::ArrayListAssignment {
                target,
                initializer: Box::new(initializer),
            });
        }
        let first = self.parse_expression()?;
        if !self.consume_punctuation(Punctuation::ArgumentSeparator) {
            return Ok(StatementKind::Assignment {
                target,
                value: first,
            });
        }
        let second = self.parse_expression()?;
        let initializer = if self.at_punctuation(Punctuation::ArgumentSeparator)
            && matches!(
                self.next_token().kind,
                TokenKind::Punctuation(Punctuation::Ellipsis)
            ) {
            self.advance();
            self.advance();
            let expected_last = if self.consume_punctuation(Punctuation::ArgumentSeparator) {
                Some(self.parse_expression()?)
            } else {
                None
            };
            ArrayInitializer::Arithmetic {
                first: Box::new(first),
                second: Box::new(second),
                expected_last: expected_last.map(Box::new),
            }
        } else {
            let mut values = vec![first, second];
            while self.consume_punctuation(Punctuation::ArgumentSeparator) {
                values.push(self.parse_expression()?);
            }
            ArrayInitializer::Flat(values)
        };
        Ok(StatementKind::ArrayListAssignment {
            target,
            initializer: Box::new(initializer),
        })
    }

    fn parse_array_group(&mut self) -> ParseResult<ArrayInitializer> {
        self.expect_punctuation(Punctuation::LeftParen, "分组初始化需要左括号")?;
        if self.at_punctuation(Punctuation::LeftParen) {
            let mut groups = vec![self.parse_array_group()?];
            while self.consume_punctuation(Punctuation::ArgumentSeparator) {
                groups.push(self.parse_array_group()?);
            }
            self.expect_punctuation(Punctuation::RightParen, "分组初始化缺少右括号")?;
            return Ok(ArrayInitializer::Group(groups));
        }
        let first = self.parse_expression()?;
        if !self.consume_punctuation(Punctuation::ArgumentSeparator) {
            self.expect_punctuation(Punctuation::RightParen, "分组初始化缺少右括号")?;
            return Ok(ArrayInitializer::Flat(vec![first]));
        }
        let second = self.parse_expression()?;
        let result = if self.at_punctuation(Punctuation::ArgumentSeparator)
            && matches!(
                self.next_token().kind,
                TokenKind::Punctuation(Punctuation::Ellipsis)
            ) {
            self.advance();
            self.advance();
            let expected_last = if self.consume_punctuation(Punctuation::ArgumentSeparator) {
                Some(self.parse_expression()?)
            } else {
                None
            };
            ArrayInitializer::Arithmetic {
                first: Box::new(first),
                second: Box::new(second),
                expected_last: expected_last.map(Box::new),
            }
        } else {
            let mut values = vec![first, second];
            while self.consume_punctuation(Punctuation::ArgumentSeparator) {
                values.push(self.parse_expression()?);
            }
            ArrayInitializer::Flat(values)
        };
        self.expect_punctuation(Punctuation::RightParen, "分组初始化缺少右括号")?;
        Ok(result)
    }

    fn parse_index_group(&mut self) -> ParseResult<Vec<Expression>> {
        self.expect_punctuation(Punctuation::LeftParen, "“下标为”后需要括号")?;
        if self.at_punctuation(Punctuation::RightParen) {
            return Err(self.error_current("数组下标不能为空"));
        }
        let mut indices = vec![self.parse_expression()?];
        while self.consume_punctuation(Punctuation::Comma)
            || self.consume_punctuation(Punctuation::AsciiComma)
        {
            indices.push(self.parse_expression()?);
        }
        self.expect_punctuation(Punctuation::RightParen, "数组下标缺少右括号")?;
        Ok(indices)
    }

    fn parse_output(&mut self) -> ParseResult<StatementKind> {
        self.expect_keyword(Keyword::Output, "输出语句必须以“输出”开始")?;
        self.consume_punctuation(Punctuation::Colon);
        let mut values = vec![self.parse_expression()?];
        while self.consume_punctuation(Punctuation::ArgumentSeparator) {
            values.push(self.parse_expression()?);
        }
        Ok(StatementKind::Output { values })
    }

    fn parse_immediate_output(&mut self) -> ParseResult<StatementKind> {
        self.expect_keyword(Keyword::ImmediateOutput, "立即输出语句格式错误")?;
        let has_colon = self.consume_punctuation(Punctuation::Colon);
        let values = if self.at_statement_boundary() {
            if has_colon {
                return Err(self.error_current("“立即输出：”后需要输出内容"));
            }
            Vec::new()
        } else {
            let mut values = vec![self.parse_expression()?];
            while self.consume_punctuation(Punctuation::ArgumentSeparator) {
                values.push(self.parse_expression()?);
            }
            values
        };
        Ok(StatementKind::ImmediateOutput { values })
    }

    fn at_statement_boundary(&self) -> bool {
        self.at_punctuation(Punctuation::Comma)
            || self.at_punctuation(Punctuation::FullStop)
            || self.at_punctuation(Punctuation::Semicolon)
            || self.at_paragraph_end()
            || self.at_end()
    }

    fn parse_input(&mut self) -> ParseResult<StatementKind> {
        let prompt = if self.consume_keyword(Keyword::Prompt) {
            let value = self.parse_expression()?;
            self.expect_punctuation(Punctuation::Comma, "输入提示后需要中文逗号“，”")?;
            Some(value)
        } else {
            None
        };
        let multiline = if self.consume_keyword(Keyword::InputMultiline) {
            true
        } else {
            self.expect_keyword(Keyword::Input, "提示后需要“输入”或“输入多行”")?;
            false
        };
        let identifier = self.parse_identifier("输入后需要变量或数组元素")?;
        let target = if self.consume_keyword(Keyword::In) {
            self.expect_keyword(Keyword::SubscriptIs, "数组名后的“中”需要“下标为”")?;
            let indices = self.parse_index_group()?;
            self.expect_keyword(Keyword::ElementSuffix, "数组下标后需要“的元素”")?;
            InputTarget::ArrayElement {
                array: identifier,
                indices,
            }
        } else {
            InputTarget::Variable(identifier)
        };
        Ok(StatementKind::Input {
            prompt,
            target,
            multiline,
        })
    }

    fn parse_end_program(&mut self) -> ParseResult<StatementKind> {
        self.expect_keyword(Keyword::EndProgram, "结束程序语句格式错误")?;
        let exit_code =
            if self.at_punctuation(Punctuation::Comma) && self.next_is_keyword(Keyword::Return) {
                self.advance();
                self.advance();
                Some(self.parse_expression()?)
            } else {
                None
            };
        Ok(StatementKind::EndProgram { exit_code })
    }

    fn parse_function_call(&mut self) -> ParseResult<FunctionCall> {
        self.expect_keyword(Keyword::CallFunction, "函数调用必须以“调用函数”开始")?;
        let callee = self.parse_identifier("“调用函数”后需要函数名")?;
        let mut arguments = Vec::new();
        let mut destination = None;

        if self.at_punctuation(Punctuation::Comma) && self.next_is_keyword(Keyword::ArgumentsAre) {
            self.advance();
            self.advance();
            arguments.push(self.parse_call_argument()?);
            while self.consume_punctuation(Punctuation::ArgumentSeparator) {
                arguments.push(self.parse_call_argument()?);
            }
        }

        if self.at_punctuation(Punctuation::Comma) && self.next_is_keyword(Keyword::AssignTo) {
            self.advance();
            self.advance();
            destination = Some(self.parse_identifier("“赋值给”后需要变量名")?);
        }

        Ok(FunctionCall {
            callee,
            arguments,
            destination,
        })
    }

    fn parse_call_argument(&mut self) -> ParseResult<CallArgument> {
        let start = self.current_span().start;
        let kind = if self.consume_keyword(Keyword::Function) {
            CallArgumentKind::FunctionReference(
                self.parse_identifier("“函数”后需要被引用的函数名")?,
            )
        } else if self.at_literal() {
            CallArgumentKind::Literal(self.parse_literal()?)
        } else if self.at_identifier() {
            CallArgumentKind::Variable(self.parse_identifier("实参需要变量名")?)
        } else {
            return Err(self.error_current("实参只允许字面量、变量或函数引用"));
        };
        Ok(Spanned::new(kind, Span::new(start, self.previous_end())))
    }

    fn parse_mutation(&mut self) -> ParseResult<StatementKind> {
        let target = self.parse_identifier("自增减语句需要变量名")?;
        if self.consume_keyword(Keyword::Increment) {
            Ok(StatementKind::Step {
                target,
                operator: StepOperator::Increment,
            })
        } else if self.consume_keyword(Keyword::Decrement) {
            Ok(StatementKind::Step {
                target,
                operator: StepOperator::Decrement,
            })
        } else if self.consume_keyword(Keyword::Increase) {
            Ok(StatementKind::Adjust {
                target,
                operator: AdjustOperator::Increase,
                value: self.parse_expression()?,
            })
        } else if self.consume_keyword(Keyword::Decrease) {
            Ok(StatementKind::Adjust {
                target,
                operator: AdjustOperator::Decrease,
                value: self.parse_expression()?,
            })
        } else {
            Err(self.error_current("变量名后需要自增、自减、增加或减少"))
        }
    }

    fn parse_condition_or_loop(&mut self) -> ParseResult<StatementKind> {
        self.advance();
        let condition = self.parse_expression()?;
        if self.consume_keyword(Keyword::WhileMarker) {
            self.expect_punctuation(Punctuation::Comma, "循环条件的“时”后需要中文逗号“，”")?;
            self.expect_keyword(Keyword::Loop, "循环条件后需要“循环”")?;
            self.expect_punctuation(Punctuation::Colon, "“循环”后需要中文冒号“：”")?;
            let body = self.parse_code_block(true)?.block;
            return Ok(StatementKind::While { condition, body });
        }

        self.expect_punctuation(Punctuation::Comma, "条件表达式后需要中文逗号“，”")?;
        self.expect_keyword(Keyword::Then, "条件表达式后需要“则”")?;
        let first_start = condition.span.start;
        let first_body = self.parse_code_block(true)?;
        let mut branches = vec![ConditionalBranch {
            condition,
            span: Span::new(first_start, first_body.block.span.end),
            body: first_body.block,
        }];
        let mut previous_ends_with_control = first_body.ends_with_control;
        let mut else_branch = None;

        while self.is_branch_separator_ahead()
            && separator_matches(self.current_punctuation(), previous_ends_with_control)
        {
            self.advance();

            if self.consume_keyword(Keyword::Else) {
                self.expect_punctuation(Punctuation::Comma, "“否则”后需要中文逗号“，”")?;
                else_branch = Some(self.parse_code_block(true)?.block);
                break;
            }

            let branch_start = self.current_span().start;
            if !self.at_else_if_leader() {
                return Err(self.error_current("分支分隔符后需要“再如果”“再若”“再当”或“否则”"));
            }
            self.advance();
            let branch_condition = self.parse_expression()?;
            self.expect_punctuation(Punctuation::Comma, "后续条件表达式后需要中文逗号“，”")?;
            self.expect_keyword(Keyword::Then, "后续条件表达式后需要“则”")?;
            let body = self.parse_code_block(true)?;
            previous_ends_with_control = body.ends_with_control;
            branches.push(ConditionalBranch {
                condition: branch_condition,
                span: Span::new(branch_start, body.block.span.end),
                body: body.block,
            });
        }

        Ok(StatementKind::Conditional(Conditional {
            branches,
            else_branch,
        }))
    }

    fn parse_infinite_loop(&mut self) -> ParseResult<StatementKind> {
        self.expect_keyword(Keyword::InfiniteLoop, "无限循环语句格式错误")?;
        self.expect_punctuation(Punctuation::Colon, "“无限循环”后需要中文冒号“：”")?;
        let body = self.parse_code_block(true)?.block;
        Ok(StatementKind::InfiniteLoop { body })
    }

    fn parse_expression(&mut self) -> ParseResult<Expression> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> ParseResult<Expression> {
        let mut expression = self.parse_and()?;
        while self.consume_keyword(Keyword::Or) {
            let right = self.parse_and()?;
            expression = binary(expression, BinaryOperator::Or, right);
        }
        Ok(expression)
    }

    fn parse_and(&mut self) -> ParseResult<Expression> {
        let mut expression = self.parse_not()?;
        while self.consume_keyword(Keyword::And) {
            let right = self.parse_not()?;
            expression = binary(expression, BinaryOperator::And, right);
        }
        Ok(expression)
    }

    fn parse_not(&mut self) -> ParseResult<Expression> {
        if self.consume_keyword(Keyword::Not) {
            let start = self.previous_span().start;
            let operand = self.parse_comparison()?;
            let span = Span::new(start, operand.span.end);
            Ok(Spanned::new(
                ExpressionKind::Unary {
                    operator: UnaryOperator::Not,
                    operand: Box::new(operand),
                },
                span,
            ))
        } else {
            self.parse_comparison()
        }
    }

    fn parse_comparison(&mut self) -> ParseResult<Expression> {
        let left = self.parse_additive()?;
        let Some(operator) = self.consume_comparison_operator() else {
            return Ok(left);
        };
        let right = self.parse_additive()?;
        Ok(binary(left, operator, right))
    }

    fn parse_additive(&mut self) -> ParseResult<Expression> {
        let mut expression = self.parse_multiplicative()?;
        loop {
            let operator =
                if self.consume_keyword(Keyword::Add) || self.consume_operator(Operator::Add) {
                    Some(BinaryOperator::Add)
                } else if self.consume_keyword(Keyword::Subtract)
                    || self.consume_operator(Operator::Subtract)
                {
                    Some(BinaryOperator::Subtract)
                } else {
                    None
                };
            let Some(operator) = operator else {
                break;
            };
            let right = self.parse_multiplicative()?;
            expression = binary(expression, operator, right);
        }
        Ok(expression)
    }

    fn parse_multiplicative(&mut self) -> ParseResult<Expression> {
        let mut expression = self.parse_unary()?;
        loop {
            let operator = if self.consume_keyword(Keyword::Multiply)
                || self.consume_operator(Operator::Multiply)
            {
                Some(BinaryOperator::Multiply)
            } else if self.consume_keyword(Keyword::Divide)
                || self.consume_operator(Operator::Divide)
            {
                Some(BinaryOperator::Divide)
            } else if self.consume_keyword(Keyword::Remainder)
                || self.consume_operator(Operator::Remainder)
            {
                Some(BinaryOperator::Remainder)
            } else {
                None
            };
            let Some(operator) = operator else {
                break;
            };
            let right = self.parse_unary()?;
            expression = binary(expression, operator, right);
        }
        Ok(expression)
    }

    fn parse_unary(&mut self) -> ParseResult<Expression> {
        let operator = if self.consume_keyword(Keyword::Add) || self.consume_operator(Operator::Add)
        {
            Some(UnaryOperator::Positive)
        } else if self.consume_keyword(Keyword::Subtract)
            || self.consume_operator(Operator::Subtract)
        {
            Some(UnaryOperator::Negative)
        } else {
            None
        };

        let Some(operator) = operator else {
            return self.parse_primary();
        };
        let start = self.previous_span().start;
        let operand = self.parse_primary()?;
        let span = Span::new(start, operand.span.end);
        Ok(Spanned::new(
            ExpressionKind::Unary {
                operator,
                operand: Box::new(operand),
            },
            span,
        ))
    }

    fn parse_primary(&mut self) -> ParseResult<Expression> {
        let start = self.current_span().start;
        if self.at_literal() {
            let literal = self.parse_literal()?;
            return Ok(Spanned::new(
                ExpressionKind::Literal(literal),
                Span::new(start, self.previous_end()),
            ));
        }
        if self.at_identifier() {
            let identifier = self.parse_identifier("表达式需要标识符")?;
            let start = identifier.span.start;
            if self.consume_keyword(Keyword::In) {
                self.expect_keyword(Keyword::SubscriptIs, "数组名后的“中”需要“下标为”")?;
                let indices = self.parse_index_group()?;
                self.expect_keyword(Keyword::ElementSuffix, "数组下标后需要“的元素”")?;
                return Ok(Spanned::new(
                    ExpressionKind::ArrayElement {
                        array: identifier,
                        indices,
                    },
                    Span::new(start, self.previous_end()),
                ));
            }
            let span = identifier.span;
            return Ok(Spanned::new(ExpressionKind::Identifier(identifier), span));
        }
        if self.consume_punctuation(Punctuation::LeftParen) {
            let expression = self.parse_expression()?;
            self.expect_punctuation(Punctuation::RightParen, "表达式缺少右括号")?;
            return Ok(Spanned::new(
                expression.kind,
                Span::new(start, self.previous_end()),
            ));
        }
        Err(self.error_current("需要字面量、标识符或括号表达式"))
    }

    fn parse_literal(&mut self) -> ParseResult<Literal> {
        let token = self.advance().clone();
        match token.kind {
            TokenKind::Integer(value) => Ok(Literal::Integer(value)),
            TokenKind::Float(value) => Ok(Literal::Float(value)),
            TokenKind::StringLiteral(value) => Ok(Literal::String(
                self.parse_string_literal(&value, token.span)?,
            )),
            TokenKind::Keyword(Keyword::True) => Ok(Literal::Boolean(true)),
            TokenKind::Keyword(Keyword::False) => Ok(Literal::Boolean(false)),
            _ => Err(Diagnostic::error(
                self.file.clone(),
                "需要字面量",
                token.span,
            )),
        }
    }

    fn parse_string_literal(&self, value: &str, span: Span) -> ParseResult<StringLiteral> {
        let mut parts = Vec::new();
        let mut offset = 0;
        let mut text = String::new();

        while offset < value.len() {
            if let Some((sequence, decoded)) = lexer::decode_bracket_escape(&value[offset..]) {
                text.push_str(decoded);
                offset += sequence.len();
                continue;
            }

            let character = value[offset..]
                .chars()
                .next()
                .expect("偏移始终位于字符串字符边界");
            if character != '《' {
                text.push(character);
                offset += character.len_utf8();
                continue;
            }

            if !text.is_empty() {
                parts.push(StringPart::Text(std::mem::take(&mut text)));
            }
            let interpolation_start = offset;
            let inner_start = interpolation_start + '《'.len_utf8();
            let (identifier, after) = parse_interpolation_identifier(value, inner_start)
                .ok_or_else(|| Diagnostic::error(self.file.clone(), "字符串插值格式无效", span))?;
            parts.push(StringPart::Interpolation(Spanned::new(identifier, span)));
            offset = after;
        }

        if !text.is_empty() {
            parts.push(StringPart::Text(text));
        }
        Ok(StringLiteral { parts })
    }

    fn consume_comparison_operator(&mut self) -> Option<BinaryOperator> {
        let operator = match &self.current_token().kind {
            TokenKind::Keyword(Keyword::Equal) | TokenKind::Operator(Operator::Equal) => {
                BinaryOperator::Equal
            }
            TokenKind::Keyword(Keyword::NotEqual) | TokenKind::Operator(Operator::NotEqual) => {
                BinaryOperator::NotEqual
            }
            TokenKind::Keyword(Keyword::Greater) | TokenKind::Operator(Operator::Greater) => {
                BinaryOperator::Greater
            }
            TokenKind::Keyword(Keyword::Less) | TokenKind::Operator(Operator::Less) => {
                BinaryOperator::Less
            }
            TokenKind::Keyword(Keyword::GreaterEqual)
            | TokenKind::Operator(Operator::GreaterEqual) => BinaryOperator::GreaterEqual,
            TokenKind::Keyword(Keyword::LessEqual) | TokenKind::Operator(Operator::LessEqual) => {
                BinaryOperator::LessEqual
            }
            _ => return None,
        };
        self.advance();
        Some(operator)
    }

    fn parse_identifier(&mut self, message: &str) -> ParseResult<Identifier> {
        let token = match self.advance_if_identifier() {
            Some(token) => token,
            None => {
                if let TokenKind::Keyword(keyword) = self.current_token().kind {
                    return Err(self.error_current(format!(
                        "当前位置是关键字“{}”，不能直接作为名称；如果它是名称的一部分，请使用中文单引号括起完整名称",
                        keyword.lexeme()
                    )));
                }
                return Err(self.error_current(message));
            }
        };
        let kind = match &token.kind {
            TokenKind::Identifier(name) => IdentifierKind::Plain(name.clone()),
            TokenKind::QuotedIdentifier(name) => IdentifierKind::Quoted(name.clone()),
            _ => return Err(self.error_current(message)),
        };
        Ok(Spanned::new(kind, token.span))
    }

    fn parse_declaration_name(&mut self, declaration_kind: &str) -> ParseResult<Identifier> {
        self.parse_name_before_keywords(declaration_kind, &[Keyword::Equal], "声明后需要名称")
    }

    fn parse_name_before_keywords(
        &mut self,
        name_kind: &str,
        terminators: &[Keyword],
        missing_message: &str,
    ) -> ParseResult<Identifier> {
        let mut index = self.current;
        let mut previous_end = None;
        let mut candidate = String::new();
        let mut first_keyword = None;

        while let Some(token) = self.tokens.get(index) {
            if previous_end.is_some_and(|end| end != token.span.start.offset) {
                break;
            }

            match &token.kind {
                TokenKind::Identifier(part) => candidate.push_str(part),
                TokenKind::Keyword(keyword)
                    if !candidate.is_empty() && terminators.contains(keyword) =>
                {
                    break;
                }
                TokenKind::Keyword(keyword) => {
                    candidate.push_str(keyword.lexeme());
                    first_keyword.get_or_insert((*keyword, token.span));
                }
                _ => break,
            }

            previous_end = Some(token.span.end.offset);
            index += 1;
        }

        if let Some((keyword, span)) = first_keyword {
            return Err(Diagnostic::error(
                self.file.clone(),
                format!(
                    "{name_kind}名称“{candidate}”中包含关键字“{}”，请使用中文单引号写作‘{candidate}’",
                    keyword.lexeme()
                ),
                span,
            ));
        }

        self.parse_identifier(missing_message)
    }

    fn parse_type(&mut self, message: &str) -> ParseResult<TypeNode> {
        let token = self.current_token().clone();
        let kind = match token.kind {
            TokenKind::Keyword(Keyword::IntegerType) => ValueType::Integer,
            TokenKind::Keyword(Keyword::LongIntegerType) => ValueType::LongInteger,
            TokenKind::Keyword(Keyword::FloatType) => ValueType::Float,
            TokenKind::Keyword(Keyword::StringType) => ValueType::String,
            TokenKind::Keyword(Keyword::BooleanType) => ValueType::Boolean,
            _ => return Err(self.error_current(message)),
        };
        self.advance();
        Ok(Spanned::new(kind, token.span))
    }

    fn synchronize_line(&mut self) {
        while !self.at_end() && !self.at_paragraph_end() {
            self.advance();
        }
        self.consume_paragraph_end();
    }

    fn is_branch_separator_ahead(&self) -> bool {
        matches!(
            self.current_punctuation(),
            Some(Punctuation::Comma | Punctuation::Semicolon)
        ) && (self.next_is_else_if_leader() || self.next_is_keyword(Keyword::Else))
    }

    fn at_else_if_leader(&self) -> bool {
        matches!(
            self.current_token().kind,
            TokenKind::Keyword(Keyword::ElseIf | Keyword::ElseIfShort | Keyword::ElseWhen)
        )
    }

    fn next_is_else_if_leader(&self) -> bool {
        matches!(
            self.next_token().kind,
            TokenKind::Keyword(Keyword::ElseIf | Keyword::ElseIfShort | Keyword::ElseWhen)
        )
    }

    fn at_condition_leader(&self) -> bool {
        matches!(
            self.current_token().kind,
            TokenKind::Keyword(Keyword::If | Keyword::IfShort | Keyword::When)
        )
    }

    fn next_is_mutation_keyword(&self) -> bool {
        matches!(
            self.next_token().kind,
            TokenKind::Keyword(
                Keyword::Increment | Keyword::Decrement | Keyword::Increase | Keyword::Decrease
            )
        )
    }

    fn at_literal(&self) -> bool {
        matches!(
            self.current_token().kind,
            TokenKind::Integer(_)
                | TokenKind::Float(_)
                | TokenKind::StringLiteral(_)
                | TokenKind::Keyword(Keyword::True | Keyword::False)
        )
    }

    fn at_identifier(&self) -> bool {
        matches!(
            self.current_token().kind,
            TokenKind::Identifier(_) | TokenKind::QuotedIdentifier(_)
        )
    }

    fn advance_if_identifier(&mut self) -> Option<&'tokens Token> {
        if self.at_identifier() {
            Some(self.advance())
        } else {
            None
        }
    }

    fn is_block_end(&self) -> bool {
        self.at_punctuation(Punctuation::FullStop) || self.at_paragraph_end() || self.at_end()
    }

    fn next_is_block_end(&self) -> bool {
        matches!(
            self.next_token().kind,
            TokenKind::Punctuation(Punctuation::FullStop)
                | TokenKind::ParagraphEnd
                | TokenKind::EndOfFile
        )
    }

    fn current_punctuation(&self) -> Option<Punctuation> {
        match self.current_token().kind {
            TokenKind::Punctuation(punctuation) => Some(punctuation),
            _ => None,
        }
    }

    fn at_punctuation(&self, punctuation: Punctuation) -> bool {
        matches!(
            self.current_token().kind,
            TokenKind::Punctuation(current) if current == punctuation
        )
    }

    fn consume_punctuation(&mut self, punctuation: Punctuation) -> bool {
        if self.at_punctuation(punctuation) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_punctuation(
        &mut self,
        punctuation: Punctuation,
        message: &str,
    ) -> ParseResult<&'tokens Token> {
        if self.at_punctuation(punctuation) {
            Ok(self.advance())
        } else if let (
            Some(Token {
                kind: TokenKind::Identifier(prefix),
                span: prefix_span,
            }),
            Token {
                kind: TokenKind::Keyword(keyword),
                span: keyword_span,
            },
        ) = (
            self.tokens.get(self.current.wrapping_sub(1)),
            self.current_token(),
        ) && prefix_span.end.offset == keyword_span.start.offset
        {
            Err(self.error_current(format!(
                "普通标识符“{prefix}”后紧接关键字“{}”；如果名称是“{prefix}{}”，请使用中文单引号写作‘{prefix}{}’",
                keyword.lexeme(),
                keyword.lexeme(),
                keyword.lexeme()
            )))
        } else {
            Err(self.error_current(message))
        }
    }

    fn at_keyword(&self, keyword: Keyword) -> bool {
        matches!(
            self.current_token().kind,
            TokenKind::Keyword(current) if current == keyword
        )
    }

    fn next_is_keyword(&self, keyword: Keyword) -> bool {
        matches!(
            self.next_token().kind,
            TokenKind::Keyword(current) if current == keyword
        )
    }

    fn consume_keyword(&mut self, keyword: Keyword) -> bool {
        if self.at_keyword(keyword) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_keyword(&mut self, keyword: Keyword, message: &str) -> ParseResult<&'tokens Token> {
        if self.at_keyword(keyword) {
            Ok(self.advance())
        } else {
            Err(self.error_current(message))
        }
    }

    fn consume_operator(&mut self, operator: Operator) -> bool {
        if matches!(
            self.current_token().kind,
            TokenKind::Operator(current) if current == operator
        ) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn at_paragraph_end(&self) -> bool {
        matches!(self.current_token().kind, TokenKind::ParagraphEnd)
    }

    fn consume_paragraph_end(&mut self) -> bool {
        if self.at_paragraph_end() {
            self.advance();
            true
        } else {
            false
        }
    }

    fn at_end(&self) -> bool {
        matches!(self.current_token().kind, TokenKind::EndOfFile)
    }

    fn current_token(&self) -> &'tokens Token {
        &self.tokens[self.current.min(self.tokens.len() - 1)]
    }

    fn next_token(&self) -> &'tokens Token {
        &self.tokens[(self.current + 1).min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> &'tokens Token {
        let index = self.current.min(self.tokens.len() - 1);
        if !matches!(self.tokens[index].kind, TokenKind::EndOfFile) {
            self.current += 1;
        }
        &self.tokens[index]
    }

    fn current_span(&self) -> Span {
        self.current_token().span
    }

    fn previous_span(&self) -> Span {
        if self.current == 0 {
            self.current_span()
        } else {
            self.tokens[self.current - 1].span
        }
    }

    fn previous_end(&self) -> Position {
        self.previous_span().end
    }

    fn error_current(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::error(self.file.clone(), message, self.current_span())
    }
}

type ParseResult<T> = Result<T, Diagnostic>;

fn statement_is_control(statement: &StatementKind) -> bool {
    matches!(
        statement,
        StatementKind::Conditional(_)
            | StatementKind::While { .. }
            | StatementKind::InfiniteLoop { .. }
    )
}

fn separator_matches(separator: Option<Punctuation>, previous_is_control: bool) -> bool {
    matches!(
        (separator, previous_is_control),
        (Some(Punctuation::Comma), false) | (Some(Punctuation::Semicolon), true)
    )
}

fn binary(left: Expression, operator: BinaryOperator, right: Expression) -> Expression {
    let span = Span::new(left.span.start, right.span.end);
    Spanned::new(
        ExpressionKind::Binary {
            left: Box::new(left),
            operator,
            right: Box::new(right),
        },
        span,
    )
}

fn parse_interpolation_identifier(value: &str, start: usize) -> Option<(IdentifierKind, usize)> {
    let remaining = value.get(start..)?;
    if remaining.starts_with('‘') {
        let mut offset = start + '‘'.len_utf8();
        let mut decoded = String::new();
        while offset < value.len() {
            let character = value[offset..].chars().next()?;
            if character == '’' {
                offset += character.len_utf8();
                if decoded.is_empty() || !value[offset..].starts_with('》') {
                    return None;
                }
                return Some((IdentifierKind::Quoted(decoded), offset + '》'.len_utf8()));
            }
            if character == '【' {
                let (sequence, escaped) = lexer::decode_bracket_escape(&value[offset..])?;
                decoded.push_str(escaped);
                offset += sequence.len();
            } else if character == '‘' {
                return None;
            } else {
                decoded.push(character);
                offset += character.len_utf8();
            }
        }
        None
    } else {
        let relative_end = remaining.find('》')?;
        let end = start + relative_end;
        if end == start {
            return None;
        }
        Some((
            IdentifierKind::Plain(value[start..end].to_owned()),
            end + '》'.len_utf8(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(source: &str) -> Program {
        parse("测试.ranyu", source).unwrap_or_else(|diagnostics| {
            panic!("源码应通过解析：{diagnostics:#?}");
        })
    }

    fn anonymous_body(program: &Program, index: usize) -> &FunctionBody {
        match &program.items[index].kind {
            TopLevelKind::AnonymousFunction(body) => body,
            other => panic!("应为匿名函数，实际为 {other:#?}"),
        }
    }

    #[test]
    fn parses_all_repository_examples() {
        for (file, source) in [
            ("hello.ranyu", include_str!("../examples/hello.ranyu")),
            ("if.ranyu", include_str!("../examples/if.ranyu")),
            ("repeat.ranyu", include_str!("../examples/repeat.ranyu")),
            ("function.ranyu", include_str!("../examples/function.ranyu")),
            ("scope.ranyu", include_str!("../examples/scope.ranyu")),
            ("numbers.ranyu", include_str!("../examples/numbers.ranyu")),
            ("string.ranyu", include_str!("../examples/string.ranyu")),
        ] {
            if let Err(diagnostics) = parse(file, source) {
                panic!("{file} 解析失败：{diagnostics:#?}");
            }
        }
    }

    #[test]
    fn groups_paragraph_lines_and_continued_blank_lines() {
        let program = parse_ok(
            "定义整数变量A。\n令A等于1。\n输出A。【续】\n\n【注释：说明】\n\n输出2。\n\n输出3。\n",
        );
        assert_eq!(program.items.len(), 2);

        let continued = anonymous_body(&program, 0);
        assert_eq!(continued.blocks.len(), 4);
        assert!(matches!(
            continued.blocks[0].statements[0].kind,
            StatementKind::VariableDeclaration { .. }
        ));
        assert!(matches!(
            continued.blocks[1].statements[0].kind,
            StatementKind::Assignment { .. }
        ));
        assert!(matches!(
            continued.blocks[2].statements[0].kind,
            StatementKind::Output { .. }
        ));
        assert_eq!(anonymous_body(&program, 1).blocks.len(), 1);
    }

    #[test]
    fn distinguishes_function_declarations_definitions_and_implementations() {
        let program = parse_ok(
            "定义函数F，参数为整数A、浮点数B，返回整数类型。\n\n\
             实现函数F。返回A加1。\n\n\
             定义函数G。输出“完成”。\n",
        );
        assert_eq!(program.items.len(), 3);

        let TopLevelKind::FunctionDeclaration(signature) = &program.items[0].kind else {
            panic!("第一项应为函数声明");
        };
        assert_eq!(signature.parameters.len(), 2);
        assert_eq!(
            signature.return_type.as_ref().map(|node| node.kind),
            Some(ValueType::Integer)
        );
        assert!(matches!(
            program.items[1].kind,
            TopLevelKind::FunctionImplementation { .. }
        ));
        assert!(matches!(
            program.items[2].kind,
            TopLevelKind::FunctionDefinition { .. }
        ));
    }

    #[test]
    fn parses_function_body_beginning_on_a_continued_line() {
        let program = parse_ok("定义函数F，返回整数类型。【续下文】\n返回1。\n");
        let TopLevelKind::FunctionDefinition { body, .. } = &program.items[0].kind else {
            panic!("应为函数定义");
        };
        assert_eq!(body.blocks.len(), 1);
        assert!(matches!(
            body.blocks[0].statements[0].kind,
            StatementKind::Return { .. }
        ));
    }

    #[test]
    fn preserves_expression_precedence_and_normalizes_symbol_operators() {
        let program = parse_ok("输出1+2*3大于等于7并且非假。\n");
        let StatementKind::Output { values } =
            &anonymous_body(&program, 0).blocks[0].statements[0].kind
        else {
            panic!("应为输出语句");
        };
        let value = &values[0];
        let ExpressionKind::Binary {
            operator: BinaryOperator::And,
            left,
            right,
        } = &value.kind
        else {
            panic!("最外层应为逻辑与");
        };
        assert!(matches!(
            left.kind,
            ExpressionKind::Binary {
                operator: BinaryOperator::GreaterEqual,
                ..
            }
        ));
        assert!(matches!(
            right.kind,
            ExpressionKind::Unary {
                operator: UnaryOperator::Not,
                ..
            }
        ));
    }

    #[test]
    fn splits_string_text_and_interpolated_identifiers() {
        let program = parse_ok("输出“甲《结果》乙《‘如【右单引号】果’》”。\n");
        let StatementKind::Output { values } =
            &anonymous_body(&program, 0).blocks[0].statements[0].kind
        else {
            panic!("应为输出语句");
        };
        let value = &values[0];
        let ExpressionKind::Literal(Literal::String(string)) = &value.kind else {
            panic!("应为字符串字面量");
        };
        assert_eq!(string.parts.len(), 4);
        assert!(matches!(
            &string.parts[1],
            StringPart::Interpolation(name) if name.kind.name() == "结果"
        ));
        assert!(matches!(
            &string.parts[3],
            StringPart::Interpolation(name)
                if name.kind == IdentifierKind::Quoted("如’果".to_owned())
        ));
    }

    #[test]
    fn decodes_chinese_string_escapes_without_creating_interpolations() {
        let program = parse_ok("输出“甲【换行】【制表】【【】【】】【《】结果》【”】乙”。\n");
        let StatementKind::Output { values } =
            &anonymous_body(&program, 0).blocks[0].statements[0].kind
        else {
            panic!("应为输出语句");
        };
        let value = &values[0];
        let ExpressionKind::Literal(Literal::String(string)) = &value.kind else {
            panic!("应为字符串字面量");
        };
        assert_eq!(
            string.parts,
            vec![StringPart::Text("甲\n\t【】《结果》”乙".to_owned())]
        );
    }

    #[test]
    fn parses_calls_with_all_allowed_argument_forms() {
        let program = parse_ok("调用函数F，参数为1、A、函数G，赋值给结果。\n");
        let StatementKind::FunctionCall(call) =
            &anonymous_body(&program, 0).blocks[0].statements[0].kind
        else {
            panic!("应为函数调用");
        };
        assert_eq!(call.arguments.len(), 3);
        assert!(matches!(
            call.arguments[0].kind,
            CallArgumentKind::Literal(Literal::Integer(_))
        ));
        assert!(matches!(
            call.arguments[1].kind,
            CallArgumentKind::Variable(_)
        ));
        assert!(matches!(
            call.arguments[2].kind,
            CallArgumentKind::FunctionReference(_)
        ));
        assert_eq!(
            call.destination.as_ref().map(|name| name.kind.name()),
            Some("结果")
        );
    }

    #[test]
    fn parses_output_items_as_one_statement() {
        let program = parse_ok("输出“变量A的值为”、A、“。”。\n");
        let statements = &anonymous_body(&program, 0).blocks[0].statements;
        assert_eq!(statements.len(), 1);
        let StatementKind::Output { values } = &statements[0].kind else {
            panic!("应为输出语句");
        };
        assert_eq!(values.len(), 3);
        assert!(matches!(
            values[0].kind,
            ExpressionKind::Literal(Literal::String(_))
        ));
        assert!(matches!(values[1].kind, ExpressionKind::Identifier(_)));
        assert!(matches!(
            values[2].kind,
            ExpressionKind::Literal(Literal::String(_))
        ));

        let colon_program = parse_ok("输出：“内容”。\n");
        let StatementKind::Output { values } =
            &anonymous_body(&colon_program, 0).blocks[0].statements[0].kind
        else {
            panic!("紧邻冒号形式应为输出语句");
        };
        assert_eq!(values.len(), 1);

        parse_ok("输出 ：“空格”。\n");
        parse_ok("输出【注释：忽略】 ：“注释”。\n");
    }

    #[test]
    fn parses_every_simple_statement_form() {
        let program = parse_ok(
            "定义整数变量A等于1，外界变量B，删除变量A，删除函数F，\
             令A等于2，输出A，A自增，A自减，A增加1，A减少1，\
             调用函数F，返回A，结束程序，返回1。\n",
        );
        let statements = &anonymous_body(&program, 0).blocks[0].statements;
        assert_eq!(statements.len(), 13);
        assert!(matches!(
            &statements[0].kind,
            StatementKind::VariableDeclaration { declarations }
                if declarations[0].kind.initializer.is_some()
        ));
        assert!(matches!(
            statements[1].kind,
            StatementKind::ExternalVariableDeclaration { .. }
        ));
        assert!(matches!(
            statements[6].kind,
            StatementKind::Step {
                operator: StepOperator::Increment,
                ..
            }
        ));
        assert!(matches!(
            statements[8].kind,
            StatementKind::Adjust {
                operator: AdjustOperator::Increase,
                ..
            }
        ));
        assert!(matches!(
            statements[12].kind,
            StatementKind::EndProgram { exit_code: Some(_) }
        ));
    }

    #[test]
    fn parses_batch_variable_and_external_declarations_as_single_statements() {
        let program = parse_ok(
            "定义整数变量A等于1、长整数变量B、字符串变量C，输出A。\n\n\
             定义函数F。外界变量A、B、C，令A等于2。\n\n\
             如果真，则定义整数变量D、字符串变量E；输出D。\n",
        );
        let statements = &anonymous_body(&program, 0).blocks[0].statements;
        assert_eq!(statements.len(), 2);
        let StatementKind::VariableDeclaration { declarations } = &statements[0].kind else {
            panic!("第一条应为批量变量声明");
        };
        assert_eq!(declarations.len(), 3);
        assert_eq!(
            declarations
                .iter()
                .map(|declaration| declaration.kind.name.kind.name())
                .collect::<Vec<_>>(),
            ["A", "B", "C"]
        );

        let TopLevelKind::FunctionDefinition { body, .. } = &program.items[1].kind else {
            panic!("第二项应为函数定义");
        };
        let StatementKind::ExternalVariableDeclaration { names } =
            &body.blocks[0].statements[0].kind
        else {
            panic!("函数体第一条应为批量外界变量声明");
        };
        assert_eq!(
            names
                .iter()
                .map(|name| name.kind.name())
                .collect::<Vec<_>>(),
            ["A", "B", "C"]
        );

        let statements = &anonymous_body(&program, 2).blocks[0].statements;
        assert_eq!(statements.len(), 2);
        let StatementKind::Conditional(conditional) = &statements[0].kind else {
            panic!("第三项第一条应为条件结构");
        };
        assert!(matches!(
            &conditional.branches[0].body.statements[0].kind,
            StatementKind::VariableDeclaration { declarations }
                if declarations.len() == 2
        ));
    }

    #[test]
    fn parses_infinite_loop_and_parenthesized_expression() {
        let program = parse_ok("无限循环：输出（1+2）*3。\n");
        let StatementKind::InfiniteLoop { body } =
            &anonymous_body(&program, 0).blocks[0].statements[0].kind
        else {
            panic!("应为无限循环");
        };
        let StatementKind::Output { values } = &body.statements[0].kind else {
            panic!("循环体应输出表达式");
        };
        let value = &values[0];
        assert!(matches!(
            value.kind,
            ExpressionKind::Binary {
                operator: BinaryOperator::Multiply,
                ..
            }
        ));
    }

    #[test]
    fn uses_semicolon_to_return_from_nested_control_structure() {
        let program = parse_ok(
            "如果A等于1，则如果B等于2，则输出“真”，否则，输出“假”；否则，输出“外层假”。\n",
        );
        let StatementKind::Conditional(outer) =
            &anonymous_body(&program, 0).blocks[0].statements[0].kind
        else {
            panic!("应为外层条件结构");
        };
        assert!(outer.else_branch.is_some());
        assert!(matches!(
            outer.branches[0].body.statements[0].kind,
            StatementKind::Conditional(_)
        ));
    }

    #[test]
    fn parses_loop_body_and_following_outer_block_separately() {
        let program = parse_ok("当i小于10时，循环：输出i，i自增。输出“结束”。\n");
        let body = anonymous_body(&program, 0);
        assert_eq!(body.blocks.len(), 2);
        let StatementKind::While {
            body: loop_body, ..
        } = &body.blocks[0].statements[0].kind
        else {
            panic!("第一块应为循环");
        };
        assert_eq!(loop_body.statements.len(), 2);
        assert!(matches!(
            body.blocks[1].statements[0].kind,
            StatementKind::Output { .. }
        ));
    }

    #[test]
    fn reports_missing_period_and_recovers_at_the_next_line() {
        let diagnostics =
            parse("错误.ranyu", "输出1\n\n输出2\n\n输出3。\n").expect_err("前两段均缺少句号");
        assert_eq!(diagnostics.len(), 2);
        assert_eq!(diagnostics[0].span.start.line, 2);
        assert_eq!(diagnostics[1].span.start.line, 4);
        assert!(diagnostics[0].message.contains("句号"));
    }

    #[test]
    fn suggests_quoted_identifier_when_a_name_contains_a_keyword() {
        let diagnostics = parse(
            "错误.ranyu",
            "定义整数变量候选数等于2、布尔变量质数标记等于假、布尔变量首次输出等于真。\n",
        )
        .expect_err("包含关键字的普通标识符应报错");

        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].span.start.column, 32);
        assert_eq!(
            diagnostics[0].message,
            "变量名称“首次输出”中包含关键字“输出”，请使用中文单引号写作‘首次输出’"
        );
        assert!(!diagnostics[0].message.contains("代码块末尾"));
    }

    #[test]
    fn suggests_quoted_identifier_when_a_name_starts_with_a_keyword() {
        let diagnostics = parse(
            "错误.ranyu",
            "定义整数变量候选数等于2、布尔变量质数标记等于假、布尔变量非首次输出等于真。\n",
        )
        .expect_err("以关键字开头的普通标识符应报错");

        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].span.start.column, 30);
        assert_eq!(
            diagnostics[0].message,
            "变量名称“非首次输出”中包含关键字“非”，请使用中文单引号写作‘非首次输出’"
        );
        assert!(!diagnostics[0].message.contains("声明后需要名称"));
    }

    #[test]
    fn distinguishes_equal_inside_a_name_from_the_assignment_delimiter() {
        for source in [
            "定义布尔变量等于一等于真。\n",
            "定义布尔变量等于一。\n",
            "令等于一等于真。\n",
        ] {
            let diagnostics = parse("错误.ranyu", source).expect_err("名称中的“等于”应报错");
            assert_eq!(diagnostics.len(), 1, "源码：{source}");
            assert_eq!(
                diagnostics[0].message,
                "变量名称“等于一”中包含关键字“等于”，请使用中文单引号写作‘等于一’",
                "源码：{source}"
            );
        }
    }

    #[test]
    fn rejects_wrong_control_separator_and_dangling_continuation() {
        let separator = parse("错误.ranyu", "如果真，则输出1；否则，输出2。\n")
            .expect_err("普通分支后不能使用分号连接否则分支");
        assert!(!separator.is_empty());

        let trailing_semicolon =
            parse("错误.ranyu", "无限循环：跳出循环；\n").expect_err("分号后必须有外层语句");
        assert!(
            trailing_semicolon
                .iter()
                .any(|item| item.message.contains("分号") && item.message.contains("外层语句"))
        );

        let continuation = parse("错误.ranyu", "输出1。【续】\n").expect_err("续行后需要代码");
        assert!(
            continuation
                .iter()
                .any(|item| item.message.contains("后续代码"))
        );
    }

    #[test]
    fn rejects_token_stream_without_eof() {
        let tokens = lexer::lex("a", "输出1。").expect("词法分析应成功");
        let diagnostics =
            parse_tokens("a", &tokens[..tokens.len() - 1]).expect_err("缺少 EOF 应报错");
        assert!(diagnostics[0].message.contains("文件结束标记"));
    }

    #[test]
    fn requires_constant_initializer_and_accepts_constant_array_length() {
        parse_ok("定义整数常量N等于4，定义长度为N的整数数组A。\n");
        let diagnostics =
            parse("错误.ranyu", "定义整数常量N。\n").expect_err("常量缺少初始值应报错");
        assert!(
            diagnostics
                .iter()
                .any(|item| item.message.contains("声明时赋值"))
        );
    }

    #[test]
    fn parses_both_immediate_output_forms_and_rejects_empty_colon_form() {
        parse_ok("立即输出。立即输出“内容”。立即输出：“内容”、1。\n");
        let diagnostics =
            parse("错误.ranyu", "立即输出：。\n").expect_err("冒号后的立即输出内容不能省略");
        assert!(diagnostics[0].message.contains("需要输出内容"));
    }
}
