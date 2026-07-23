//! 然语树遍历解释器。

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, BufRead, Cursor, Write};

use crate::{
    ast::{
        AdjustOperator, ArrayInitializer, BinaryOperator, Block, CallArgumentKind, Conditional,
        Expression, ExpressionKind, FunctionBody, FunctionCall, Identifier, InputTarget, Literal,
        Statement, StatementKind, StepOperator, StringPart, TopLevelKind, UnaryOperator, ValueType,
    },
    diagnostic::{Diagnostic, Span},
    semantic::{CheckedProgram, FunctionId},
};

/// 程序执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionResult {
    pub output: String,
    pub exit_code: i32,
}

/// 运行时值。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Integer(i32),
    LongInteger(i64),
    Float(f64),
    String(String),
    Boolean(bool),
    FunctionReference(FunctionId),
    Array(ArrayValue),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArrayValue {
    pub element_type: ValueType,
    pub dimensions: Vec<usize>,
    pub elements: Vec<Value>,
}

impl fmt::Display for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Integer(value) => write!(formatter, "{value}"),
            Self::LongInteger(value) => write!(formatter, "{value}"),
            Self::Float(value) => write!(formatter, "{value}"),
            Self::String(value) => formatter.write_str(value),
            Self::Boolean(true) => formatter.write_str("真"),
            Self::Boolean(false) => formatter.write_str("假"),
            Self::FunctionReference(id) => write!(formatter, "<函数#{}>", id.0),
            Self::Array(_) => formatter.write_str("<数组>"),
        }
    }
}

#[derive(Debug, Clone)]
struct Variable {
    declared_type: ValueType,
    value: Value,
    is_constant: bool,
}

#[derive(Default)]
struct Frame {
    locals: HashMap<String, Variable>,
    externals: HashSet<String>,
}

enum Flow {
    Next,
    Return(Value),
    Break,
    Continue,
    Exit(i32),
}

/// 执行一份已经通过语义检查的程序。
pub fn interpret(program: &CheckedProgram) -> Result<ExecutionResult, Diagnostic> {
    let mut input = Cursor::new(Vec::<u8>::new());
    let mut output = io::sink();
    interpret_with_io(program, &mut input, &mut output)
}

/// 使用指定输入、输出流执行程序。输出仍同时保留在执行结果中。
pub fn interpret_with_io(
    program: &CheckedProgram,
    input: &mut dyn BufRead,
    writer: &mut dyn Write,
) -> Result<ExecutionResult, Diagnostic> {
    let mut session = InterpreterSession::default();
    session
        .execute(program, 0, input, writer)
        .map(|execution| execution.result)
}

/// 可跨多次执行保留全局变量、数组和函数的解释器会话。
#[derive(Default)]
pub struct InterpreterSession {
    globals: HashMap<String, Variable>,
    active_functions: HashMap<String, FunctionId>,
}

impl InterpreterSession {
    /// 只执行 `first_item` 之后的顶层项目，并保留此前的运行时状态。
    pub(crate) fn execute(
        &mut self,
        program: &CheckedProgram,
        first_item: usize,
        input: &mut dyn BufRead,
        writer: &mut dyn Write,
    ) -> Result<SessionExecution, Diagnostic> {
        Interpreter::new(program, input, writer, self).execute(first_item)
    }

    pub(crate) fn inspect_variable(&self, name: &str) -> Option<String> {
        let variable = self.globals.get(name)?;
        let kind = if variable.is_constant {
            "常量"
        } else if matches!(variable.value, Value::Array(_)) {
            "数组"
        } else {
            "变量"
        };
        Some(format!(
            "{}{kind} {name} = {}",
            value_type_name(variable.declared_type),
            format_repl_value(&variable.value)
        ))
    }

    pub(crate) fn active_function(&self, name: &str) -> Option<FunctionId> {
        self.active_functions.get(name).copied()
    }
}

pub(crate) struct SessionExecution {
    pub result: ExecutionResult,
    pub exited: bool,
}

struct Interpreter<'program, 'io, 'session> {
    checked: &'program CheckedProgram,
    input: &'io mut dyn BufRead,
    writer: &'io mut dyn Write,
    globals: &'session mut HashMap<String, Variable>,
    frames: Vec<Frame>,
    active_functions: &'session mut HashMap<String, FunctionId>,
    output: String,
}

impl<'program, 'io, 'session> Interpreter<'program, 'io, 'session> {
    fn new(
        checked: &'program CheckedProgram,
        input: &'io mut dyn BufRead,
        writer: &'io mut dyn Write,
        session: &'session mut InterpreterSession,
    ) -> Self {
        Self {
            checked,
            input,
            writer,
            globals: &mut session.globals,
            frames: Vec::new(),
            active_functions: &mut session.active_functions,
            output: String::new(),
        }
    }

    fn execute(mut self, first_item: usize) -> Result<SessionExecution, Diagnostic> {
        for item in self.checked.program.items.iter().skip(first_item) {
            let flow = match &item.kind {
                TopLevelKind::AnonymousFunction(body) => self.execute_body(body)?,
                TopLevelKind::FunctionDeclaration(signature)
                | TopLevelKind::FunctionDefinition { signature, .. } => {
                    if let Some(id) = self.checked.declarations.get(&item.span.start.offset) {
                        self.active_functions
                            .insert(signature.name.kind.name().to_owned(), *id);
                    }
                    Flow::Next
                }
                TopLevelKind::FunctionImplementation { .. } => Flow::Next,
            };
            if let Flow::Exit(exit_code) = flow {
                return Ok(SessionExecution {
                    result: ExecutionResult {
                        output: self.output,
                        exit_code,
                    },
                    exited: true,
                });
            }
        }

        Ok(SessionExecution {
            result: ExecutionResult {
                output: self.output,
                exit_code: 0,
            },
            exited: false,
        })
    }

    fn execute_body(&mut self, body: &FunctionBody) -> RuntimeResult<Flow> {
        for block in &body.blocks {
            let flow = self.execute_block(block)?;
            if !matches!(flow, Flow::Next) {
                return Ok(flow);
            }
        }
        Ok(Flow::Next)
    }

    fn execute_block(&mut self, block: &Block) -> RuntimeResult<Flow> {
        for statement in &block.statements {
            let flow = self.execute_statement(statement)?;
            if !matches!(flow, Flow::Next) {
                return Ok(flow);
            }
        }
        Ok(Flow::Next)
    }

