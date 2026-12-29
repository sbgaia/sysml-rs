//! KerML 8.2.5.8 expressions, shared by both languages.
//!
//! The postorder tree groups infix operators by precedence and postfix
//! operators by primary expression. It stores a feature reference's qualified
//! name directly under its membership. A metaclassification likewise starts
//! with a qualified name, without intermediate metadata argument nodes.
use super::{Expected, Mark, Parsed, Parser};

// Builder node names in ascending order of precedence (KerML Table 6).
pub(super) const LEVELS: [&str; 12] = [
    "OwnedExpression",
    "OwnedExpressionPrecedence1",
    "OwnedExpressionPrecedence2",
    "OwnedExpressionPrecedence3",
    "OwnedExpressionPrecedence4",
    "OwnedExpressionPrecedence5",
    "OwnedExpressionPrecedence6",
    "OwnedExpressionPrecedence7",
    "OwnedExpressionPrecedence8",
    "OwnedExpressionPrecedence9",
    "OwnedExpressionPrecedence10",
    "OwnedExpressionPrecedence11",
];

pub(super) fn precedence(operator: &str) -> Option<usize> {
    Some(match operator {
        "??" => 0,
        "implies" => 1,
        "|" | "or" => 2,
        "xor" => 3,
        "&" | "and" => 4,
        "==" | "!=" | "===" | "!==" => 5,
        "istype" | "hastype" | "@" | "@@" | "as" | "meta" => 6,
        "<" | ">" | "<=" | ">=" => 7,
        ".." => 8,
        "+" | "-" => 9,
        "*" | "/" | "%" => 10,
        "^" | "**" => 11,
        _ => return None,
    })
}

impl Parser<'_, '_> {
    pub(super) fn expression(&mut self) -> Parsed {
        self.nested(|p| p.operators(0))
    }

    // Record the role here. A star can also be an import wildcard or a
    // literal, and angle brackets can enclose a short name. The next
    // successful bump clears the expectation as the parse advances.
    fn value_operator(&mut self) -> Parsed {
        self.bump()?;
        if self.pos == self.farthest {
            self.expected = Some(Expected::Operand);
        }
        Some(())
    }

    fn operators(&mut self, min: usize) -> Parsed {
        let start = self.mark();
        let mut level = 11;
        if min <= 6 && self.classification_start()? {
            level = 5;
        } else {
            self.unary_expression()?;
        }

        // A chain of left-associative operators shares a single node at its level.
        while let Some(op) = precedence(self.peek()).filter(|&n| n >= min) {
            if op > level {
                // In "c as T + d" the operand of "as" is a type name, so "+"
                // could only take the looser cast as its left operand. Table 6
                // rules that out, also when the cast ends a conditional.
                return None;
            }
            for n in (op + 1..=level).rev() {
                self.precedence_node(start, n)?;
            }
            level = op;
            if op == 6 {
                if matches!(self.peek(), "@@" | "meta") {
                    return None;
                }
                self.classification_type()?;
            } else {
                self.value_operator()?;
                let right = if op == 11 { op } else { op + 1 };
                self.nested(|p| p.operators(right))?;
            }
        }
        for n in (min..=level).rev() {
            self.precedence_node(start, n)?;
        }
        Some(())
    }

    // Keep OwnedExpression at the builder boundary and one node for each
    // real operator. An intermediate tier with one child only delegates.
    fn precedence_node(&mut self, start: Mark, level: usize) -> Parsed {
        if cfg!(feature = "compact-expressions")
            && level != 0
            && self.nodes.last().is_some_and(|child| {
                child.first as usize == start.first
                    && child.start as usize == start.pos
                    && child.end as usize == self.pos
            })
        {
            return Some(());
        }
        self.finish_rule(start, self.rules.levels[level])
    }

    // A standalone type test or cast has an implicit operand. A metaclass
    // test or cast takes a qualified name and may continue with type tests.
    fn classification_start(&mut self) -> Option<bool> {
        let start = self.mark();
        if self.at_name() || self.peek() == "$" {
            self.qualified()?;
            if !matches!(self.peek(), "@@" | "meta") {
                self.reset(start);
                return Some(false);
            }
            self.classification_type()?;
            while matches!(self.peek(), "istype" | "hastype" | "@" | "as") {
                self.classification_type()?;
            }
        } else if matches!(self.peek(), "istype" | "hastype" | "@" | "as") {
            self.classification_type()?;
        } else {
            return Some(false);
        }
        self.finish_rule(start, self.rules.levels[6])?;
        Some(true)
    }

