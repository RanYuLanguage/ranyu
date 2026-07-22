//! 然语抽象语法树。

use crate::diagnostic::Span;

/// 一个带源码区间的 AST 节点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spanned<T> {
    pub kind: T,
    pub span: Span,
}

impl<T> Spanned<T> {
    pub const fn new(kind: T, span: Span) -> Self {
        Self { kind, span }
    }

    /// 保留源码区间并转换节点内容。
    pub fn map<U>(self, transform: impl FnOnce(T) -> U) -> Spanned<U> {
        Spanned {
            kind: transform(self.kind),
            span: self.span,
        }
    }
}

/// 一份完整源文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub items: Vec<TopLevel>,
    pub span: Span,
}

impl Program {
    pub const fn new(items: Vec<TopLevel>, span: Span) -> Self {
        Self { items, span }
    }
}

/// 程序最外层项目。
pub type TopLevel = Spanned<TopLevelKind>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopLevelKind {
    /// 定义后立即执行的匿名函数。
    AnonymousFunction(FunctionBody),
    /// 只有签名、尚无实现的命名函数声明。
    FunctionDeclaration(FunctionSignature),
    /// 同时声明并实现命名函数。
    FunctionDefinition {
        signature: FunctionSignature,
        body: FunctionBody,
    },
    /// 为前面已有的声明提供实现。
    FunctionImplementation {
        name: Identifier,
        body: FunctionBody,
    },
}

/// 命名函数签名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSignature {
    pub name: Identifier,
    pub parameters: Vec<Parameter>,
    pub return_type: Option<TypeNode>,
    /// 数组返回值的各维长度；`None` 表示返回基础值。
    pub return_dimensions: Option<Vec<ArrayLength>>,
    pub span: Span,
}

/// 函数形参。
pub type Parameter = Spanned<ParameterKind>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterKind {
    pub value_type: TypeNode,
    pub name: Identifier,
}

/// 源码中出现的类型。
pub type TypeNode = Spanned<ValueType>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueType {
    Integer,
    LongInteger,
    Float,
    String,
    Boolean,
}

/// 匿名函数或命名函数的主体。
///
/// 每个元素对应一个由中文句号结束的代码块。段落换行与续行标记只在
/// 词法阶段决定主体边界，不需要作为执行期节点保留。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionBody {
    pub blocks: Vec<Block>,
    pub span: Span,
}

/// 一个顺序执行的代码块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub statements: Vec<Statement>,
    pub span: Span,
}

/// 一条语句。
pub type Statement = Spanned<StatementKind>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatementKind {
    VariableDeclaration {
        declarations: Vec<VariableDeclaration>,
    },
    ExternalVariableDeclaration {
        names: Vec<Identifier>,
    },
    DeleteVariable {
        name: Identifier,
    },
    DeleteFunction {
        name: Identifier,
    },
    Assignment {
        target: Identifier,
        value: Expression,
    },
    ArrayElementAssignment {
        array: Identifier,
        indices: Vec<Expression>,
        value: Expression,
    },
    ArrayFill {
        array: Identifier,
        prefix_indices: Vec<Expression>,
        value: Expression,
    },
    ArrayListAssignment {
        target: Identifier,
        initializer: Box<ArrayInitializer>,
    },
    Output {
        values: Vec<Expression>,
    },
    ImmediateOutput {
        values: Vec<Expression>,
    },
    Input {
        prompt: Option<Expression>,
        target: InputTarget,
        multiline: bool,
    },
    Step {
        target: Identifier,
        operator: StepOperator,
    },
    Adjust {
        target: Identifier,
        operator: AdjustOperator,
        value: Expression,
    },
    Break,
    Continue,
    FunctionCall(FunctionCall),
    Return {
        value: Expression,
    },
    EndProgram {
        exit_code: Option<Expression>,
    },
    Expression(Expression),
    Conditional(Conditional),
    While {
        condition: Expression,
        body: Block,
    },
    InfiniteLoop {
        body: Block,
    },
}

/// 输入只能写入普通标量变量或完整下标指定的单个数组元素。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputTarget {
    Variable(Identifier),
    ArrayElement {
        array: Identifier,
        indices: Vec<Expression>,
    },
}