    fn execute_statement(&mut self, statement: &Statement) -> RuntimeResult<Flow> {
        match &statement.kind {
            StatementKind::VariableDeclaration { declarations } => {
                for declaration in declarations {
                    let value = if declaration.kind.dimensions.is_some() {
                        let dimensions = self
                            .checked
                            .resolved_dimensions
                            .get(&declaration.span.start.offset)
                            .expect("通过语义检查的数组声明必须已有已解析长度");
                        let fill = if let Some(initializer) = &declaration.kind.fill_initializer {
                            let value = self.evaluate(initializer)?;
                            self.coerce_value(
                                declaration.kind.value_type.kind,
                                value,
                                initializer.span,
                            )?
                        } else {
                            default_value(declaration.kind.value_type.kind)
                        };
                        let count = dimensions
                            .iter()
                            .try_fold(1usize, |total, length| total.checked_mul(*length))
                            .ok_or_else(|| {
                                self.runtime_error(declaration.span, "数组元素总数溢出")
                            })?;
                        Value::Array(ArrayValue {
                            element_type: declaration.kind.value_type.kind,
                            dimensions: dimensions.clone(),
                            elements: vec![fill; count],
                        })
                    } else if let Some(initializer) = &declaration.kind.initializer {
                        let value = self.evaluate(initializer)?;
                        self.coerce_value(
                            declaration.kind.value_type.kind,
                            value,
                            initializer.span,
                        )?
                    } else {
                        default_value(declaration.kind.value_type.kind)
                    };
                    self.current_variables_mut().insert(
                        declaration.kind.name.kind.name().to_owned(),
                        Variable {
                            declared_type: declaration.kind.value_type.kind,
                            value,
                            is_constant: declaration.kind.is_constant,
                        },
                    );
                }
                Ok(Flow::Next)
            }
            StatementKind::ExternalVariableDeclaration { names } => {
                let Some(frame) = self.frames.last_mut() else {
                    return Err(self.runtime_error(statement.span, "外界变量声明缺少函数调用帧"));
                };
                for name in names {
                    frame.externals.insert(name.kind.name().to_owned());
                }
                Ok(Flow::Next)
            }
            StatementKind::DeleteVariable { name } => {
                self.current_variables_mut().remove(name.kind.name());
                Ok(Flow::Next)
            }
            StatementKind::DeleteFunction { name } => {
                self.active_functions.remove(name.kind.name());
                Ok(Flow::Next)
            }
            StatementKind::Assignment { target, value } => {
                let value = self.evaluate(value)?;
                self.assign(target, value)?;
                Ok(Flow::Next)
            }
            StatementKind::ArrayElementAssignment {
                array,
                indices,
                value,
            } => {
                let indices = self.evaluate_indices(indices)?;
                let value = self.evaluate(value)?;
                self.assign_array_element(array, &indices, value)?;
                Ok(Flow::Next)
            }
            StatementKind::ArrayFill {
                array,
                prefix_indices,
                value,
            } => {
                let indices = self.evaluate_indices(prefix_indices)?;
                let value = self.evaluate(value)?;
                self.fill_array(array, &indices, value)?;
                Ok(Flow::Next)
            }
            StatementKind::ArrayListAssignment {
                target,
                initializer,
            } => {
                let current = self.read(target)?;
                let Value::Array(array) = current else {
                    return Err(self.runtime_error(target.span, "整体数组赋值目标不是数组"));
                };
                let elements = self.evaluate_array_initializer(
                    initializer,
                    &array.dimensions,
                    array.element_type,
                    target.span,
                )?;
                self.assign(target, Value::Array(ArrayValue { elements, ..array }))?;
                Ok(Flow::Next)
            }
            StatementKind::Output { values } => {
                for value in values {
                    let value = self.evaluate(value)?;
                    self.write_output(&value.to_string(), statement.span)?;
                }
                Ok(Flow::Next)
            }
            StatementKind::ImmediateOutput { values } => {
                for value in values {
                    let value = self.evaluate(value)?;
                    self.write_output(&value.to_string(), statement.span)?;
                }
                self.flush_output(statement.span)?;
                Ok(Flow::Next)
            }
            StatementKind::Input {
                prompt,
                target,
                multiline,
            } => {
                if let Some(prompt) = prompt {
                    let prompt = self.evaluate(prompt)?.to_string();
                    self.write_output(&prompt, statement.span)?;
                }
                self.flush_output(statement.span)?;
                self.execute_input(target, *multiline, statement.span)?;
                Ok(Flow::Next)
            }
            StatementKind::Step { target, operator } => {
                let current = self.read(target)?;
                let amount = Value::Integer(1);
                let operator = match operator {
                    StepOperator::Increment => BinaryOperator::Add,
                    StepOperator::Decrement => BinaryOperator::Subtract,
                };
                let value = self.evaluate_binary(operator, current, amount, statement.span)?;
                self.assign(target, value)?;
                Ok(Flow::Next)
            }
            StatementKind::Adjust {
                target,
                operator,
                value,
            } => {
                let current = self.read(target)?;
                let amount = self.evaluate(value)?;
                let operator = match operator {
                    AdjustOperator::Increase => BinaryOperator::Add,
                    AdjustOperator::Decrease => BinaryOperator::Subtract,
                };
                let value = self.evaluate_binary(operator, current, amount, statement.span)?;
                self.assign(target, value)?;
                Ok(Flow::Next)
            }
            StatementKind::Break => Ok(Flow::Break),
            StatementKind::Continue => Ok(Flow::Continue),
            StatementKind::FunctionCall(call) => self.execute_call(call, statement.span),
            StatementKind::Return { value } => Ok(Flow::Return(self.evaluate(value)?)),
            StatementKind::EndProgram { exit_code } => {
                let exit_code = if let Some(exit_code) = exit_code {
                    match self.evaluate(exit_code)? {
                        Value::Integer(value) => value,
                        Value::LongInteger(value) => i32::try_from(value).map_err(|_| {
                            self.runtime_error(exit_code.span, "程序退出码超出 i32 范围")
                        })?,
                        _ => {
                            return Err(self.runtime_error(exit_code.span, "程序退出码必须是整数"));
                        }
                    }
                } else {
                    0
                };
                Ok(Flow::Exit(exit_code))
            }
            StatementKind::Expression(expression) => {
                self.evaluate(expression)?;
                Ok(Flow::Next)
            }
            StatementKind::Conditional(conditional) => self.execute_conditional(conditional),
            StatementKind::While { condition, body } => {
                loop {
                    if !self.evaluate_boolean(condition)? {
                        break;
                    }
                    match self.execute_block(body)? {
                        Flow::Next | Flow::Continue => {}
                        Flow::Break => break,
                        flow => return Ok(flow),
                    }
                }
                Ok(Flow::Next)
            }
            StatementKind::InfiniteLoop { body } => {
                loop {
                    match self.execute_block(body)? {
                        Flow::Next | Flow::Continue => {}
                        Flow::Break => break,
                        flow => return Ok(flow),
                    }
                }
                Ok(Flow::Next)
            }
        }
    }

    fn write_output(&mut self, text: &str, span: Span) -> RuntimeResult<()> {
        self.writer
            .write_all(text.as_bytes())
            .map_err(|error| self.runtime_error(span, format!("无法写入标准输出：{error}")))?;
        self.output.push_str(text);
        Ok(())
    }

    fn flush_output(&mut self, span: Span) -> RuntimeResult<()> {
        self.writer
            .flush()
            .map_err(|error| self.runtime_error(span, format!("无法刷新标准输出：{error}")))
    }

    fn execute_input(
        &mut self,
        target: &InputTarget,
        multiline: bool,
        span: Span,
    ) -> RuntimeResult<()> {
        let (value_type, array_indices) = match target {
            InputTarget::Variable(identifier) => {
                let value = self.read(identifier)?;
                if matches!(value, Value::Array(_)) {
                    return Err(self.runtime_error(identifier.span, "输入不能以整个数组为目标"));
                }
                (
                    value_type_of(&value).expect("标量运行时值必须具有基础类型"),
                    None,
                )
            }
            InputTarget::ArrayElement { array, indices } => {
                let indices = self.evaluate_indices(indices)?;
                let value = self.read_array_part(array, &indices)?;
                if matches!(value, Value::Array(_)) {
                    return Err(self.runtime_error(array.span, "输入数组元素必须提供完整下标"));
                }
                (
                    value_type_of(&value).expect("数组基础元素必须具有基础类型"),
                    Some((array, indices)),
                )
            }
        };

        if multiline && value_type != ValueType::String {
            return Err(self.runtime_error(span, "多行输入的目标必须是字符串位置"));
        }

        let value = if multiline {
            let mut text = String::new();
            self.input
                .read_to_string(&mut text)
                .map_err(|error| self.runtime_error(span, format!("无法读取标准输入：{error}")))?;
            Value::String(text.replace("\r\n", "\n"))
        } else {
            let mut text = String::new();
            let bytes = self
                .input
                .read_line(&mut text)
                .map_err(|error| self.runtime_error(span, format!("无法读取标准输入：{error}")))?;
            if bytes == 0 {
                return Err(self.runtime_error(span, "标准输入已经结束"));
            }
            if text.ends_with('\n') {
                text.pop();
                if text.ends_with('\r') {
                    text.pop();
                }
            }
            parse_input_value(value_type, &text)
                .map_err(|message| self.runtime_error(span, message))?
        };

        match target {
            InputTarget::Variable(identifier) => self.assign(identifier, value),
            InputTarget::ArrayElement { .. } => {
                let (array, indices) = array_indices.expect("数组输入目标必须保留已求值下标");
                self.assign_array_element(array, &indices, value)
            }
        }
    }