    fn classification_type(&mut self) -> Parsed {
        let cast = matches!(self.peek(), "as" | "meta");
        self.bump()?;
        let start = self.mark();
        self.qualified()?;
        self.finish(start, "ReferenceTyping")?;
        self.finish(start, "TypeReference")?;
        self.finish(
            start,
            if cast {
                "TypeResultMember"
            } else {
                "TypeReferenceMember"
            },
        )
    }

    fn empty_result(&mut self) -> Parsed {
        let end = self.mark();
        self.finish(end, "EmptyFeature")?;
        self.finish(end, "EmptyResultMember")
    }

    fn unary_expression(&mut self) -> Parsed {
        let start = self.mark();
        match self.peek() {
            "+" | "-" | "~" | "not" => {
                self.value_operator()?;
                self.finish(start, "UnaryOperator")?;
                if !self.classification_start()? {
                    self.nested(|p| p.unary_expression())?;
                }
                self.empty_result()?;
                self.finish(start, "UnaryOperatorExpression")
            }
            "if" => {
                self.bump()?;
                self.positional_argument()?;
                self.expect("?")?;
                self.conditional_argument()?;
                self.expect("else")?;
                self.conditional_argument()?;
                self.empty_result()?;
                self.finish(start, "ConditionalExpression")
            }
            "all" => {
                self.classification_type()?;
                self.finish(start, "ExtentExpression")
            }
            _ => self.primary_expression(false),
        }
    }

    fn conditional_argument(&mut self) -> Parsed {
        let start = self.mark();
        self.expression()?;
        self.finish(start, "OwnedExpressionMember")?;
        self.finish(start, "OwnedExpressionReference")?;
        self.finish(start, "ArgumentExpressionValue")?;
        self.finish(start, "ArgumentExpression")?;
        self.finish(start, "ArgumentExpressionMember")
    }

    fn positional_argument(&mut self) -> Parsed {
        let start = self.mark();
        self.expression()?;
        self.finish(start, "ArgumentValue")?;
        self.finish(start, "Argument")?;
        self.finish(start, "ArgumentMember")
    }

    fn named_argument(&mut self) -> Parsed {
        let start = self.mark();
        self.qualified()?;
        self.finish(start, "ParameterRedefinition")?;
        self.expect("=")?;
        let value = self.mark();
        self.expression()?;
        self.finish(value, "ArgumentValue")?;
        self.finish(start, "NamedArgument")?;
        self.finish(start, "NamedArgumentMember")
    }

    fn argument_list(&mut self) -> Parsed {
        let start = self.mark();
        self.expect("(")?;
        if self.peek() != ")" {
            let args = self.mark();
            let named = if self.at_name() || self.peek() == "$" {
                self.qualified()?;
                let named = self.peek() == "=";
                self.reset(args);
                named
            } else {
                false
            };
            loop {
                if named {
                    self.named_argument()?;
                } else {
                    self.positional_argument()?;
                }
                if !self.eat(",") {
                    break;
                }
            }
            self.finish(
                args,
                if named {
                    "NamedArgumentList"
                } else {
                    "PositionalArgumentList"
                },
            )?;
        }
        self.expect(")")?;
        self.finish(start, "ArgumentList")
    }

    // SysML 8.2.2.17.5. The final chain belongs to the assignment node.
    // The part before its dot is the optional target binding.
    pub(super) fn assignment_target_binding(&mut self) -> Parsed {
        self.primary_expression(true)
    }

    fn primary_expression(&mut self, assignment: bool) -> Parsed {
        let start = self.mark();
        if self.peek() == "(" && self.nth(1) != ")" {
            self.bump()?;
            self.sequence_list(")")?;
            self.expect(")")?;
            self.finish(start, "SequenceExpression")?;
        } else {
            self.expression_base()?;
            self.finish(start, "BaseExpression")?;
        }
        loop {
            let suffix = self.mark();
            self.finish(start, "PrimaryExpression")?;
            match self.peek() {
                "[" | "#" => {
                    let close = if self.eat("[") {
                        "]"
                    } else {
                        self.expect("#")?;
                        self.expect("(")?;
                        ")"
                    };
                    let values = self.mark();
                    self.sequence_list(close)?;
                    self.finish(values, "SequenceExpressionListMember")?;
                    self.expect(close)?;
                }
                ".?" | "." if self.nth(1) == "{" => {
                    self.bump()?;
                    self.body_argument()?;
                }
                "." => {
                    self.bump()?;
                    let member = self.mark();
                    self.expression_path()?;
                    if assignment && self.peek() == ":=" {
                        self.reset(suffix);
                        self.finish(start, "NonFeatureChainPrimaryExpression")?;
                        self.finish(start, "AssignmentTargetBinding")?;
                        return self.expect(".");
                    }
                    self.finish(member, "FeatureChainMember")?;
                }
                "->" => {
                    self.bump()?;
                    self.instantiated_type()?;
                    match self.peek() {
                        "(" => self.argument_list()?,
                        "{" => self.body_argument()?,
                        _ => self.function_argument()?,
                    }
                    self.empty_result()?;
                }
                _ => {
                    if assignment {
                        self.reset(start);
                    }
                    return Some(());
                }
            }
        }
    }

