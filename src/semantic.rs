//! 然语语义检查与名称绑定。

use std::collections::{HashMap, HashSet};

use crate::{
    ast::{
        ArrayLength, ArrayLengthKind, BinaryOperator, Block, CallArgumentKind, Conditional,
        Expression, ExpressionKind, FunctionBody, FunctionSignature, Identifier, IdentifierKind,
        InputTarget, Literal, Program, Statement, StatementKind, StringPart, TopLevelKind,
        UnaryOperator, ValueType, VariableDeclaration,
    },
    diagnostic::{Diagnostic, Span},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionId(pub usize);

#[derive(Debug, Clone)]
pub(crate) struct FunctionRecord {
    pub signature: FunctionSignature,
    pub body: Option<FunctionBody>,
}

/// 已通过语义检查、可交给解释器执行的程序。
#[derive(Debug, Clone)]
pub struct CheckedProgram {
    pub program: Program,
    pub(crate) file: String,
    pub(crate) functions: Vec<FunctionRecord>,
    pub(crate) declarations: HashMap<usize, FunctionId>,
    pub(crate) calls: HashMap<usize, FunctionId>,
    pub(crate) function_references: HashMap<usize, FunctionId>,
    pub(crate) resolved_dimensions: HashMap<usize, Vec<usize>>,
}

/// 对 AST 执行名称、类型、作用域和控制流检查。
pub fn analyze(
    file: impl Into<String>,
    program: Program,
) -> Result<CheckedProgram, Vec<Diagnostic>> {
    let mut analyzer = Analyzer::new(file.into());
    analyzer.check_program(&program);
    if analyzer.diagnostics.is_empty() {
        Ok(CheckedProgram {
            program,
            file: analyzer.file,
            functions: analyzer.functions,
            declarations: analyzer.declarations,
            calls: analyzer.calls,
            function_references: analyzer.function_references,
            resolved_dimensions: analyzer.resolved_dimensions,
        })
    } else {
        Err(analyzer.diagnostics)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VariableInfo {
    value_type: ValueType,
    dimensions: Vec<usize>,
    is_constant: bool,
    integer_constant: Option<i64>,
}

impl VariableInfo {
    fn scalar(value_type: ValueType) -> Self {
        Self {
            value_type,
            dimensions: Vec::new(),
            is_constant: false,
            integer_constant: None,
        }
    }
    fn is_scalar(&self) -> bool {
        self.dimensions.is_empty()
    }
}

struct Scope {
    locals: HashMap<String, VariableInfo>,
    externals: HashSet<String>,
    return_type: Option<VariableInfo>,
    in_named_function: bool,
    loop_depth: usize,
}

impl Scope {
    fn anonymous() -> Self {
        Self {
            locals: HashMap::new(),
            externals: HashSet::new(),
            return_type: None,
            in_named_function: false,
            loop_depth: 0,
        }
    }

    fn function(return_type: Option<VariableInfo>) -> Self {
        Self {
            locals: HashMap::new(),
            externals: HashSet::new(),
            return_type,
            in_named_function: true,
            loop_depth: 0,
        }
    }
}

struct Analyzer {
    file: String,
    diagnostics: Vec<Diagnostic>,
    globals: HashMap<String, VariableInfo>,
    active_functions: HashMap<String, FunctionId>,
    functions: Vec<FunctionRecord>,
    declarations: HashMap<usize, FunctionId>,
    calls: HashMap<usize, FunctionId>,
    function_references: HashMap<usize, FunctionId>,
    called_at: HashMap<FunctionId, Vec<Span>>,
    resolved_dimensions: HashMap<usize, Vec<usize>>,
}

impl Analyzer {
    fn new(file: String) -> Self {
        Self {
            file,
            diagnostics: Vec::new(),
            globals: HashMap::new(),
            active_functions: HashMap::new(),
            functions: Vec::new(),
            declarations: HashMap::new(),
            calls: HashMap::new(),
            function_references: HashMap::new(),
            called_at: HashMap::new(),
            resolved_dimensions: HashMap::new(),
        }
    }

    fn check_program(&mut self, program: &Program) {
        for item in &program.items {
            match &item.kind {
                TopLevelKind::AnonymousFunction(body) => {
                    let mut scope = Scope::anonymous();
                    self.check_body(body, &mut scope);
                }
                TopLevelKind::FunctionDeclaration(signature) => {
                    self.declare_function(signature, None, item.span);
                }
                TopLevelKind::FunctionDefinition { signature, body } => {
                    let id = self.declare_function(signature, Some(body.clone()), item.span);
                    self.check_named_body(id, signature, body);
                }
                TopLevelKind::FunctionImplementation { name, body } => {
                    self.implement_function(name, body);
                }
            }
        }

        let unimplemented_calls = self
            .called_at
            .iter()
            .filter(|(id, _)| {
                self.functions
                    .get(id.0)
                    .is_some_and(|function| function.body.is_none())
            })
            .flat_map(|(_, spans)| spans.iter().copied())
            .collect::<Vec<_>>();
        for span in unimplemented_calls {
            self.error(span, "调用的函数只有声明，没有实现");
        }
    }

    fn declare_function(
        &mut self,
        signature: &FunctionSignature,
        body: Option<FunctionBody>,
        item_span: Span,
    ) -> FunctionId {
        if let Some(lengths) = &signature.return_dimensions {
            let scope = Scope::anonymous();
            if let Some(dimensions) = self.resolve_array_lengths(lengths, &scope) {
                self.resolved_dimensions
                    .insert(signature.span.start.offset, dimensions);
            }
        }
        let name = signature.name.kind.name().to_owned();
        if self.active_functions.contains_key(&name) {
            self.error(signature.name.span, format!("函数“{name}”已声明且尚未删除"));
        }

        let mut parameter_names = HashSet::new();
        for parameter in &signature.parameters {
            let parameter_name = parameter.kind.name.kind.name();
            if !parameter_names.insert(parameter_name.to_owned()) {
                self.error(
                    parameter.kind.name.span,
                    format!("函数参数“{parameter_name}”重复"),
                );
            }
        }

        let id = FunctionId(self.functions.len());
        self.functions.push(FunctionRecord {
            signature: signature.clone(),
            body,
        });
        self.active_functions.insert(name, id);
        self.declarations.insert(item_span.start.offset, id);
        id
    }

    fn implement_function(&mut self, name: &Identifier, body: &FunctionBody) {
        let function_name = name.kind.name();
        let Some(id) = self.active_functions.get(function_name).copied() else {
            self.error(name.span, format!("函数“{function_name}”尚未声明"));
            return;
        };
        let Some(record) = self.functions.get_mut(id.0) else {
            return;
        };
        if record.body.is_some() {
            self.error(name.span, format!("函数“{function_name}”已经实现"));
            return;
        }
        record.body = Some(body.clone());
        let signature = record.signature.clone();
        self.check_named_body(id, &signature, body);
    }

    fn check_named_body(
        &mut self,
        _id: FunctionId,
        signature: &FunctionSignature,
        body: &FunctionBody,
    ) {
        let return_type = signature.return_type.as_ref().map(|node| VariableInfo {
            value_type: node.kind,
            dimensions: self
                .resolved_dimensions
                .get(&signature.span.start.offset)
                .cloned()
                .unwrap_or_default(),
            is_constant: false,
            integer_constant: None,
        });
        let mut scope = Scope::function(return_type.clone());
        for parameter in &signature.parameters {
            scope.locals.insert(
                parameter.kind.name.kind.name().to_owned(),
                VariableInfo {
                    value_type: parameter.kind.value_type.kind,
                    dimensions: Vec::new(),
                    is_constant: false,
                    integer_constant: None,
                },
            );
        }

        self.check_body(body, &mut scope);
        if return_type.is_some() && !body_terminates(body) {
            self.error(
                body.span,
                format!(
                    "声明返回类型的函数“{}”并非所有正常结束路径都返回值",
                    signature.name.kind.name()
                ),
            );
        }
    }

    fn check_body(&mut self, body: &FunctionBody, scope: &mut Scope) {
        for block in &body.blocks {
            self.check_block(block, scope);
        }
    }

    fn check_block(&mut self, block: &Block, scope: &mut Scope) {
        for statement in &block.statements {
            self.check_statement(statement, scope);
        }
    }

    fn check_statement(&mut self, statement: &Statement, scope: &mut Scope) {
        match &statement.kind {
            StatementKind::VariableDeclaration { declarations } => {
                for declaration in declarations {
                    let variable_name = declaration.kind.name.kind.name().to_owned();
                    let already_declared = if scope.in_named_function {
                        scope.locals.contains_key(&variable_name)
                    } else {
                        self.globals.contains_key(&variable_name)
                    };
                    if already_declared {
                        self.error(
                            declaration.kind.name.span,
                            format!("变量“{variable_name}”已声明且尚未删除"),
                        );
                    }
                    if let Some(initializer) = &declaration.kind.initializer {
                        let diagnostic_start = self.diagnostics.len();
                        if let Some(actual) = self.check_expression(initializer, scope) {
                            self.require_assignable(
                                &VariableInfo::scalar(declaration.kind.value_type.kind),
                                &actual,
                                initializer.span,
                                "变量初始值",
                            );
                        }
                        self.add_declaration_name_hint(declaration, initializer, diagnostic_start);
                    }
                    let integer_constant = if declaration.kind.is_constant {
                        declaration
                            .kind
                            .initializer
                            .as_ref()
                            .and_then(|initializer| {
                                self.evaluate_integer_constant(initializer, scope)
                            })
                    } else {
                        None
                    };
                    let dimensions = declaration
                        .kind
                        .dimensions
                        .as_ref()
                        .and_then(|lengths| self.resolve_array_lengths(lengths, scope))
                        .unwrap_or_default();
                    if declaration.kind.dimensions.is_some() {
                        self.resolved_dimensions
                            .insert(declaration.span.start.offset, dimensions.clone());
                    }
                    if let Some(initializer) = &declaration.kind.fill_initializer
                        && let Some(actual) = self.check_expression(initializer, scope)
                    {
                        self.require_assignable(
                            &VariableInfo::scalar(declaration.kind.value_type.kind),
                            &actual,
                            initializer.span,
                            "数组统一初始值",
                        );
                    }
                    if !already_declared {
                        let target = if scope.in_named_function {
                            &mut scope.locals
                        } else {
                            &mut self.globals
                        };
                        target.insert(
                            variable_name,
                            VariableInfo {
                                value_type: declaration.kind.value_type.kind,
                                dimensions,
                                is_constant: declaration.kind.is_constant,
                                integer_constant,
                            },
                        );
                    }
                }
            }
            StatementKind::ExternalVariableDeclaration { names } => {
                if !scope.in_named_function {
                    self.error(statement.span, "“外界变量”只能出现在命名函数体内");
                } else {
                    for name in names {
                        if let Some(info) = self.globals.get(name.kind.name())
                            && info.is_constant
                        {
                            self.error(name.span, "常量不能声明为外界变量");
                        } else if !self.globals.contains_key(name.kind.name()) {
                            self.error(
                                name.span,
                                format!("外界变量“{}”尚未声明", name.kind.name()),
                            );
                        } else {
                            scope.externals.insert(name.kind.name().to_owned());
                        }
                    }
                }
            }
            StatementKind::DeleteVariable { name } => {
                let variable_name = name.kind.name();
                if scope.in_named_function {
                    if scope
                        .locals
                        .get(variable_name)
                        .is_some_and(|info| info.is_constant)
                    {
                        self.error(name.span, format!("常量“{variable_name}”不能删除"));
                    } else if scope.locals.remove(variable_name).is_none() {
                        self.error(
                            name.span,
                            format!("当前函数没有局部变量“{variable_name}”可删除"),
                        );
                    }
                } else if self
                    .globals
                    .get(variable_name)
                    .is_some_and(|info| info.is_constant)
                {
                    self.error(name.span, format!("常量“{variable_name}”不能删除"));
                } else if self.globals.remove(variable_name).is_none() {
                    self.error(name.span, format!("变量“{variable_name}”尚未声明"));
                }
            }
            StatementKind::DeleteFunction { name } => {
                if scope.in_named_function {
                    self.error(name.span, "“删除函数”不能出现在命名函数体内");
                } else if self.active_functions.remove(name.kind.name()).is_none() {
                    self.error(name.span, format!("函数“{}”尚未声明", name.kind.name()));
                }
            }
            StatementKind::Assignment { target, value } => {
                let expected = self.resolve_writable(target, scope);
                let actual = self.check_expression(value, scope);
                if let (Some(expected), Some(actual)) = (expected, actual) {
                    if !expected.is_scalar()
                        && actual.is_scalar()
                        && expected.dimensions.iter().product::<usize>() == 1
                    {
                        self.require_assignable(
                            &VariableInfo::scalar(expected.value_type),
                            &actual,
                            value.span,
                            "单元素数组赋值",
                        );
                    } else {
                        self.require_assignable(&expected, &actual, value.span, "赋值");
                    }
                }
            }
            StatementKind::ArrayElementAssignment {
                array,
                indices,
                value,
            } => {
                let target = self.check_array_access(array, indices, scope, true);
                let actual = self.check_expression(value, scope);
                if let (Some(target), Some(actual)) = (target, actual) {
                    if !target.is_scalar() {
                        self.error(array.span, "普通元素赋值必须提供完整下标");
                    } else {
                        self.require_assignable(&target, &actual, value.span, "数组元素赋值");
                    }
                }
            }
            StatementKind::ArrayFill {
                array,
                prefix_indices,
                value,
            } => {
                let target = if prefix_indices.is_empty() {
                    self.resolve_writable(array, scope)
                } else {
                    self.check_array_access(array, prefix_indices, scope, true)
                };
                let actual = self.check_expression(value, scope);
                if let (Some(target), Some(actual)) = (target, actual) {
                    if target.is_scalar() {
                        self.error(array.span, "“每个元素”目标必须是数组或子数组");
                    } else {
                        self.require_assignable(
                            &VariableInfo::scalar(target.value_type),
                            &actual,
                            value.span,
                            "数组填充值",
                        );
                    }
                }
            }
            StatementKind::ArrayListAssignment {
                target,
                initializer,
            } => {
                let expected = self.resolve_writable(target, scope);
                if let Some(expected) = expected {
                    if expected.is_scalar() {
                        self.error(target.span, "列表和分组赋值的目标必须是数组");
                    } else {
                        self.check_array_initializer(initializer, &expected, scope, target.span);
                    }
                }
            }
            StatementKind::Output { values } | StatementKind::ImmediateOutput { values } => {
                for value in values {
                    if self
                        .check_expression(value, scope)
                        .is_some_and(|info| !info.is_scalar())
                    {
                        self.error(value.span, "普通输出不能直接输出数组或子数组");
                    }
                }
            }
            StatementKind::Input {
                prompt,
                target,
                multiline,
            } => {
                if let Some(prompt) = prompt
                    && self
                        .check_expression(prompt, scope)
                        .is_some_and(|info| !info.is_scalar())
                {
                    self.error(prompt.span, "输入提示不能直接输出数组或子数组");
                }
                let target_type = match target {
                    InputTarget::Variable(identifier) => {
                        let target_type = self.resolve_writable(identifier, scope);
                        if target_type.as_ref().is_some_and(|info| !info.is_scalar()) {
                            self.error(identifier.span, "输入不能以整个数组为目标");
                        }
                        target_type
                    }
                    InputTarget::ArrayElement { array, indices } => {
                        let target_type = self.check_array_access(array, indices, scope, true);
                        if target_type.as_ref().is_some_and(|info| !info.is_scalar()) {
                            self.error(array.span, "输入数组元素必须提供完整下标");
                        }
                        target_type
                    }
                };
                if *multiline
                    && target_type.is_some_and(|info| info.value_type != ValueType::String)
                {
                    self.error(statement.span, "多行输入的目标必须是字符串位置");
                }
            }
            StatementKind::Expression(value) => {
                self.check_expression(value, scope);
            }
            StatementKind::Step { target, .. } => {
                if let Some(value_type) = self.resolve_writable(target, scope)
                    && (!value_type.is_scalar() || !is_numeric(value_type.value_type))
                {
                    self.error(target.span, "自增和自减只能用于数值变量");
                }
            }
            StatementKind::Adjust { target, value, .. } => {
                let target_type = self.resolve_writable(target, scope);
                let value_type = self.check_expression(value, scope);
                if let Some(ref target_type) = target_type
                    && (!target_type.is_scalar() || !is_numeric(target_type.value_type))
                {
                    self.error(target.span, "增加和减少只能用于数值变量");
                }
                if let Some(ref value_type) = value_type
                    && (!value_type.is_scalar() || !is_numeric(value_type.value_type))
                {
                    self.error(value.span, "增加和减少的值必须是数值");
                }
                if let (Some(target_type), Some(value_type)) = (target_type, value_type) {
                    self.require_assignable(&target_type, &value_type, value.span, "增减操作");
                }
            }
            StatementKind::Break | StatementKind::Continue => {
                if scope.loop_depth == 0 {
                    self.error(statement.span, "循环控制语句只能出现在循环体内");
                }
            }
            StatementKind::FunctionCall(call) => self.check_call(call, scope),
            StatementKind::Return { value } => {
                let actual = self.check_expression(value, scope);
                if !scope.in_named_function {
                    self.error(statement.span, "“返回”只能出现在命名函数体内");
                } else if let Some(expected) = scope.return_type.clone() {
                    if let Some(actual) = actual {
                        self.require_assignable(&expected, &actual, value.span, "返回值");
                    }
                } else {
                    self.error(statement.span, "未声明返回类型的函数不能返回值");
                }
            }
            StatementKind::EndProgram { exit_code } => {
                if let Some(exit_code) = exit_code
                    && let Some(value_type) = self.check_expression(exit_code, scope)
                    && (!value_type.is_scalar() || value_type.value_type != ValueType::Integer)
                {
                    self.error(exit_code.span, "程序退出码必须是整数");
                }
            }
            StatementKind::Conditional(conditional) => {
                self.check_conditional(conditional, scope);
            }
            StatementKind::While { condition, body } => {
                self.require_boolean(condition, scope, "循环条件");
                scope.loop_depth += 1;
                self.check_block(body, scope);
                scope.loop_depth -= 1;
            }
            StatementKind::InfiniteLoop { body } => {
                scope.loop_depth += 1;
                self.check_block(body, scope);
                scope.loop_depth -= 1;
            }
        }
    }

    fn check_conditional(&mut self, conditional: &Conditional, scope: &mut Scope) {
        for branch in &conditional.branches {
            self.require_boolean(&branch.condition, scope, "条件表达式");
            self.check_block(&branch.body, scope);
        }
        if let Some(else_branch) = &conditional.else_branch {
            self.check_block(else_branch, scope);
        }
    }

    fn require_boolean(&mut self, expression: &Expression, scope: &mut Scope, context: &str) {
        if let Some(value_type) = self.check_expression(expression, scope)
            && (!value_type.is_scalar() || value_type.value_type != ValueType::Boolean)
        {
            self.error(expression.span, format!("{context}必须是布尔值"));
        }
    }

    fn check_call(&mut self, call: &crate::ast::FunctionCall, scope: &mut Scope) {
        let function_name = call.callee.kind.name();
        let Some(id) = self.active_functions.get(function_name).copied() else {
            self.error(
                call.callee.span,
                format!("函数“{function_name}”尚未声明或已删除"),
            );
            return;
        };
        self.calls.insert(call.callee.span.start.offset, id);
        self.called_at.entry(id).or_default().push(call.callee.span);
        let signature = self.functions[id.0].signature.clone();

        if call.arguments.len() != signature.parameters.len() {
            self.error(
                call.callee.span,
                format!(
                    "函数“{function_name}”需要 {} 个参数，实际得到 {} 个",
                    signature.parameters.len(),
                    call.arguments.len()
                ),
            );
        }
        for (argument, parameter) in call.arguments.iter().zip(&signature.parameters) {
            let actual = match &argument.kind {
                CallArgumentKind::Literal(literal) => {
                    self.check_literal(literal, argument.span, scope)
                }
                CallArgumentKind::Variable(name) => self.resolve_read(name, scope),
                CallArgumentKind::FunctionReference(name) => {
                    let reference_name = name.kind.name();
                    if let Some(reference_id) = self.active_functions.get(reference_name).copied() {
                        self.function_references
                            .insert(name.span.start.offset, reference_id);
                    } else {
                        self.error(
                            name.span,
                            format!("被引用的函数“{reference_name}”尚未声明或已删除"),
                        );
                    }
                    None
                }
            };
            if let Some(actual) = actual {
                self.require_assignable(
                    &VariableInfo::scalar(parameter.kind.value_type.kind),
                    &actual,
                    argument.span,
                    "函数实参",
                );
            }
        }

        match (&signature.return_type, &call.destination) {
            (None, Some(destination)) => {
                self.error(destination.span, "没有返回类型的函数调用不能使用“赋值给”");
            }
            (Some(return_type), Some(destination)) => {
                if let Some(destination_type) = self.resolve_writable(destination, scope) {
                    self.require_assignable(
                        &destination_type,
                        &VariableInfo {
                            value_type: return_type.kind,
                            dimensions: self
                                .resolved_dimensions
                                .get(&signature.span.start.offset)
                                .cloned()
                                .unwrap_or_default(),
                            is_constant: false,
                            integer_constant: None,
                        },
                        destination.span,
                        "函数返回值",
                    );
                }
            }
            _ => {}
        }
    }

    fn check_expression(
        &mut self,
        expression: &Expression,
        scope: &mut Scope,
    ) -> Option<VariableInfo> {
        match &expression.kind {
            ExpressionKind::Literal(literal) => self.check_literal(literal, expression.span, scope),
            ExpressionKind::Identifier(identifier) => self.resolve_read(identifier, scope),
            ExpressionKind::ArrayElement { array, indices } => {
                self.check_array_access(array, indices, scope, false)
            }
            ExpressionKind::Unary { operator, operand } => {
                if *operator == UnaryOperator::Negative
                    && let ExpressionKind::Literal(Literal::Integer(value)) = &operand.kind
                {
                    if let Some(value_type) = integer_literal_type(value, true) {
                        return Some(VariableInfo::scalar(value_type));
                    }
                    self.error(expression.span, "负整数字面量超出长整数范围");
                    return Some(VariableInfo::scalar(ValueType::LongInteger));
                }
                let operand_type = self.check_expression(operand, scope)?;
                match operator {
                    UnaryOperator::Not => {
                        if !operand_type.is_scalar()
                            || operand_type.value_type != ValueType::Boolean
                        {
                            self.error(operand.span, "“非”只能用于布尔值");
                        }
                        Some(VariableInfo::scalar(ValueType::Boolean))
                    }
                    UnaryOperator::Positive | UnaryOperator::Negative => {
                        if !operand_type.is_scalar() || !is_numeric(operand_type.value_type) {
                            self.error(operand.span, "正负号只能用于数值");
                        }
                        Some(operand_type)
                    }
                }
            }
            ExpressionKind::Binary {
                left,
                operator,
                right,
            } => {
                let left_type = self.check_expression(left, scope)?;
                let right_type = self.check_expression(right, scope)?;
                self.check_binary(*operator, left_type, right_type, expression.span)
            }
        }
    }

    fn check_binary(
        &mut self,
        operator: BinaryOperator,
        left: VariableInfo,
        right: VariableInfo,
        span: Span,
    ) -> Option<VariableInfo> {
        use BinaryOperator::{
            Add, And, Divide, Equal, Greater, GreaterEqual, Less, LessEqual, Multiply, NotEqual,
            Or, Remainder, Subtract,
        };
        match operator {
            Or | And => {
                if !left.is_scalar()
                    || !right.is_scalar()
                    || left.value_type != ValueType::Boolean
                    || right.value_type != ValueType::Boolean
                {
                    self.error(span, "逻辑运算两侧必须是布尔值");
                }
                Some(VariableInfo::scalar(ValueType::Boolean))
            }
            Equal | NotEqual => {
                if !left.is_scalar()
                    || !right.is_scalar()
                    || !types_compatible(left.value_type, right.value_type)
                {
                    self.error(span, "相等比较两侧类型不兼容");
                }
                Some(VariableInfo::scalar(ValueType::Boolean))
            }
            Greater | Less | GreaterEqual | LessEqual => {
                if !left.is_scalar()
                    || !right.is_scalar()
                    || !is_numeric(left.value_type)
                    || !is_numeric(right.value_type)
                {
                    self.error(span, "大小比较两侧必须是数值");
                }
                Some(VariableInfo::scalar(ValueType::Boolean))
            }
            Add | Subtract | Multiply | Divide | Remainder => {
                if !left.is_scalar()
                    || !right.is_scalar()
                    || !is_numeric(left.value_type)
                    || !is_numeric(right.value_type)
                {
                    self.error(span, "算术运算两侧必须是数值");
                    return None;
                }
                Some(VariableInfo::scalar(promoted_numeric_type(
                    left.value_type,
                    right.value_type,
                )))
            }
        }
    }

    fn check_literal(
        &mut self,
        literal: &Literal,
        span: Span,
        scope: &Scope,
    ) -> Option<VariableInfo> {
        match literal {
            Literal::Integer(value) => {
                if let Some(value_type) = integer_literal_type(value, false) {
                    Some(VariableInfo::scalar(value_type))
                } else {
                    self.error(span, "整数字面量超出长整数范围");
                    Some(VariableInfo::scalar(ValueType::LongInteger))
                }
            }
            Literal::Float(value) => {
                if value
                    .parse::<f64>()
                    .map_or(true, |number| !number.is_finite())
                {
                    self.error(span, "浮点数字面量超出有限 f64 范围");
                }
                Some(VariableInfo::scalar(ValueType::Float))
            }
            Literal::String(string) => {
                for part in &string.parts {
                    if let StringPart::Interpolation(identifier) = part
                        && self
                            .resolve_read(identifier, scope)
                            .is_some_and(|info| !info.is_scalar())
                    {
                        self.error(identifier.span, "字符串插值不能直接插入数组");
                    }
                }
                Some(VariableInfo::scalar(ValueType::String))
            }
            Literal::Boolean(_) => Some(VariableInfo::scalar(ValueType::Boolean)),
        }
    }

    fn resolve_read(&mut self, identifier: &Identifier, scope: &Scope) -> Option<VariableInfo> {
        let name = identifier.kind.name();
        if let Some(variable) = scope.locals.get(name) {
            Some(variable.clone())
        } else if let Some(variable) = self.globals.get(name) {
            Some(variable.clone())
        } else {
            self.error(identifier.span, format!("变量“{name}”尚未声明或已删除"));
            None
        }
    }

    fn resolve_writable(&mut self, identifier: &Identifier, scope: &Scope) -> Option<VariableInfo> {
        let name = identifier.kind.name();
        if let Some(variable) = scope.locals.get(name) {
            if variable.is_constant {
                self.error(identifier.span, format!("常量“{name}”不能修改"));
                return None;
            }
            Some(variable.clone())
        } else if let Some(variable) = self.globals.get(name) {
            if variable.is_constant {
                self.error(identifier.span, format!("常量“{name}”不能修改"));
                return None;
            }
            if scope.in_named_function && !scope.externals.contains(name) {
                self.error(
                    identifier.span,
                    format!("修改外部变量“{name}”前必须声明“外界变量{name}”"),
                );
                None
            } else {
                Some(variable.clone())
            }
        } else {
            self.error(identifier.span, format!("变量“{name}”尚未声明或已删除"));
            None
        }
    }

    fn resolve_array_lengths(
        &mut self,
        lengths: &[ArrayLength],
        scope: &Scope,
    ) -> Option<Vec<usize>> {
        let mut resolved = Vec::with_capacity(lengths.len());
        let mut valid = true;
        for length in lengths {
            let value = match &length.kind {
                ArrayLengthKind::Literal(value) => Some(*value),
                ArrayLengthKind::Constant(identifier) => {
                    self.resolve_read(identifier, scope).and_then(|info| {
                        if !info.is_constant || info.value_type != ValueType::Integer {
                            self.error(identifier.span, "数组长度名称必须是整数常量");
                            None
                        } else {
                            info.integer_constant
                                .and_then(|value| usize::try_from(value).ok())
                        }
                    })
                }
            };
            match value {
                Some(0) | None => {
                    self.error(length.span, "数组长度必须是可求值且大于0的整数常量");
                    valid = false;
                }
                Some(value) => resolved.push(value),
            }
        }
        valid.then_some(resolved)
    }

    fn evaluate_integer_constant(&self, expression: &Expression, scope: &Scope) -> Option<i64> {
        match &expression.kind {
            ExpressionKind::Literal(Literal::Integer(text)) => text.parse().ok(),
            ExpressionKind::Identifier(identifier) => scope
                .locals
                .get(identifier.kind.name())
                .or_else(|| self.globals.get(identifier.kind.name()))
                .and_then(|info| info.is_constant.then_some(info.integer_constant).flatten()),
            ExpressionKind::Unary { operator, operand } => {
                let value = self.evaluate_integer_constant(operand, scope)?;
                match operator {
                    UnaryOperator::Positive => Some(value),
                    UnaryOperator::Negative => value.checked_neg(),
                    UnaryOperator::Not => None,
                }
            }
            ExpressionKind::Binary {
                left,
                operator,
                right,
            } => {
                let left = self.evaluate_integer_constant(left, scope)?;
                let right = self.evaluate_integer_constant(right, scope)?;
                match operator {
                    BinaryOperator::Add => left.checked_add(right),
                    BinaryOperator::Subtract => left.checked_sub(right),
                    BinaryOperator::Multiply => left.checked_mul(right),
                    BinaryOperator::Divide => left.checked_div(right),
                    BinaryOperator::Remainder => left.checked_rem(right),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn require_assignable(
        &mut self,
        expected: &VariableInfo,
        actual: &VariableInfo,
        span: Span,
        context: &str,
    ) {
        if !assignable_info(expected, actual) {
            self.error(
                span,
                format!(
                    "{context}类型不兼容：需要{}，得到{}",
                    info_name(expected),
                    info_name(actual)
                ),
            );
        }
    }

    fn check_array_access(
        &mut self,
        array: &Identifier,
        indices: &[Expression],
        scope: &mut Scope,
        writable: bool,
    ) -> Option<VariableInfo> {
        let info = if writable {
            self.resolve_writable(array, scope)
        } else {
            self.resolve_read(array, scope)
        }?;
        if info.is_scalar() {
            self.error(array.span, format!("“{}”不是数组", array.kind.name()));
            return None;
        }
        if indices.is_empty() || indices.len() > info.dimensions.len() {
            self.error(
                array.span,
                format!(
                    "数组“{}”是{}维，但提供了{}个下标",
                    array.kind.name(),
                    info.dimensions.len(),
                    indices.len()
                ),
            );
            return None;
        }
        for index in indices {
            if let Some(index_type) = self.check_expression(index, scope)
                && (!index_type.is_scalar() || index_type.value_type != ValueType::Integer)
            {
                self.error(index.span, "数组下标必须是整数");
            }
        }
        Some(VariableInfo {
            value_type: info.value_type,
            dimensions: info.dimensions[indices.len()..].to_vec(),
            is_constant: false,
            integer_constant: None,
        })
    }

    fn check_array_initializer(
        &mut self,
        initializer: &crate::ast::ArrayInitializer,
        expected: &VariableInfo,
        scope: &mut Scope,
        span: Span,
    ) {
        use crate::ast::ArrayInitializer;
        match initializer {
            ArrayInitializer::Flat(values) => {
                let count = expected.dimensions.iter().product::<usize>();
                if values.len() != count {
                    self.error(
                        span,
                        format!("数组需要{count}个元素，但提供了{}个", values.len()),
                    );
                }
                for value in values {
                    if let Some(actual) = self.check_expression(value, scope) {
                        self.require_assignable(
                            &VariableInfo::scalar(expected.value_type),
                            &actual,
                            value.span,
                            "数组元素",
                        );
                    }
                }
            }
            ArrayInitializer::Group(groups) => {
                if expected.dimensions.len() < 2 {
                    self.error(span, "分组初始化层数超过数组维数");
                    return;
                }
                if groups.len() != expected.dimensions[0] {
                    self.error(
                        span,
                        format!(
                            "当前维需要{}个分组，但提供了{}个",
                            expected.dimensions[0],
                            groups.len()
                        ),
                    );
                }
                let child = VariableInfo {
                    value_type: expected.value_type,
                    dimensions: expected.dimensions[1..].to_vec(),
                    is_constant: false,
                    integer_constant: None,
                };
                for group in groups {
                    self.check_array_initializer(group, &child, scope, span);
                }
            }
            ArrayInitializer::Arithmetic {
                first,
                second,
                expected_last,
            } => {
                if !matches!(
                    expected.value_type,
                    ValueType::Integer | ValueType::LongInteger
                ) {
                    self.error(span, "等差数列省略号只支持整数或长整数数组");
                }
                for value in [Some(first), Some(second), expected_last.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    if let Some(actual) = self.check_expression(value, scope) {
                        self.require_assignable(
                            &VariableInfo::scalar(expected.value_type),
                            &actual,
                            value.span,
                            "等差数列边界值",
                        );
                    }
                }
            }
        }
    }

    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diagnostics
            .push(Diagnostic::error(self.file.clone(), message, span));
    }

    fn add_declaration_name_hint(
        &mut self,
        declaration: &VariableDeclaration,
        initializer: &Expression,
        diagnostic_start: usize,
    ) {
        if self.diagnostics.len() == diagnostic_start {
            return;
        }
        let (IdentifierKind::Plain(declared_name), ExpressionKind::Identifier(initializer_name)) =
            (&declaration.kind.name.kind, &initializer.kind)
        else {
            return;
        };
        let IdentifierKind::Plain(initializer_name) = &initializer_name.kind else {
            return;
        };
        let candidate = format!("{declared_name}等于{initializer_name}");
        let hint = format!("；如果原意是使用名称“{candidate}”，请使用中文单引号写作‘{candidate}’");
        for diagnostic in &mut self.diagnostics[diagnostic_start..] {
            diagnostic.message.push_str(&hint);
        }
    }
}

fn is_numeric(value_type: ValueType) -> bool {
    matches!(
        value_type,
        ValueType::Integer | ValueType::LongInteger | ValueType::Float
    )
}

fn assignable(expected: ValueType, actual: ValueType) -> bool {
    expected == actual
        || (expected == ValueType::LongInteger && actual == ValueType::Integer)
        || (expected == ValueType::Float
            && matches!(actual, ValueType::Integer | ValueType::LongInteger))
}

fn assignable_info(expected: &VariableInfo, actual: &VariableInfo) -> bool {
    expected.dimensions == actual.dimensions
        && if expected.is_scalar() {
            assignable(expected.value_type, actual.value_type)
        } else {
            expected.value_type == actual.value_type
        }
}

fn info_name(info: &VariableInfo) -> String {
    if info.is_scalar() {
        type_name(info.value_type).to_owned()
    } else {
        format!(
            "长度为{}的{}维{}数组",
            info.dimensions
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join("、"),
            info.dimensions.len(),
            type_name(info.value_type)
        )
    }
}

fn types_compatible(left: ValueType, right: ValueType) -> bool {
    left == right || (is_numeric(left) && is_numeric(right))
}

fn type_name(value_type: ValueType) -> &'static str {
    match value_type {
        ValueType::Integer => "整数",
        ValueType::LongInteger => "长整数",
        ValueType::Float => "浮点数",
        ValueType::String => "字符串",
        ValueType::Boolean => "布尔",
    }
}

fn promoted_numeric_type(left: ValueType, right: ValueType) -> ValueType {
    if left == ValueType::Float || right == ValueType::Float {
        ValueType::Float
    } else if left == ValueType::LongInteger || right == ValueType::LongInteger {
        ValueType::LongInteger
    } else {
        ValueType::Integer
    }
}

fn integer_literal_type(value: &str, negative: bool) -> Option<ValueType> {
    let magnitude = value.parse::<i128>().ok()?;
    let value = if negative {
        magnitude.checked_neg()?
    } else {
        magnitude
    };
    if i32::try_from(value).is_ok() {
        Some(ValueType::Integer)
    } else if i64::try_from(value).is_ok() {
        Some(ValueType::LongInteger)
    } else {
        None
    }
}

fn body_terminates(body: &FunctionBody) -> bool {
    body.blocks.iter().any(block_terminates)
}

fn block_terminates(block: &Block) -> bool {
    block.statements.iter().any(statement_terminates)
}

fn statement_terminates(statement: &Statement) -> bool {
    match &statement.kind {
        StatementKind::Return { .. } | StatementKind::EndProgram { .. } => true,
        StatementKind::Conditional(conditional) => {
            conditional
                .else_branch
                .as_ref()
                .is_some_and(block_terminates)
                && conditional
                    .branches
                    .iter()
                    .all(|branch| block_terminates(&branch.body))
        }
        StatementKind::InfiniteLoop { body } => !contains_reachable_break(body, 0),
        _ => false,
    }
}

fn contains_reachable_break(block: &Block, nested_loops: usize) -> bool {
    for statement in &block.statements {
        let contains_break = match &statement.kind {
            StatementKind::Break => nested_loops == 0,
            StatementKind::Conditional(conditional) => {
                conditional
                    .branches
                    .iter()
                    .any(|branch| contains_reachable_break(&branch.body, nested_loops))
                    || conditional
                        .else_branch
                        .as_ref()
                        .is_some_and(|body| contains_reachable_break(body, nested_loops))
            }
            StatementKind::While { body, .. } | StatementKind::InfiniteLoop { body } => {
                contains_reachable_break(body, nested_loops + 1)
            }
            _ => false,
        };
        if contains_break {
            return true;
        }
        if statement_terminates(statement) {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    fn diagnostics(source: &str) -> Vec<Diagnostic> {
        let program = parser::parse("语义测试.ranyu", source).expect("测试源码语法应合法");
        analyze("语义测试.ranyu", program).expect_err("测试源码应有语义错误")
    }

    #[test]
    fn accepts_all_repository_examples() {
        for (file, source) in [
            ("hello.ranyu", include_str!("../examples/hello.ranyu")),
            ("if.ranyu", include_str!("../examples/if.ranyu")),
            ("repeat.ranyu", include_str!("../examples/repeat.ranyu")),
            ("function.ranyu", include_str!("../examples/function.ranyu")),
            ("scope.ranyu", include_str!("../examples/scope.ranyu")),
            ("numbers.ranyu", include_str!("../examples/numbers.ranyu")),
            ("string.ranyu", include_str!("../examples/string.ranyu")),
            ("input.ranyu", include_str!("../examples/input.ranyu")),
        ] {
            let program = parser::parse(file, source).expect("示例应通过解析");
            if let Err(diagnostics) = analyze(file, program) {
                panic!("{file} 语义检查失败：{diagnostics:#?}");
            }
        }
    }

    #[test]
    fn rejects_undeclared_and_duplicate_variables() {
        let errors = diagnostics("输出A。\n定义整数变量B、整数变量B。\n");
        assert!(errors.iter().any(|error| error.message.contains("变量“A”")));
        assert!(errors.iter().any(|error| error.message.contains("已声明")));
        assert!(errors.iter().all(|error| error.span.start.line > 0));
    }

    #[test]
    fn suggests_a_quoted_name_when_declaration_initialization_fails() {
        let errors = diagnostics("定义布尔变量二等于一。\n");
        assert_eq!(errors.len(), 1);
        assert_eq!(
            errors[0].message,
            "变量“一”尚未声明或已删除；如果原意是使用名称“二等于一”，请使用中文单引号写作‘二等于一’"
        );
    }

    #[test]
    fn checks_batch_declarations_from_left_to_right() {
        let source = "定义整数变量A等于1、长整数变量B等于A加1、字符串变量C。\n\n\
                      定义函数F。外界变量A、B、C，令A等于2。\n";
        let program = parser::parse("a", source).expect("批量声明语法应合法");
        analyze("a", program).expect("后项应能引用同批中已声明的前项");

        let errors = diagnostics(
            "定义整数变量A。\n\n\
             定义函数F。外界变量A、不存在。\n",
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("外界变量“不存在”尚未声明"))
        );
    }

    #[test]
    fn rejects_type_mismatches_and_non_boolean_conditions() {
        let errors = diagnostics("定义整数变量A等于“文本”。\n如果1，则输出A。\n");
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("类型不兼容"))
        );
        assert!(errors.iter().any(|error| error.message.contains("布尔值")));
    }

    #[test]
    fn checks_loop_control_and_external_write_permissions() {
        let errors = diagnostics(
            "定义整数变量A。\n\n\
             跳出循环。\n\n\
             定义函数F。令A等于1。\n",
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("循环控制语句"))
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("外界变量A"))
        );
    }

    #[test]
    fn checks_function_returns_and_call_contracts() {
        let errors = diagnostics(
            "定义函数缺失，返回整数类型。如果真，则返回1，否则，输出“无”。\n\n\
             定义函数无值。返回1。\n\n\
             定义函数未实现。\n\n\
             调用函数未实现。\n",
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("并非所有正常结束路径"))
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("未声明返回类型"))
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("没有实现"))
        );
    }

    #[test]
    fn allows_declared_function_to_be_implemented_after_its_call_site() {
        let source = "定义函数F，返回整数类型。\n\n\
                      定义整数变量A。\n\n\
                      调用函数F，赋值给A。\n\n\
                      实现函数F。返回1。\n";
        let program = parser::parse("a", source).expect("语法应合法");
        analyze("a", program).expect("后置实现应通过检查");
    }

    #[test]
    fn rejects_function_use_before_declaration_and_duplicate_implementation() {
        let errors = diagnostics(
            "调用函数F。\n\n\
             定义函数F。\n\n\
             实现函数F。输出1。\n\n\
             实现函数F。输出2。\n",
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("尚未声明"))
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("已经实现"))
        );
    }

    #[test]
    fn permits_redeclaration_after_deletion() {
        let source = "定义函数F。输出1。\n\n\
                      删除函数F。\n\n\
                      定义函数F。输出2。\n\n\
                      调用函数F。\n\n\
                      定义整数变量A，删除变量A，定义字符串变量A。\n";
        let program = parser::parse("a", source).expect("语法应合法");
        analyze("a", program).expect("删除后的同名声明应合法");
    }

    #[test]
    fn detects_long_integer_literal_overflow() {
        let errors = diagnostics("输出999999999999999999999999999999。\n");
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("长整数范围"))
        );
    }

    #[test]
    fn rejects_constant_mutation_and_invalid_constant_lengths() {
        let errors = diagnostics(
            "定义整数常量N等于2。\n\n\
             令N等于3。\n\n\
             定义整数变量M等于2。\n\n\
             定义长度为M的整数数组A。\n\n\
             定义长整数常量L等于2。\n\n\
             定义长度为L的整数数组B。\n",
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("常量“N”不能修改"))
        );
        assert!(
            errors
                .iter()
                .filter(|error| error.message.contains("整数常量"))
                .count()
                >= 2
        );
    }

    #[test]
    fn checks_input_targets_and_multiline_types() {
        let valid = "定义字符串变量S，定义长度为2的整数数组A。\n\n\
                     输入多行S，输入A中下标为（1）的元素。\n";
        let program = parser::parse("a", valid).expect("输入语法应合法");
        analyze("a", program).expect("可写标量输入目标应合法");

        let errors = diagnostics(
            "定义整数常量C等于1、整数变量I、长度为2的整数数组A。\n\n\
             输入C，输入A，输入多行I。\n",
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("常量“C”不能修改"))
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("整个数组"))
        );
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("必须是字符串位置"))
        );
    }
}