    fn execute_conditional(&mut self, conditional: &Conditional) -> RuntimeResult<Flow> {
        for branch in &conditional.branches {
            if self.evaluate_boolean(&branch.condition)? {
                return self.execute_block(&branch.body);
            }
        }
        if let Some(else_branch) = &conditional.else_branch {
            self.execute_block(else_branch)
        } else {
            Ok(Flow::Next)
        }
    }

    fn execute_call(&mut self, call: &FunctionCall, span: Span) -> RuntimeResult<Flow> {
        let Some(id) = self
            .checked
            .calls
            .get(&call.callee.span.start.offset)
            .copied()
        else {
            return Err(self.runtime_error(call.callee.span, "函数调用缺少语义绑定"));
        };
        let record = &self.checked.functions[id.0];
        let Some(body) = &record.body else {
            return Err(self.runtime_error(call.callee.span, "调用的函数没有实现"));
        };

        let mut values = Vec::new();
        for argument in &call.arguments {
            let value = match &argument.kind {
                CallArgumentKind::Literal(literal) => {
                    self.evaluate_literal(literal, argument.span)?
                }
                CallArgumentKind::Variable(identifier) => self.read(identifier)?,
                CallArgumentKind::FunctionReference(identifier) => {
                    let Some(reference_id) = self
                        .checked
                        .function_references
                        .get(&identifier.span.start.offset)
                    else {
                        return Err(self.runtime_error(identifier.span, "函数引用缺少语义绑定"));
                    };
                    Value::FunctionReference(*reference_id)
                }
            };
            values.push(value);
        }

        let mut frame = Frame::default();
        for (parameter, value) in record.signature.parameters.iter().zip(values) {
            let value = self.coerce_value(parameter.kind.value_type.kind, value, parameter.span)?;
            frame.locals.insert(
                parameter.kind.name.kind.name().to_owned(),
                Variable {
                    declared_type: parameter.kind.value_type.kind,
                    value,
                    is_constant: false,
                },
            );
        }
        self.frames.push(frame);
        let result = self.execute_body(body);
        self.frames.pop();

        match result? {
            Flow::Return(value) => {
                if let Some(destination) = &call.destination {
                    self.assign(destination, value)?;
                }
                Ok(Flow::Next)
            }
            Flow::Next => Ok(Flow::Next),
            Flow::Exit(code) => Ok(Flow::Exit(code)),
            Flow::Break | Flow::Continue => {
                Err(self.runtime_error(span, "函数调用泄漏了循环控制状态"))
            }
        }
    }

    fn evaluate(&mut self, expression: &Expression) -> RuntimeResult<Value> {
        match &expression.kind {
            ExpressionKind::Literal(literal) => self.evaluate_literal(literal, expression.span),
            ExpressionKind::Identifier(identifier) => self.read(identifier),
            ExpressionKind::ArrayElement { array, indices } => {
                let indices = self.evaluate_indices(indices)?;
                self.read_array_part(array, &indices)
            }
            ExpressionKind::Unary { operator, operand } => {
                if *operator == UnaryOperator::Negative
                    && let ExpressionKind::Literal(Literal::Integer(value)) = &operand.kind
                {
                    return parse_integer_literal(value, true).ok_or_else(|| {
                        self.runtime_error(expression.span, "负整数字面量超出长整数范围")
                    });
                }
                let value = self.evaluate(operand)?;
                match (operator, value) {
                    (
                        UnaryOperator::Positive,
                        value @ (Value::Integer(_) | Value::LongInteger(_) | Value::Float(_)),
                    ) => Ok(value),
                    (UnaryOperator::Negative, Value::Integer(value)) => value
                        .checked_neg()
                        .map(Value::Integer)
                        .ok_or_else(|| self.runtime_error(expression.span, "整数取负溢出")),
                    (UnaryOperator::Negative, Value::LongInteger(value)) => value
                        .checked_neg()
                        .map(Value::LongInteger)
                        .ok_or_else(|| self.runtime_error(expression.span, "长整数取负溢出")),
                    (UnaryOperator::Negative, Value::Float(value)) => Ok(Value::Float(-value)),
                    (UnaryOperator::Not, Value::Boolean(value)) => Ok(Value::Boolean(!value)),
                    _ => Err(self.runtime_error(expression.span, "一元运算的值类型不正确")),
                }
            }
            ExpressionKind::Binary {
                left,
                operator,
                right,
            } => {
                if *operator == BinaryOperator::And {
                    let left = self.evaluate_boolean(left)?;
                    return if left {
                        Ok(Value::Boolean(self.evaluate_boolean(right)?))
                    } else {
                        Ok(Value::Boolean(false))
                    };
                }
                if *operator == BinaryOperator::Or {
                    let left = self.evaluate_boolean(left)?;
                    return if left {
                        Ok(Value::Boolean(true))
                    } else {
                        Ok(Value::Boolean(self.evaluate_boolean(right)?))
                    };
                }
                let left_value = self.evaluate(left)?;
                let right_value = self.evaluate(right)?;
                self.evaluate_binary(*operator, left_value, right_value, expression.span)
            }
        }
    }

    fn evaluate_literal(&mut self, literal: &Literal, span: Span) -> RuntimeResult<Value> {
        match literal {
            Literal::Integer(value) => value
                .parse::<i32>()
                .map(Value::Integer)
                .or_else(|_| value.parse::<i64>().map(Value::LongInteger))
                .map_err(|_| self.runtime_error(span, "整数字面量超出长整数范围")),
            Literal::Float(value) => value
                .parse()
                .map(Value::Float)
                .map_err(|_| self.runtime_error(span, "浮点数字面量超出范围")),
            Literal::Boolean(value) => Ok(Value::Boolean(*value)),
            Literal::String(string) => {
                let mut value = String::new();
                for part in &string.parts {
                    match part {
                        StringPart::Text(text) => value.push_str(text),
                        StringPart::Interpolation(identifier) => {
                            value.push_str(&self.read(identifier)?.to_string());
                        }
                    }
                }
                Ok(Value::String(value))
            }
        }
    }

    fn evaluate_binary(
        &self,
        operator: BinaryOperator,
        left: Value,
        right: Value,
        span: Span,
    ) -> RuntimeResult<Value> {
        use BinaryOperator::{
            Add, Divide, Equal, Greater, GreaterEqual, Less, LessEqual, Multiply, NotEqual,
            Remainder, Subtract,
        };
        match operator {
            Add | Subtract | Multiply | Divide | Remainder => {
                self.numeric_binary(operator, left, right, span)
            }
            Equal | NotEqual => {
                let equal = values_equal(&left, &right);
                Ok(Value::Boolean(if operator == Equal {
                    equal
                } else {
                    !equal
                }))
            }
            Greater | Less | GreaterEqual | LessEqual => {
                let ordering = compare_numeric(left, right)
                    .ok_or_else(|| self.runtime_error(span, "大小比较两侧必须是数值"))?;
                let result = match operator {
                    Greater => ordering == Ordering::Greater,
                    Less => ordering == Ordering::Less,
                    GreaterEqual => ordering != Ordering::Less,
                    LessEqual => ordering != Ordering::Greater,
                    _ => unreachable!("已由外层匹配限制为比较运算"),
                };
                Ok(Value::Boolean(result))
            }
            BinaryOperator::And | BinaryOperator::Or => {
                Err(self.runtime_error(span, "逻辑运算应通过短路求值"))
            }
        }
    }