    fn sequence_list(&mut self, close: &str) -> Parsed {
        // Commas group to the right. Delay the enclosing nodes so the
        // nesting limit applies to expressions, not the number of items.
        let mut pending = Vec::new();
        let mut item = self.mark();
        loop {
            self.expression()?;
            if self.peek() != "," || self.nth(1) == close {
                self.eat(",");
                break;
            }
            self.finish(item, "OwnedExpressionMember")?;
            self.bump()?;
            pending.push(item);
            item = self.mark();
        }
        self.finish(item, "SequenceExpressionList")?;
        while let Some(left) = pending.pop() {
            self.finish(item, "SequenceExpressionListMember")?;
            self.finish(left, "SequenceOperatorExpression")?;
            self.finish(left, "SequenceExpressionList")?;
            item = left;
        }
        Some(())
    }

    fn expression_path(&mut self) -> Parsed {
        self.qualified()?;
        self.expression_path_tail()
    }

    fn expression_path_tail(&mut self) -> Parsed {
        while self.peek() == "." && self.nth(1) != "{" {
            self.bump()?;
            self.qualified()?;
        }
        Some(())
    }

    fn instantiated_type(&mut self) -> Parsed {
        let start = self.mark();
        self.expression_path()?;
        self.finish(start, "InstantiatedTypeMember")
    }

    pub(super) fn feature_reference_expression(&mut self) -> Parsed {
        let start = self.mark();
        self.qualified()?;
        self.reference_result(start)
    }

    fn reference_result(&mut self, start: super::Mark) -> Parsed {
        self.finish(start, "FeatureReferenceMember")?;
        self.empty_result()?;
        self.finish(start, "FeatureReferenceExpression")
    }

    fn expression_base(&mut self) -> Parsed {
        let start = self.mark();
        // Both dialects permit "new" as an ordinary feature name.
        if self.eat("new") {
            if self.at_name() || self.peek() == "$" {
                self.instantiated_type()?;
                let result = self.mark();
                self.argument_list()?;
                self.finish(result, "ConstructorResult")?;
                self.finish(result, "ConstructorResultMember")?;
                return self.finish(start, "ConstructorExpression");
            }
            self.reset(start);
        }
        if self.at_name() || self.peek() == "$" {
            self.qualified()?;
            if self.peek() == "." && self.nth(1) == "metadata" {
                self.finish(start, "ElementReferenceMember")?;
                self.bump()?;
                self.bump()?;
                return self.finish(start, "MetadataAccessExpression");
            }
            // A dotted path followed by arguments denotes one invocation.
            let first = self.mark();
            self.expression_path_tail()?;
            if self.peek() == "(" {
                self.finish(start, "InstantiatedTypeMember")?;
                self.argument_list()?;
                self.empty_result()?;
                return self.finish(start, "InvocationExpression");
            }
            self.reset(first);
            self.reference_result(start)
        } else if self.eat("null") {
            self.finish(start, "NullExpression")
        } else if self.eat("(") {
            self.expect(")")?;
            self.finish(start, "NullExpression")
        } else if self.peek() == "{" {
            self.body_expression()
        } else {
            self.literal_expression()
        }
    }

    fn function_argument(&mut self) -> Parsed {
        let start = self.mark();
        self.qualified()?;
        self.finish(start, "ReferenceTyping")?;
        self.finish(start, "FunctionReference")?;
        self.finish(start, "FunctionReferenceMember")?;
        self.finish(start, "FunctionReferenceExpression")?;
        self.finish(start, "FunctionReferenceArgumentValue")?;
        self.finish(start, "FunctionReferenceArgument")?;
        self.finish(start, "FunctionReferenceArgumentMember")
    }