/// 批量变量声明中的一个声明项。
pub type VariableDeclaration = Spanned<VariableDeclarationKind>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableDeclarationKind {
    pub value_type: TypeNode,
    pub name: Identifier,
    pub initializer: Option<Expression>,
    /// 常量必须带初始值，且声明后不可修改。
    pub is_constant: bool,
    /// `Some` 表示数组声明，并保留长度为一的维度。
    pub dimensions: Option<Vec<ArrayLength>>,
    /// “每个元素都是……”声明初始化子句。
    pub fill_initializer: Option<Expression>,
}

/// 数组声明中尚待语义阶段解析的长度。
pub type ArrayLength = Spanned<ArrayLengthKind>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayLengthKind {
    Literal(usize),
    Constant(Identifier),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayInitializer {
    Flat(Vec<Expression>),
    Group(Vec<ArrayInitializer>),
    Arithmetic {
        first: Box<Expression>,
        second: Box<Expression>,
        expected_last: Option<Box<Expression>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepOperator {
    Increment,
    Decrement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdjustOperator {
    Increase,
    Decrease,
}

/// 条件结构，包括初始分支、任意“再……”分支及可选“否则”分支。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conditional {
    pub branches: Vec<ConditionalBranch>,
    pub else_branch: Option<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionalBranch {
    pub condition: Expression,
    pub body: Block,
    pub span: Span,
}

/// 专门语句形式的函数调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionCall {
    pub callee: Identifier,
    pub arguments: Vec<CallArgument>,
    pub destination: Option<Identifier>,
}

/// 函数实参只允许字面量、变量或函数引用。
pub type CallArgument = Spanned<CallArgumentKind>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallArgumentKind {
    Literal(Literal),
    Variable(Identifier),
    FunctionReference(Identifier),
}

/// 表达式。
pub type Expression = Spanned<ExpressionKind>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpressionKind {
    Literal(Literal),
    Identifier(Identifier),
    ArrayElement {
        array: Identifier,
        indices: Vec<Expression>,
    },
    Unary {
        operator: UnaryOperator,
        operand: Box<Expression>,
    },
    Binary {
        left: Box<Expression>,
        operator: BinaryOperator,
        right: Box<Expression>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnaryOperator {
    Positive,
    Negative,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryOperator {
    Or,
    And,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterEqual,
    LessEqual,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
}

/// 字面量。
///
/// 数字暂时保留规范化前的源码文本；语言规范尚未限定整数范围和浮点
/// 精度，因此 AST 不提前选择具体运行时数值类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Literal {
    Integer(String),
    Float(String),
    String(StringLiteral),
    Boolean(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringLiteral {
    pub parts: Vec<StringPart>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StringPart {
    Text(String),
    Interpolation(Identifier),
}

/// 标识符及其是否使用了中文单引号。
pub type Identifier = Spanned<IdentifierKind>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IdentifierKind {
    Plain(String),
    Quoted(String),
}

impl IdentifierKind {
    pub fn name(&self) -> &str {
        match self {
            Self::Plain(name) | Self::Quoted(name) => name,
        }
    }

    pub const fn is_quoted(&self) -> bool {
        matches!(self, Self::Quoted(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::Position;

    fn span(start: usize, end: usize) -> Span {
        Span::new(
            Position::new(start, 1, start + 1),
            Position::new(end, 1, end + 1),
        )
    }

    fn identifier(name: &str, source_span: Span) -> Identifier {
        Spanned::new(IdentifierKind::Plain(name.to_owned()), source_span)
    }

    fn integer(value: &str, source_span: Span) -> Expression {
        Spanned::new(
            ExpressionKind::Literal(Literal::Integer(value.to_owned())),
            source_span,
        )
    }

    #[test]
    fn spanned_map_keeps_the_original_source_range() {
        let original = Spanned::new(1_u8, span(2, 3));
        let mapped = original.map(|value| value.to_string());
        assert_eq!(mapped.kind, "1");
        assert_eq!(mapped.span, span(2, 3));
    }

    #[test]
    fn identifier_exposes_decoded_name_and_quoting() {
        let plain = IdentifierKind::Plain("结果".to_owned());
        let quoted = IdentifierKind::Quoted("如果".to_owned());

        assert_eq!(plain.name(), "结果");
        assert!(!plain.is_quoted());
        assert_eq!(quoted.name(), "如果");
        assert!(quoted.is_quoted());
    }

    #[test]
    fn represents_normalized_expression_tree() {
        let expression = Spanned::new(
            ExpressionKind::Binary {
                left: Box::new(integer("1", span(0, 1))),
                operator: BinaryOperator::Add,
                right: Box::new(Spanned::new(
                    ExpressionKind::Unary {
                        operator: UnaryOperator::Negative,
                        operand: Box::new(integer("2", span(4, 5))),
                    },
                    span(3, 5),
                )),
            },
            span(0, 5),
        );

        let ExpressionKind::Binary {
            operator, right, ..
        } = expression.kind
        else {
            panic!("应构造二元表达式");
        };
        assert_eq!(operator, BinaryOperator::Add);
        assert!(matches!(
            right.kind,
            ExpressionKind::Unary {
                operator: UnaryOperator::Negative,
                ..
            }
        ));
    }

    #[test]
    fn represents_function_call_argument_restrictions() {
        let callback = identifier("回调", span(10, 12));
        let call = FunctionCall {
            callee: identifier("接收回调", span(0, 4)),
            arguments: vec![
                Spanned::new(
                    CallArgumentKind::FunctionReference(callback.clone()),
                    span(8, 12),
                ),
                Spanned::new(
                    CallArgumentKind::Literal(Literal::Boolean(true)),
                    span(13, 14),
                ),
            ],
            destination: Some(identifier("结果", span(18, 20))),
        };

        assert!(matches!(
            call.arguments[0].kind,
            CallArgumentKind::FunctionReference(_)
        ));
        assert_eq!(
            call.destination.as_ref().map(|name| name.kind.name()),
            Some("结果")
        );
    }

    #[test]
    fn represents_top_level_function_with_control_flow_and_interpolation() {
        let condition = Spanned::new(
            ExpressionKind::Identifier(identifier("条件", span(20, 22))),
            span(20, 22),
        );
        let message = Spanned::new(
            ExpressionKind::Literal(Literal::String(StringLiteral {
                parts: vec![
                    StringPart::Text("结果：".to_owned()),
                    StringPart::Interpolation(identifier("结果", span(30, 32))),
                ],
            })),
            span(26, 34),
        );
        let output = Spanned::new(
            StatementKind::Output {
                values: vec![message],
            },
            span(24, 34),
        );
        let branch = ConditionalBranch {
            condition,
            body: Block {
                statements: vec![output],
                span: span(24, 35),
            },
            span: span(20, 35),
        };
        let conditional = Spanned::new(
            StatementKind::Conditional(Conditional {
                branches: vec![branch],
                else_branch: Some(Block {
                    statements: vec![Spanned::new(
                        StatementKind::Return {
                            value: integer("0", span(42, 43)),
                        },
                        span(40, 43),
                    )],
                    span: span(40, 44),
                }),
            }),
            span(18, 44),
        );
        let signature = FunctionSignature {
            name: identifier("显示", span(4, 6)),
            parameters: vec![Spanned::new(
                ParameterKind {
                    value_type: Spanned::new(ValueType::Boolean, span(10, 12)),
                    name: identifier("条件", span(12, 14)),
                },
                span(10, 14),
            )],
            return_type: Some(Spanned::new(ValueType::Integer, span(15, 17))),
            return_dimensions: None,
            span: span(0, 17),
        };
        let program = Program::new(
            vec![Spanned::new(
                TopLevelKind::FunctionDefinition {
                    signature,
                    body: FunctionBody {
                        blocks: vec![Block {
                            statements: vec![conditional],
                            span: span(18, 45),
                        }],
                        span: span(18, 45),
                    },
                },
                span(0, 45),
            )],
            span(0, 45),
        );

        let TopLevelKind::FunctionDefinition { signature, body } = &program.items[0].kind else {
            panic!("应构造函数定义");
        };
        assert_eq!(signature.name.kind.name(), "显示");
        assert_eq!(
            signature.return_type.as_ref().map(|node| node.kind),
            Some(ValueType::Integer)
        );
        assert_eq!(body.blocks[0].statements.len(), 1);
    }
}