    fn numeric_binary(
        &self,
        operator: BinaryOperator,
        left: Value,
        right: Value,
        span: Span,
    ) -> RuntimeResult<Value> {
        use BinaryOperator::{Add, Divide, Multiply, Remainder, Subtract};
        match (left, right) {
            (Value::Integer(left), Value::Integer(right)) => {
                if matches!(operator, Divide | Remainder) && right == 0 {
                    return Err(self.runtime_error(span, "除数不能为零"));
                }
                let value = match operator {
                    Add => left.checked_add(right),
                    Subtract => left.checked_sub(right),
                    Multiply => left.checked_mul(right),
                    Divide => left.checked_div(right),
                    Remainder => left.checked_rem(right),
                    _ => None,
                };
                value
                    .map(Value::Integer)
                    .ok_or_else(|| self.runtime_error(span, "整数运算溢出"))
            }
            (Value::Integer(left), Value::LongInteger(right)) => {
                self.long_integer_binary(operator, i64::from(left), right, span)
            }
            (Value::LongInteger(left), Value::Integer(right)) => {
                self.long_integer_binary(operator, left, i64::from(right), span)
            }
            (Value::LongInteger(left), Value::LongInteger(right)) => {
                self.long_integer_binary(operator, left, right, span)
            }
            (left, right) => {
                let (left, right) = numeric_pair(left, right)
                    .ok_or_else(|| self.runtime_error(span, "算术运算两侧必须是数值"))?;
                if matches!(operator, Divide | Remainder) && right == 0.0 {
                    return Err(self.runtime_error(span, "除数不能为零"));
                }
                let value = match operator {
                    Add => left + right,
                    Subtract => left - right,
                    Multiply => left * right,
                    Divide => left / right,
                    Remainder => left % right,
                    _ => unreachable!("已由外层匹配限制为算术运算"),
                };
                if value.is_finite() {
                    Ok(Value::Float(value))
                } else {
                    Err(self.runtime_error(span, "浮点运算结果不是有限数"))
                }
            }
        }
    }

    fn long_integer_binary(
        &self,
        operator: BinaryOperator,
        left: i64,
        right: i64,
        span: Span,
    ) -> RuntimeResult<Value> {
        use BinaryOperator::{Add, Divide, Multiply, Remainder, Subtract};
        if matches!(operator, Divide | Remainder) && right == 0 {
            return Err(self.runtime_error(span, "除数不能为零"));
        }
        let value = match operator {
            Add => left.checked_add(right),
            Subtract => left.checked_sub(right),
            Multiply => left.checked_mul(right),
            Divide => left.checked_div(right),
            Remainder => left.checked_rem(right),
            _ => None,
        };
        value
            .map(Value::LongInteger)
            .ok_or_else(|| self.runtime_error(span, "长整数运算溢出"))
    }

    fn evaluate_boolean(&mut self, expression: &Expression) -> RuntimeResult<bool> {
        match self.evaluate(expression)? {
            Value::Boolean(value) => Ok(value),
            _ => Err(self.runtime_error(expression.span, "条件必须是布尔值")),
        }
    }

    fn evaluate_indices(&mut self, indices: &[Expression]) -> RuntimeResult<Vec<usize>> {
        let mut result = Vec::with_capacity(indices.len());
        for index in indices {
            let value = self.evaluate(index)?;
            let integer = match value {
                Value::Integer(value) => i64::from(value),
                _ => return Err(self.runtime_error(index.span, "数组下标必须是整数")),
            };
            let one_based = usize::try_from(integer)
                .map_err(|_| self.runtime_error(index.span, "数组下标必须大于0"))?;
            if one_based == 0 {
                return Err(self.runtime_error(index.span, "数组下标必须大于0"));
            }
            result.push(one_based);
        }
        Ok(result)
    }

    fn read_array_part(&self, identifier: &Identifier, indices: &[usize]) -> RuntimeResult<Value> {
        let value = self.read(identifier)?;
        let Value::Array(array) = value else {
            return Err(self.runtime_error(identifier.span, "下标访问目标不是数组"));
        };
        let (offset, block, remaining) = array_region(&array, indices)
            .map_err(|message| self.runtime_error(identifier.span, message))?;
        if remaining.is_empty() {
            Ok(array.elements[offset].clone())
        } else {
            Ok(Value::Array(ArrayValue {
                element_type: array.element_type,
                dimensions: remaining,
                elements: array.elements[offset..offset + block].to_vec(),
            }))
        }
    }

    fn assign_array_element(
        &mut self,
        identifier: &Identifier,
        indices: &[usize],
        value: Value,
    ) -> RuntimeResult<()> {
        let current = self.read(identifier)?;
        let Value::Array(array) = current else {
            return Err(self.runtime_error(identifier.span, "赋值目标不是数组"));
        };
        let (offset, _, remaining) = array_region(&array, indices)
            .map_err(|message| self.runtime_error(identifier.span, message))?;
        if !remaining.is_empty() {
            return Err(self.runtime_error(identifier.span, "普通元素赋值必须提供完整下标"));
        }
        let value = self.coerce_value(array.element_type, value, identifier.span)?;
        let variable = self.writable_variable_mut(identifier)?;
        let Value::Array(target) = &mut variable.value else {
            unreachable!()
        };
        target.elements[offset] = value;
        Ok(())
    }

    fn fill_array(
        &mut self,
        identifier: &Identifier,
        indices: &[usize],
        value: Value,
    ) -> RuntimeResult<()> {
        let current = self.read(identifier)?;
        let Value::Array(array) = current else {
            return Err(self.runtime_error(identifier.span, "填充目标不是数组"));
        };
        let (offset, block, remaining) = array_region(&array, indices)
            .map_err(|message| self.runtime_error(identifier.span, message))?;
        if remaining.is_empty() {
            return Err(self.runtime_error(identifier.span, "“每个元素”目标必须是数组或子数组"));
        }
        let value = self.coerce_value(array.element_type, value, identifier.span)?;
        let variable = self.writable_variable_mut(identifier)?;
        let Value::Array(target) = &mut variable.value else {
            unreachable!()
        };
        target.elements[offset..offset + block].fill(value);
        Ok(())
    }

    fn writable_variable_mut(&mut self, identifier: &Identifier) -> RuntimeResult<&mut Variable> {
        let name = identifier.kind.name();
        let is_constant = self
            .frames
            .last()
            .and_then(|frame| frame.locals.get(name))
            .or_else(|| self.globals.get(name))
            .is_some_and(|variable| variable.is_constant);
        if is_constant {
            return Err(Diagnostic::error(
                self.checked.file.clone(),
                format!("常量“{name}”不能修改"),
                identifier.span,
            ));
        }
        let local = self
            .frames
            .last()
            .is_some_and(|frame| frame.locals.contains_key(name));
        let external = self
            .frames
            .last()
            .is_some_and(|frame| frame.externals.contains(name));
        if local {
            return Ok(self
                .frames
                .last_mut()
                .and_then(|frame| frame.locals.get_mut(name))
                .expect("已确认局部变量存在"));
        }
        if (self.frames.is_empty() || external) && self.globals.contains_key(name) {
            return Ok(self.globals.get_mut(name).expect("已确认全局变量存在"));
        }
        let diagnostic = Diagnostic::error(
            self.checked.file.clone(),
            format!("变量“{name}”不可写或在运行时不存在"),
            identifier.span,
        );
        Err(diagnostic)
    }