    fn body_argument(&mut self) -> Parsed {
        let start = self.mark();
        self.body_expression()?;
        self.finish(start, "BodyArgumentValue")?;
        self.finish(start, "BodyArgument")?;
        self.finish(start, "BodyArgumentMember")
    }

    fn body_expression(&mut self) -> Parsed {
        let start = self.mark();
        self.expect("{")?;
        if self.sysml {
            self.calculation_body_part()?;
        } else {
            self.k_function_body_part()?;
        }
        self.expect("}")?;
        self.finish(start, "ExpressionBody")?;
        self.finish(start, "ExpressionBodyMember")?;
        self.finish(start, "BodyExpression")
    }

    pub(super) fn literal_expression(&mut self) -> Parsed {
        let start = self.mark();
        let label = match self.kind() {
            "STRING_VALUE" => {
                self.bump()?;
                "LiteralString"
            }
            "TRUE" | "FALSE" => {
                self.bump()?;
                self.finish(start, "BooleanValue")?;
                "LiteralBoolean"
            }
            "STAR" => {
                self.bump()?;
                "LiteralInfinity"
            }
            "DECIMAL_VALUE"
                if self.nth(1) != "." || !self.nth(2).starts_with(|c: char| c.is_ascii_digit()) =>
            {
                self.bump()?;
                "LiteralInteger"
            }
            "DECIMAL_VALUE" | "DOT" | "EXPONENTIAL_VALUE" => {
                if self.kind() != "EXPONENTIAL_VALUE" {
                    if self.kind() == "DECIMAL_VALUE" {
                        self.bump()?;
                    }
                    self.expect(".")?;
                    if !matches!(self.kind(), "DECIMAL_VALUE" | "EXPONENTIAL_VALUE") {
                        return None;
                    }
                }
                self.bump()?;
                self.finish(start, "RealValue")?;
                "LiteralReal"
            }
            _ => return None,
        };
        self.finish(start, label)?;
        self.finish(start, "LiteralExpression")
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_nodes, assert_rejected, count, parse};
    use crate::{parse_full, Error};

    const TYPE_OPERATORS: [&str; 6] = ["istype", "hastype", "@", "@@", "as", "meta"];

    fn both(expr: &str, expected: &[(&str, &str)]) {
        assert_nodes("sysml", &format!("attribute x = {expr};"), expected);
        assert_nodes("kerml", &format!("feature x = {expr};"), expected);
    }

    #[test]
    fn operators_group_by_precedence() {
        both(
            "-a::b ^ 3 ** 2 + 5 % 2 - 3 * 2 / 4",
            &[
                ("UnaryOperatorExpression", "- a :: b"),
                ("OwnedExpressionPrecedence11", "3 ** 2"),
                ("OwnedExpressionPrecedence11", "- a :: b ^ 3 ** 2"),
                ("OwnedExpressionPrecedence10", "5 % 2"),
                ("OwnedExpressionPrecedence10", "3 * 2 / 4"),
                (
                    "OwnedExpressionPrecedence9",
                    "- a :: b ^ 3 ** 2 + 5 % 2 - 3 * 2 / 4",
                ),
            ],
        );
        both(
            "x ?? y implies z or a xor b and c == d < e .. f + g * h ^ i",
            &[
                (
                    "OwnedExpression",
                    "x ?? y implies z or a xor b and c == d < e .. f + g * h ^ i",
                ),
                (
                    "OwnedExpressionPrecedence1",
                    "y implies z or a xor b and c == d < e .. f + g * h ^ i",
                ),
                (
                    "OwnedExpressionPrecedence2",
                    "z or a xor b and c == d < e .. f + g * h ^ i",
                ),
                (
                    "OwnedExpressionPrecedence3",
                    "a xor b and c == d < e .. f + g * h ^ i",
                ),
                (
                    "OwnedExpressionPrecedence4",
                    "b and c == d < e .. f + g * h ^ i",
                ),
                ("OwnedExpressionPrecedence5", "c == d < e .. f + g * h ^ i"),
                ("OwnedExpressionPrecedence7", "d < e .. f + g * h ^ i"),
                ("OwnedExpressionPrecedence8", "e .. f + g * h ^ i"),
                ("OwnedExpressionPrecedence9", "f + g * h ^ i"),
                ("OwnedExpressionPrecedence10", "g * h ^ i"),
                ("OwnedExpressionPrecedence11", "h ^ i"),
            ],
        );
        both(
            "if not a ? b | c else d & e",
            &[
                ("ConditionalExpression", "if not a ? b | c else d & e"),
                ("UnaryOperatorExpression", "not a"),
                ("OwnedExpressionPrecedence2", "b | c"),
                ("OwnedExpressionPrecedence4", "d & e"),
            ],
        );
        both(
            "a + b + c == d != e",
            &[
                ("OwnedExpressionPrecedence9", "a + b + c"),
                ("OwnedExpressionPrecedence5", "a + b + c == d != e"),
            ],
        );
        for (expr, label) in [
            ("a <= b >= c > d", "OwnedExpressionPrecedence7"),
            ("a === b !== c", "OwnedExpressionPrecedence5"),
            ("a ?? b ?? c", "OwnedExpression"),
            ("not ~ + - a", "UnaryOperatorExpression"),
            ("all T :: X", "ExtentExpression"),
        ] {
            both(expr, &[(label, expr)]);
        }
    }