    fn evaluate_array_initializer(
        &mut self,
        initializer: &ArrayInitializer,
        dimensions: &[usize],
        element_type: ValueType,
        span: Span,
    ) -> RuntimeResult<Vec<Value>> {
        match initializer {
            ArrayInitializer::Flat(values) => {
                let expected = dimensions.iter().product::<usize>();
                if values.len() != expected {
                    return Err(self.runtime_error(
                        span,
                        format!("数组需要{expected}个元素，但提供了{}个", values.len()),
                    ));
                }
                let mut result = Vec::with_capacity(expected);
                for expression in values {
                    let value = self.evaluate(expression)?;
                    result.push(self.coerce_value(element_type, value, expression.span)?);
                }
                Ok(result)
            }
            ArrayInitializer::Group(groups) => {
                let Some((&length, rest)) = dimensions.split_first() else {
                    return Err(self.runtime_error(span, "分组初始化层数超过数组维数"));
                };
                if groups.len() != length {
                    return Err(self.runtime_error(
                        span,
                        format!("当前维需要{length}个分组，但提供了{}个", groups.len()),
                    ));
                }
                let mut result = Vec::new();
                for group in groups {
                    result.extend(self.evaluate_array_initializer(
                        group,
                        rest,
                        element_type,
                        span,
                    )?);
                }
                Ok(result)
            }
            ArrayInitializer::Arithmetic {
                first,
                second,
                expected_last,
            } => {
                let count = dimensions.iter().product::<usize>();
                let first_value = self.evaluate(first)?;
                let second_value = self.evaluate(second)?;
                let a = integer_value(&first_value)
                    .ok_or_else(|| self.runtime_error(first.span, "等差数列边界值必须是整数"))?;
                let b = integer_value(&second_value)
                    .ok_or_else(|| self.runtime_error(second.span, "等差数列边界值必须是整数"))?;
                let difference = b
                    .checked_sub(a)
                    .ok_or_else(|| self.runtime_error(span, "等差数列公差溢出"))?;
                let mut result = Vec::with_capacity(count);
                for index in 0..count {
                    let value = a
                        .checked_add(
                            difference
                                .checked_mul(index as i64)
                                .ok_or_else(|| self.runtime_error(span, "等差数列生成时溢出"))?,
                        )
                        .ok_or_else(|| self.runtime_error(span, "等差数列生成时溢出"))?;
                    result.push(match element_type {
                        ValueType::Integer => Value::Integer(
                            i32::try_from(value)
                                .map_err(|_| self.runtime_error(span, "等差数列超出整数范围"))?,
                        ),
                        ValueType::LongInteger => Value::LongInteger(value),
                        _ => {
                            return Err(
                                self.runtime_error(span, "等差数列省略号只支持整数或长整数数组")
                            );
                        }
                    });
                }
                if let Some(expected) = expected_last {
                    let actual = integer_value(&self.evaluate(expected)?)
                        .ok_or_else(|| self.runtime_error(expected.span, "预期末项必须是整数"))?;
                    let generated =
                        integer_value(result.last().expect("数组长度大于0")).expect("生成的是整数");
                    if actual != generated {
                        return Err(self.runtime_error(
                            expected.span,
                            format!("等差数列末项应为{generated}，但指定为{actual}"),
                        ));
                    }
                }
                Ok(result)
            }
        }
    }

    fn read(&self, identifier: &Identifier) -> RuntimeResult<Value> {
        let name = identifier.kind.name();
        if let Some(frame) = self.frames.last()
            && let Some(variable) = frame.locals.get(name)
        {
            return Ok(variable.value.clone());
        }
        self.globals
            .get(name)
            .map(|variable| variable.value.clone())
            .ok_or_else(|| {
                self.runtime_error(identifier.span, format!("变量“{name}”在运行时不存在"))
            })
    }

    fn assign(&mut self, identifier: &Identifier, value: Value) -> RuntimeResult<()> {
        let name = identifier.kind.name();
        if let Some(declared_type) = self
            .frames
            .last()
            .and_then(|frame| frame.locals.get(name))
            .map(|variable| variable.declared_type)
        {
            let current = self
                .frames
                .last()
                .and_then(|frame| frame.locals.get(name))
                .map(|variable| variable.value.clone())
                .expect("已确认变量存在");
            let value = self.coerce_assignment(declared_type, &current, value, identifier.span)?;
            if let Some(variable) = self
                .frames
                .last_mut()
                .and_then(|frame| frame.locals.get_mut(name))
            {
                variable.value = value;
                return Ok(());
            }
        } else if self
            .frames
            .last()
            .is_some_and(|frame| frame.externals.contains(name))
            && let Some(declared_type) = self
                .globals
                .get(name)
                .map(|variable| variable.declared_type)
        {
            let current = self
                .globals
                .get(name)
                .map(|variable| variable.value.clone())
                .expect("已确认变量存在");
            let value = self.coerce_assignment(declared_type, &current, value, identifier.span)?;
            if let Some(variable) = self.globals.get_mut(name) {
                variable.value = value;
                return Ok(());
            }
        } else if self.frames.is_empty()
            && let Some(declared_type) = self
                .globals
                .get(name)
                .map(|variable| variable.declared_type)
        {
            let current = self
                .globals
                .get(name)
                .map(|variable| variable.value.clone())
                .expect("已确认变量存在");
            let value = self.coerce_assignment(declared_type, &current, value, identifier.span)?;
            if let Some(variable) = self.globals.get_mut(name) {
                variable.value = value;
                return Ok(());
            }
        }
        Err(self.runtime_error(
            identifier.span,
            format!("变量“{name}”不可写或在运行时不存在"),
        ))
    }

    fn current_variables_mut(&mut self) -> &mut HashMap<String, Variable> {
        if let Some(frame) = self.frames.last_mut() {
            &mut frame.locals
        } else {
            self.globals
        }
    }

    fn coerce_value(&self, expected: ValueType, value: Value, _span: Span) -> RuntimeResult<Value> {
        match (expected, value) {
            (ValueType::LongInteger, Value::Integer(value)) => {
                Ok(Value::LongInteger(i64::from(value)))
            }
            (ValueType::Float, Value::Integer(value)) => Ok(Value::Float(f64::from(value))),
            (ValueType::Float, Value::LongInteger(value)) => Ok(Value::Float(value as f64)),
            (_, value) => Ok(value),
        }
    }

    fn coerce_assignment(
        &self,
        expected: ValueType,
        current: &Value,
        value: Value,
        span: Span,
    ) -> RuntimeResult<Value> {
        if let Value::Array(array) = current {
            if matches!(value, Value::Array(_)) {
                return Ok(value);
            }
            if array.elements.len() == 1 {
                let element = self.coerce_value(expected, value, span)?;
                let mut result = array.clone();
                result.elements[0] = element;
                return Ok(Value::Array(result));
            }
        }
        self.coerce_value(expected, value, span)
    }

    fn runtime_error(&self, span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic::error(self.checked.file.clone(), message, span)
    }
}

type RuntimeResult<T> = Result<T, Diagnostic>;

fn default_value(value_type: ValueType) -> Value {
    match value_type {
        ValueType::Integer => Value::Integer(0),
        ValueType::LongInteger => Value::LongInteger(0),
        ValueType::Float => Value::Float(0.0),
        ValueType::String => Value::String(String::new()),
        ValueType::Boolean => Value::Boolean(false),
    }
}