    #[test]
    fn type_operators_take_a_type_name() {
        both(
            "a istype T and b hastype U",
            &[
                ("OwnedExpressionPrecedence6", "a istype T"),
                ("OwnedExpressionPrecedence6", "b hastype U"),
                ("OwnedExpressionPrecedence4", "a istype T and b hastype U"),
                ("TypeReferenceMember", "U"),
            ],
        );
        both(
            "a @ T and @ U",
            &[
                ("OwnedExpressionPrecedence6", "a @ T"),
                ("OwnedExpressionPrecedence6", "@ U"),
            ],
        );
        for expr in ["a as T as U", "A :: B @@ T", "A meta U"] {
            both(expr, &[("OwnedExpressionPrecedence6", expr)]);
        }
        both("A meta U", &[("TypeResultMember", "U")]);
        both(
            "not @ T as U",
            &[
                ("UnaryOperatorExpression", "not @ T"),
                ("OwnedExpressionPrecedence6", "not @ T as U"),
            ],
        );
        both(
            "+x @@ T as Y",
            &[
                ("OwnedExpressionPrecedence6", "x @@ T as Y"),
                ("UnaryOperatorExpression", "+ x @@ T as Y"),
            ],
        );
        both(
            "not a meta b ^ c",
            &[
                ("UnaryOperatorExpression", "not a meta b"),
                ("OwnedExpressionPrecedence11", "not a meta b ^ c"),
            ],
        );
    }

    // KerML 8.2.5.8.1, Table 6 ranks arithmetic above type operators and "if"
    // last, so neither can be the left operand of "+" without parentheses.
    #[test]
    fn rejects_tighter_operator_after_type_operator() {
        for (entry, keyword) in [("sysml", "attribute"), ("kerml", "feature")] {
            for op in TYPE_OPERATORS {
                let plain = format!("{keyword} x = c {op} A + b;");
                let conditional = format!("{keyword} x = if a ? b else c {op} A + b;");
                for source in [&plain, &conditional] {
                    let plus = source.find('+').unwrap();
                    let error = parse_full(entry, source.as_bytes()).err();
                    assert_eq!(error, Some(Error("syntax", plus)), "{source}");
                }
            }
        }
    }

    #[test]
    fn parentheses_group_type_operators_in_conditionals() {
        for op in TYPE_OPERATORS {
            let test = format!("c {op} A");
            let inner = format!("if a ? b else {test}");
            let outer_sum = format!("( {inner} ) + b");
            let inner_sum = format!("( {test} ) + b");
            let whole = format!("if a ? b else {inner_sum}");
            for (expr, conditional, sum) in [
                (&outer_sum, &inner, &outer_sum),
                (&whole, &whole, &inner_sum),
            ] {
                both(
                    expr,
                    &[
                        ("ConditionalExpression", conditional),
                        ("OwnedExpressionPrecedence9", sum),
                        ("OwnedExpressionPrecedence6", &test),
                    ],
                );
            }
        }
    }

    #[test]
    fn conditional_branch_follows_precedence() {
        let expr = "if a ? b else c + d * e as T";
        both(
            expr,
            &[
                ("ConditionalExpression", expr),
                ("OwnedExpressionPrecedence6", "c + d * e as T"),
                ("OwnedExpressionPrecedence9", "c + d * e"),
                ("OwnedExpressionPrecedence10", "d * e"),
            ],
        );
    }