fn value_type_of(value: &Value) -> Option<ValueType> {
    match value {
        Value::Integer(_) => Some(ValueType::Integer),
        Value::LongInteger(_) => Some(ValueType::LongInteger),
        Value::Float(_) => Some(ValueType::Float),
        Value::String(_) => Some(ValueType::String),
        Value::Boolean(_) => Some(ValueType::Boolean),
        Value::FunctionReference(_) | Value::Array(_) => None,
    }
}

fn parse_input_value(value_type: ValueType, input: &str) -> Result<Value, String> {
    if value_type == ValueType::String {
        return Ok(Value::String(input.to_owned()));
    }
    let trimmed = input.trim();
    match value_type {
        ValueType::Integer if is_input_integer(trimmed) => {
            trimmed.parse::<i32>().map(Value::Integer).map_err(|_| {
                format!(
                    "输入“{}”超出整数范围（-2147483648至2147483647）",
                    input.escape_debug()
                )
            })
        }
        ValueType::LongInteger if is_input_integer(trimmed) => {
            trimmed.parse::<i64>().map(Value::LongInteger).map_err(|_| {
                format!(
                    "输入“{}”超出长整数范围（-9223372036854775808至9223372036854775807）",
                    input.escape_debug()
                )
            })
        }
        ValueType::Float if is_input_number(trimmed) => trimmed
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(Value::Float)
            .ok_or_else(|| format!("输入“{}”超出浮点数有限范围", input.escape_debug())),
        ValueType::Boolean => parse_input_boolean(trimmed)
            .map(Value::Boolean)
            .ok_or_else(|| {
                format!(
                    "无法将输入“{}”转换为布尔值；请输入“真”“假”“true”“false”“T”或“F”",
                    input.escape_debug()
                )
            }),
        ValueType::String => unreachable!(),
        _ => Err(format!(
            "无法将输入“{}”转换为{}",
            input.escape_debug(),
            value_type_name(value_type)
        )),
    }
}

fn parse_input_boolean(input: &str) -> Option<bool> {
    if input == "真" || input.eq_ignore_ascii_case("true") || input.eq_ignore_ascii_case("t") {
        Some(true)
    } else if input == "假"
        || input.eq_ignore_ascii_case("false")
        || input.eq_ignore_ascii_case("f")
    {
        Some(false)
    } else {
        None
    }
}

fn is_input_integer(input: &str) -> bool {
    let digits = input.strip_prefix('-').unwrap_or(input);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_input_number(input: &str) -> bool {
    let number = input.strip_prefix('-').unwrap_or(input);
    if let Some((integer, fraction)) = number.split_once('.') {
        !integer.is_empty()
            && !fraction.is_empty()
            && !fraction.contains('.')
            && integer.bytes().all(|byte| byte.is_ascii_digit())
            && fraction.bytes().all(|byte| byte.is_ascii_digit())
    } else {
        is_input_integer(input)
    }
}

const fn value_type_name(value_type: ValueType) -> &'static str {
    match value_type {
        ValueType::Integer => "整数",
        ValueType::LongInteger => "长整数",
        ValueType::Float => "浮点数",
        ValueType::String => "字符串",
        ValueType::Boolean => "布尔",
    }
}

fn format_repl_value(value: &Value) -> String {
    match value {
        Value::Array(array) => format_array_elements(&array.elements, &array.dimensions),
        Value::String(value) => format!("“{value}”"),
        value => value.to_string(),
    }
}

fn format_array_elements(elements: &[Value], dimensions: &[usize]) -> String {
    let Some((&length, remaining)) = dimensions.split_first() else {
        return "[]".to_owned();
    };
    let chunk_size = remaining.iter().product::<usize>();
    let values = (0..length)
        .map(|index| {
            let start = index * chunk_size;
            if remaining.is_empty() {
                format_repl_value(&elements[start])
            } else {
                format_array_elements(&elements[start..start + chunk_size], remaining)
            }
        })
        .collect::<Vec<_>>();
    format!("[{}]", values.join("、"))
}

fn integer_value(value: &Value) -> Option<i64> {
    match value {
        Value::Integer(value) => Some(i64::from(*value)),
        Value::LongInteger(value) => Some(*value),
        _ => None,
    }
}

fn array_region(
    array: &ArrayValue,
    indices: &[usize],
) -> Result<(usize, usize, Vec<usize>), String> {
    if indices.len() > array.dimensions.len() {
        return Err(format!(
            "数组是{}维，但提供了{}个下标",
            array.dimensions.len(),
            indices.len()
        ));
    }
    let mut prefix = 0usize;
    for (axis, (&index, &length)) in indices.iter().zip(&array.dimensions).enumerate() {
        if index == 0 || index > length {
            return Err(format!(
                "第{}维下标{index}越界，合法范围为1至{length}",
                axis + 1
            ));
        }
        prefix = prefix
            .checked_mul(length)
            .and_then(|value| value.checked_add(index - 1))
            .ok_or_else(|| "数组偏移量溢出".to_owned())?;
    }
    let remaining = array.dimensions[indices.len()..].to_vec();
    let block = remaining.iter().product::<usize>();
    Ok((prefix * block, block, remaining))
}

fn parse_integer_literal(value: &str, negative: bool) -> Option<Value> {
    let magnitude = value.parse::<i128>().ok()?;
    let value = if negative {
        magnitude.checked_neg()?
    } else {
        magnitude
    };
    if let Ok(value) = i32::try_from(value) {
        Some(Value::Integer(value))
    } else {
        i64::try_from(value).ok().map(Value::LongInteger)
    }
}

fn numeric_pair(left: Value, right: Value) -> Option<(f64, f64)> {
    Some((as_float(left)?, as_float(right)?))
}

fn compare_numeric(left: Value, right: Value) -> Option<Ordering> {
    match (left, right) {
        (Value::Integer(left), Value::Integer(right)) => Some(left.cmp(&right)),
        (Value::LongInteger(left), Value::LongInteger(right)) => Some(left.cmp(&right)),
        (Value::Integer(left), Value::LongInteger(right)) => Some(i64::from(left).cmp(&right)),
        (Value::LongInteger(left), Value::Integer(right)) => Some(left.cmp(&i64::from(right))),
        (left, right) => as_float(left)?.partial_cmp(&as_float(right)?),
    }
}

fn as_float(value: Value) -> Option<f64> {
    match value {
        Value::Integer(value) => Some(f64::from(value)),
        Value::LongInteger(value) => Some(value as f64),
        Value::Float(value) => Some(value),
        _ => None,
    }
}

fn values_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Integer(left), Value::Integer(right)) => left == right,
        (Value::LongInteger(left), Value::LongInteger(right)) => left == right,
        (Value::Integer(left), Value::LongInteger(right)) => i64::from(*left) == *right,
        (Value::LongInteger(left), Value::Integer(right)) => *left == i64::from(*right),
        (Value::Float(left), Value::Float(right)) => left == right,
        (Value::Integer(left), Value::Float(right)) => f64::from(*left) == *right,
        (Value::Float(left), Value::Integer(right)) => *left == f64::from(*right),
        (Value::LongInteger(left), Value::Float(right)) => *left as f64 == *right,
        (Value::Float(left), Value::LongInteger(right)) => *left == *right as f64,
        (Value::String(left), Value::String(right)) => left == right,
        (Value::Boolean(left), Value::Boolean(right)) => left == right,
        (Value::FunctionReference(left), Value::FunctionReference(right)) => left == right,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor, Write};

    use crate::{run, run_with_io};

    fn run_ok(source: &str) -> super::ExecutionResult {
        run("执行测试.ranyu", source)
            .unwrap_or_else(|diagnostics| panic!("程序应成功执行：{diagnostics:#?}"))
    }

    fn run_with_input(source: &str, input: &str) -> (super::ExecutionResult, String) {
        let mut input = Cursor::new(input.as_bytes());
        let mut output = Vec::new();
        let result = run_with_io("输入测试.ranyu", source, &mut input, &mut output)
            .unwrap_or_else(|diagnostics| panic!("程序应成功执行：{diagnostics:#?}"));
        (result, String::from_utf8(output).expect("输出应为 UTF-8"))
    }

    #[derive(Default)]
    struct ObservedWriter {
        bytes: Vec<u8>,
        flushes: usize,
    }

    impl Write for ObservedWriter {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushes += 1;
            Ok(())
        }
    }

    #[test]
    fn immediately_outputs_or_only_flushes_and_all_inputs_flush() {
        let mut input = Cursor::new("内容\n".as_bytes());
        let mut output = ObservedWriter::default();
        let result = run_with_io(
            "输入测试.ranyu",
            "定义字符串变量A。\n\n\
             输出“普通”，立即输出“立即”，立即输出，输入A，输出A。\n",
            &mut input,
            &mut output,
        )
        .expect("程序应成功");
        assert_eq!(result.output, "普通立即内容");
        assert_eq!(String::from_utf8(output.bytes).unwrap(), result.output);
        assert_eq!(output.flushes, 3, "两次立即输出和一次输入都必须刷新");
    }

    #[test]
    fn reads_scalar_values_and_flushes_prompt_output() {
        let (result, written) = run_with_input(
            "定义整数变量A、布尔变量B、字符串变量C。\n\n\
             提示“整数：”，输入A，输入B，输入C，输出A、“|”、B、“|”、C。\n",
            " 42 \n 真 \n  保留空格  \n",
        );
        assert_eq!(result.output, "整数：42|真|  保留空格  ");
        assert_eq!(written, result.output);
    }

    #[test]
    fn accepts_documented_boolean_input_variants() {
        for (input, expected) in [
            ("真\n", "真"),
            ("假\n", "假"),
            ("T\n", "真"),
            ("f\n", "假"),
            ("TRUE\n", "真"),
            ("False\n", "假"),
            ("TrUe\n", "真"),
            ("  false  \n", "假"),
        ] {
            let (result, _) = run_with_input("定义布尔变量A，输入A，输出A。\n", input);
            assert_eq!(result.output, expected, "输入：{input:?}");
        }

        let mut invalid = Cursor::new("yes\n".as_bytes());
        let mut output = Vec::new();
        let error = run_with_io(
            "输入测试.ranyu",
            "定义布尔变量A，输入A。\n",
            &mut invalid,
            &mut output,
        )
        .expect_err("未规定的布尔别名应失败");
        assert!(
            error[0]
                .message
                .contains("请输入“真”“假”“true”“false”“T”或“F”")
        );
    }

    #[test]
    fn reads_complete_array_elements() {
        let (result, _) = run_with_input(
            "定义长度为2的整数数组A。\n\n\
             输入A中下标为（2）的元素，输出A中下标为（2）的元素。\n",
            "9\n",
        );
        assert_eq!(result.output, "9");
    }

    #[test]
    fn reads_multiline_strings_until_eof_and_normalizes_crlf() {
        let (result, _) = run_with_input(
            "定义字符串变量正文、字符串变量剩余等于“原值”。\n\n\
             输入多行正文，输入多行剩余，输出正文、“|”、剩余。\n",
            "甲\r\n乙\r\n",
        );
        assert_eq!(result.output, "甲\n乙\n|");
    }

    #[test]
    fn reports_eof_and_conversion_failures_without_writing() {
        let mut empty = Cursor::new(Vec::<u8>::new());
        let mut output = Vec::new();
        let eof = run_with_io(
            "输入测试.ranyu",
            "定义字符串变量A等于“原值”，输入A。\n",
            &mut empty,
            &mut output,
        )
        .expect_err("立即 EOF 应失败");
        assert!(eof[0].message.contains("标准输入已经结束"));

        let mut invalid = Cursor::new("十二\n".as_bytes());
        let conversion = run_with_io(
            "输入测试.ranyu",
            "定义整数变量A等于10，输入A。\n",
            &mut invalid,
            &mut output,
        )
        .expect_err("无效整数应失败");
        assert!(conversion[0].message.contains("转换为整数"));

        for (source, input, expected) in [
            (
                "定义整数变量A，输入A。\n",
                "213124133213\n",
                "超出整数范围（-2147483648至2147483647）",
            ),
            (
                "定义长整数变量A，输入A。\n",
                "999999999999999999999999\n",
                "超出长整数范围",
            ),
        ] {
            let mut input = Cursor::new(input.as_bytes());
            let error = run_with_io("输入测试.ranyu", source, &mut input, &mut output)
                .expect_err("超出范围的输入应失败");
            assert!(error[0].message.contains(expected), "诊断：{}", error[0]);
        }
    }

    #[test]
    fn initializes_indexes_fills_and_copies_arrays() {
        let result = run_ok(
            "定义长度为2、3的2维整数数组A。\n\n\
             令A等于（（1、2、3）、（4、5、6））。\n\n\
             定义长度为2、3的2维整数数组B，每个元素都是0。\n\n\
             令B等于A。\n\n\
             令B中下标为（1）的每个元素都等于9。\n\n\
             输出A中下标为（1，2）的元素、B中下标为(1,2)的元素、B中下标为（2，3）的元素。\n",
        );
        assert_eq!(result.output, "296");
    }

    #[test]
    fn generates_integer_arithmetic_array_initializers() {
        let result = run_ok(
            "定义长度为5的整数数组A。\n\n\
             令A等于1、3、……、9。\n\n\
             输出A中下标为（1）的元素、A中下标为（5）的元素。\n",
        );
        assert_eq!(result.output, "19");
    }

    #[test]
    fn returns_and_saves_copied_subarrays() {
        let result = run_ok(
            "定义函数取行，返回长度为3的整数数组类型。定义长度为2、3的2维整数数组M，令M等于1、2、3、4、5、6，返回M中下标为（2）的元素。\n\n\
             定义长度为3的整数数组R。\n\n\
             调用函数取行，赋值给R。\n\n\
             输出R中下标为（1）的元素、R中下标为（3）的元素。\n",
        );
        assert_eq!(result.output, "46");
    }

    #[test]
    fn rejects_mismatched_array_copy_and_non_integer_ellipsis() {
        let mismatched = run(
            "执行测试.ranyu",
            "定义长度为2的整数数组A。\n定义长度为3的整数数组B。\n令A等于B。\n",
        )
        .expect_err("异形数组复制应失败");
        assert!(
            mismatched
                .iter()
                .any(|diagnostic| diagnostic.message.contains("类型不兼容"))
        );

        let floating = run(
            "执行测试.ranyu",
            "定义长度为3的浮点数数组A。\n令A等于0.0、0.5、……。\n",
        )
        .expect_err("浮点等差省略号应失败");
        assert!(
            floating
                .iter()
                .any(|diagnostic| diagnostic.message.contains("只支持整数或长整数数组"))
        );
    }

    #[test]
    fn executes_arithmetic_condition_loop_and_interpolation() {
        let result = run_ok(
            "定义整数变量A等于1，A增加2。\n\n\
             当A小于5时，循环：A自增。\n\n\
             如果A等于5，则输出“结果《A》【换行】”，否则，输出“错误【换行】”。\n",
        );
        assert_eq!(result.output, "结果5\n");
        assert_eq!(result.exit_code, 0);
    }

    #[test]
    fn executes_named_function_with_local_scope_and_return_value() {
        let result = run_ok(
            "定义函数求和，参数为整数A、整数B，返回整数类型。\
             定义整数变量结果等于A加B，返回结果。\n\n\
             定义整数变量结果。\n\n\
             调用函数求和，参数为2、3，赋值给结果。\n\n\
             输出“《结果》【换行】”。\n",
        );
        assert_eq!(result.output, "5\n");
    }

    #[test]
    fn executes_recursive_function() {
        let result = run_ok(
            "定义函数计数，参数为整数N，返回整数类型。\
             如果N等于0，则返回0；定义整数变量下一个等于N减1，\
             调用函数计数，参数为下一个，赋值给下一个，返回下一个加1。\n\n\
             定义整数变量结果。\n\n\
             调用函数计数，参数为4，赋值给结果。\n\n\
             输出“《结果》【换行】”。\n",
        );
        assert_eq!(result.output, "4\n");
    }

    #[test]
    fn supports_break_continue_and_short_circuit_logic() {
        let result = run_ok(
            "定义整数变量i等于0。\n\n\
             当i小于5时，循环：i自增，如果i等于2，则继续循环；\
             如果i等于4，则跳出循环；输出“《i》【换行】”。\n\n\
             如果假并且1除以0等于0，则输出“错误【换行】”，否则，输出“完成【换行】”。\n",
        );
        assert_eq!(result.output, "1\n3\n完成\n");
    }

    #[test]
    fn modifies_external_variable_but_preserves_shadowing_local() {
        let result = run_ok(
            "定义整数变量A等于1。\n\n\
             定义函数改。外界变量A。令A等于2。\n\n\
             定义函数影。定义整数变量A等于9，输出“《A》【换行】”。\n\n\
             调用函数改。\n\n\
             调用函数影。\n\n\
             输出“《A》【换行】”。\n",
        );
        assert_eq!(result.output, "9\n2\n");
    }

    #[test]
    fn executes_batch_variable_and_external_declarations() {
        let result = run_ok(
            "定义整数变量A等于1、长整数变量B等于A加1、字符串变量C等于“初始”。\n\n\
             定义函数改。外界变量A、B、C，A增加2，B增加3，令C等于“完成”。\n\n\
             调用函数改。\n\n\
             输出“《A》，《B》，《C》【换行】”。\n",
        );
        assert_eq!(result.output, "3，5，完成\n");
    }

    #[test]
    fn batch_declaration_executes_like_separate_declarations() {
        let batch = run_ok(
            "定义整数变量A等于1、长整数变量B等于A加1、字符串变量C。\n\n\
             输出“《A》，《B》，《C》结束【换行】”。\n",
        );
        let separate = run_ok(
            "定义整数变量A等于1，定义长整数变量B等于A加1，定义字符串变量C。\n\n\
             输出“《A》，《B》，《C》结束【换行】”。\n",
        );
        assert_eq!(batch, separate);
        assert_eq!(batch.output, "1，2，结束\n");
    }

    #[test]
    fn binds_calls_to_redeclaration_after_function_deletion() {
        let result = run_ok(
            "定义函数F。输出“1【换行】”。\n\n\
             调用函数F。\n\n\
             删除函数F。\n\n\
             定义函数F。输出“2【换行】”。\n\n\
             调用函数F。\n",
        );
        assert_eq!(result.output, "1\n2\n");
    }

    #[test]
    fn end_program_stops_all_execution_and_returns_code() {
        let result = run_ok("输出“开始【换行】”。结束程序，返回7。输出“不可达”。\n");
        assert_eq!(result.output, "开始\n");
        assert_eq!(result.exit_code, 7);
    }

    #[test]
    fn output_only_writes_explicit_line_ends() {
        let result = run_ok("输出“甲”，输出“乙【换行】”，输出“丙”。\n");
        assert_eq!(result.output, "甲乙\n丙");
    }

    #[test]
    fn output_items_are_equivalent_to_string_interpolation() {
        let result = run_ok(
            "定义整数变量A等于7。\n\n\
             输出“变量A的值为”、A、“。【换行】”。\n\n\
             输出：“变量A的值为”、A、“。【换行】”。\n\n\
             输出“变量A的值为《A》。【换行】”。\n",
        );
        assert_eq!(
            result.output,
            "变量A的值为7。\n变量A的值为7。\n变量A的值为7。\n"
        );
    }

    #[test]
    fn reports_division_by_zero_without_panicking() {
        let diagnostics = run("运行错误.ranyu", "输出1除以0。\n").expect_err("除零应失败");
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0].message.contains("除数不能为零"));
        assert_eq!(diagnostics[0].span.start.line, 1);
    }

    #[test]
    fn accepts_the_minimum_long_integer_literal_through_unary_minus() {
        let result = run_ok("输出-9223372036854775808，输出“【换行】”。\n");
        assert_eq!(result.output, "-9223372036854775808\n");
    }

    #[test]
    fn distinguishes_integer_and_long_integer_ranges() {
        let result = run_ok(
            "定义整数变量A等于2147483647。\n\n\
             定义长整数变量B等于2147483648。\n\n\
             令B等于B加1，输出A，输出“【换行】”，输出B，输出“【换行】”。\n",
        );
        assert_eq!(result.output, "2147483647\n2147483649\n");

        let type_error = run("类型错误.ranyu", "定义整数变量A等于2147483648。\n")
            .expect_err("长整数字面量不能隐式缩窄为整数");
        assert!(type_error[0].message.contains("类型不兼容"));

        let overflow = run("溢出.ranyu", "输出2147483647加1。\n").expect_err("整数运算应检查溢出");
        assert!(overflow[0].message.contains("整数运算溢出"));
    }

    #[test]
    fn uses_integer_constants_in_expressions_and_array_lengths() {
        let result = run_ok(
            "定义整数常量基数等于2、整数常量长度等于基数乘以3。\n\n\
             定义长度为长度的整数数组A，每个元素都是7。\n\n\
             输出A中下标为（6）的元素。\n",
        );
        assert_eq!(result.output, "7");
    }

    #[test]
    fn executes_all_repository_examples() {
        let cases = [
            (
                "hello.ranyu",
                include_str!("../examples/hello.ranyu"),
                "你好，世界。\n",
            ),
            (
                "if.ranyu",
                include_str!("../examples/if.ranyu"),
                "真。假。\n",
            ),
            (
                "repeat.ranyu",
                include_str!("../examples/repeat.ranyu"),
                "现在i是0。最后i是1。\n",
            ),
            (
                "function.ranyu",
                include_str!("../examples/function.ranyu"),
                "结果是3。结果是2。没有返回值。重新声明后的函数。\n",
            ),
            (
                "scope.ranyu",
                include_str!("../examples/scope.ranyu"),
                "局部变量是2。外部变量是1。修改后的外部变量是2。\n",
            ),
            (
                "numbers.ranyu",
                include_str!("../examples/numbers.ranyu"),
                "整数：2147483647，长整数：2147483649。\n",
            ),
            (
                "string.ranyu",
                include_str!("../examples/string.ranyu"),
                "插值：然语；方括号：【内容】；书名号：《内容》；双引号：“内容”；单引号：‘内容’；制表：\t结束。\n批量输出：然语支持字符串与变量依次拼接。\n",
            ),
        ];

        for (file, source, expected) in cases {
            let result = run(file, source)
                .unwrap_or_else(|diagnostics| panic!("{file} 执行失败：{diagnostics:#?}"));
            assert_eq!(result.output, expected, "{file}");
        }
    }
}