    #[test]
    fn nested_operands_and_postfixes() {
        both(
            "if a ? if b ? x else y else z",
            &[("ConditionalExpression", "if b ? x else y")],
        );
        both(
            "if a ? x else if b ? y else z",
            &[("ConditionalExpression", "if b ? y else z")],
        );
        both(
            "f(a::b = new X(1), c = g(.2e3))",
            &[
                ("NamedArgument", "a :: b = new X ( 1 )"),
                ("ConstructorExpression", "new X ( 1 )"),
                ("InvocationExpression", "g ( . 2e3 )"),
                ("RealValue", ". 2e3"),
            ],
        );
        both(
            "a.b[1].c#(k).d->f().e",
            &[
                ("PrimaryExpression", "a . b [ 1 ]"),
                ("PrimaryExpression", "a . b [ 1 ] . c # ( k )"),
                ("PrimaryExpression", "a . b [ 1 ] . c # ( k ) . d -> f ( )"),
                ("FeatureChainMember", "e"),
            ],
        );
        both(
            "(a, b).?{it > 0}.{it + 1}",
            &[
                ("SequenceExpression", "( a , b )"),
                ("BodyArgument", "{ it > 0 }"),
                ("BodyArgument", "{ it + 1 }"),
            ],
        );
        both(
            "a -> f A::B",
            &[
                ("InstantiatedTypeMember", "f"),
                ("FunctionReferenceArgument", "A :: B"),
            ],
        );
        both("a -> f {it + 1}", &[("BodyArgument", "{ it + 1 }")]);
    }

    #[test]
    fn rejects_incomplete_and_mixed_arguments() {
        for (entry, keyword) in [("sysml", "attribute"), ("kerml", "feature")] {
            for expr in [
                "@ T as U", "a +", "new X(", "f(x=1,2)", "if x ? a", "x as", "(1,,3)", "x[]",
                "a -> b",
            ] {
                assert_rejected(entry, &format!("{keyword} x = {expr};"));
            }
        }
    }

    #[test]
    fn literals_and_sequences() {
        both(
            r#"(true, false, 1, 2.5, 1e4, .3, *, "s", null, (),)"#,
            &[
                ("LiteralBoolean", "true"),
                ("LiteralBoolean", "false"),
                ("LiteralInteger", "1"),
                ("LiteralReal", "2 . 5"),
                ("LiteralReal", "1e4"),
                ("LiteralReal", ". 3"),
                ("LiteralInfinity", "*"),
                ("LiteralString", "\"s\""),
                ("NullExpression", "null"),
                ("NullExpression", "( )"),
            ],
        );
        // Commas join two operands each. A trailing one adds nothing.
        for (entry, keyword) in [("sysml", "attribute"), ("kerml", "feature")] {
            let source = format!("{keyword} x = ({});", "1,".repeat(64));
            let tree = parse(entry, &source);
            assert_eq!(count(&tree, "LiteralInteger"), 64);
            assert_eq!(count(&tree, "SequenceOperatorExpression"), 63);
        }
    }

    #[test]
    fn names_and_invocations() {
        both(
            "new() + new",
            &[
                ("InvocationExpression", "new ( )"),
                ("FeatureReferenceExpression", "new"),
            ],
        );
        both(
            "a.b::c.d[2]#(4).e",
            &[
                ("QualifiedName", "b :: c"),
                ("PrimaryExpression", "a . b :: c . d [ 2 ] # ( 4 )"),
            ],
        );
        both(
            "1.m",
            &[("LiteralInteger", "1"), ("FeatureChainMember", "m")],
        );
        both("$::A", &[("QualifiedName", "$ :: A")]);
        both(
            "X.metadata",
            &[("MetadataAccessExpression", "X . metadata")],
        );
        both(
            "new X(a=2, b=3)",
            &[
                ("ConstructorExpression", "new X ( a = 2 , b = 3 )"),
                ("NamedArgument", "b = 3"),
            ],
        );
        both("new X.y(0)", &[("InstantiatedTypeMember", "X . y")]);
        both(
            "a.b.c(1, f(2))",
            &[
                ("InvocationExpression", "a . b . c ( 1 , f ( 2 ) )"),
                ("InstantiatedTypeMember", "a . b . c"),
            ],
        );
        both(
            "a->f()->g h",
            &[
                ("PrimaryExpression", "a -> f ( )"),
                ("FunctionReference", "h"),
            ],
        );
        both(
            "a.?{it > 0}.{it}",
            &[
                ("PrimaryExpression", "a .? { it > 0 }"),
                ("BodyArgument", "{ it }"),
            ],
        );
    }
}
