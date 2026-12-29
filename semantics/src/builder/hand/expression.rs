//! KerML 8.2.5.8 expressions and SysML 8.2.2.17.5 assignment targets.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Operator {
    pub spelling: &'static str,
    pub wrapped: bool,
    pub member: bool,
    pub metadata: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Role {
    Operator,
    Result,
    Tail,
    Wrapper(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Suffix {
    pub kind: Kind,
    pub op: Option<&'static str>,
    pub chain: bool,
}

// KerML Table 6. Each binary precedence node admits one group of operators.
fn infix(label: &str) -> Option<&'static [&'static str]> {
    Some(match label {
        "OwnedExpression" => &["??"],
        "OwnedExpressionPrecedence1" => &["implies"],
        "OwnedExpressionPrecedence2" => &["|", "or"],
        "OwnedExpressionPrecedence3" => &["xor"],
        "OwnedExpressionPrecedence4" => &["&", "and"],
        "OwnedExpressionPrecedence5" => &["==", "!=", "===", "!=="],
        "OwnedExpressionPrecedence6" => &["istype", "hastype", "@", "@@", "as", "meta"],
        "OwnedExpressionPrecedence7" => &["<", ">", "<=", ">="],
        "OwnedExpressionPrecedence8" => &[".."],
        "OwnedExpressionPrecedence9" => &["+", "-"],
        "OwnedExpressionPrecedence10" => &["*", "/", "%"],
        "OwnedExpressionPrecedence11" => &["^", "**"],
        _ => return None,
    })
}

// Conditional right operands are expression references. Classification uses
// a type membership, with a metadata access for a metaclassification.
pub(crate) fn operator(_entry: &str, label: &str, symbol: &str) -> Option<Operator> {
    let choices: &[&'static str] = if label == "UnaryOperatorExpression" {
        &["+", "-", "~", "not"]
    } else {
        infix(label)?
    };
    let spelling = choices.iter().copied().find(|&s| s == symbol)?;
    Some(Operator {
        spelling,
        wrapped: matches!(symbol, "and" | "or" | "implies" | "??"),
        member: label == "OwnedExpressionPrecedence6",
        metadata: matches!(symbol, "@@" | "meta"),
    })
}

pub(crate) fn rewrite(_entry: &str, label: &str) -> Option<&'static str> {
    match label {
        "SequenceOperatorExpression" => Some(","),
        _ => None,
    }
}

pub(crate) fn role(_entry: &str, label: &str, child: &str) -> Option<Role> {
    // The walker supplies the input parameter itself. Strip the syntax
    // membership, feature and value to reach the operand. A sequence
    // membership already has the expression as its immediate child.
    let label = if label == "NonFeatureChainPrimaryExpression" {
        "PrimaryExpression"
    } else {
        label
    };
    Some(match (label, child) {
        ("PrimaryExpression" | "UnaryOperatorExpression", "EmptyResultMember") => Role::Result,
        ("UnaryOperatorExpression", "UnaryOperator") => Role::Operator,
        ("PrimaryExpression", "BodyArgumentMember" | "FunctionReferenceArgumentMember") => {
            Role::Wrapper(3)
        }
        (
            "SequenceOperatorExpression",
            "OwnedExpressionMember" | "SequenceExpressionListMember",
        )
        | ("PrimaryExpression", "SequenceExpressionListMember") => Role::Wrapper(1),
        ("PrimaryExpression", "FeatureChainMember" | "InstantiatedTypeMember") => Role::Tail,
        _ => return None,
    })
}

pub(crate) fn suffix(_entry: &str, literal: &str, child: &str) -> Option<Suffix> {
    // Table 7. A dot can select a feature or apply a collection body.
    let (kind, op) = match (literal, child) {
        (".", "FeatureChainMember") => (Kind::FeatureChainExpression, Some(".")),
        (".", "BodyArgumentMember") => (Kind::CollectExpression, Some("collect")),
        (".?", "BodyArgumentMember") => (Kind::SelectExpression, Some("select")),
        ("[", "SequenceExpressionListMember") => (Kind::OperatorExpression, Some("[")),
        ("#", "SequenceExpressionListMember") => (Kind::IndexExpression, Some("#")),
        ("->", "InstantiatedTypeMember") => (Kind::InvocationExpression, None),
        _ => return None,
    };
    Some(Suffix {
        kind,
        op,
        chain: kind == Kind::FeatureChainExpression,
    })
}

pub(super) fn binding(entry: &str, label: &str) -> Option<Rule> {
    Some(match label {
        _ if infix(label).is_some() => special(Op::Operator),
        // The conditional has three explicit parameter memberships. Only
        // the two branches wrap their values as expression references.
        "ConditionalExpression" => create(Kind::OperatorExpression)
            .steps(items![
                set("if", Field::Operator),
                rel("ArgumentMember"),
                rel("ArgumentExpressionMember"),
                rel("EmptyResultMember")
            ])
            .result(),
        "UnaryOperatorExpression" | "SequenceOperatorExpression" => special(Op::Rewrite),
        "PrimaryExpression" | "NonFeatureChainPrimaryExpression" => special(Op::Primary),
        "SequenceExpression"
        | "SequenceExpressionList"
        | "BaseExpression"
        | "LiteralExpression" => delegate(),
        "ExtentExpression" => create(Kind::OperatorExpression)
            .steps(items![
                set("all", Field::Operator),
                rel("TypeReferenceMember")
            ])
            .result(),
        "TypeReferenceMember" => create(Kind::ParameterMembership)
            .steps(items![set("TypeReference", Field::OwnedMemberFeature)]),
        "TypeResultMember" => create(Kind::ReturnParameterMembership)
            .steps(items![set("TypeReference", Field::OwnedMemberFeature)]),
        "TypeReference" => create(Kind::Feature).steps(items![rel("ReferenceTyping")]),
        "ReferenceTyping" => create(Kind::FeatureTyping)
            .steps(items![set("QualifiedName", Field::Type)])
            .refs(items![reference(Field::Type, Kind::Type)]),
        "EmptyResultMember" => create(Kind::ReturnParameterMembership)
            .steps(items![owned("EmptyFeature")])
            .empty(),
        "EmptyFeature" => create(Kind::Feature).empty(),
        "FeatureReferenceExpression" => create(Kind::FeatureReferenceExpression)
            .steps(items![
                rel("FeatureReferenceMember"),
                rel("EmptyResultMember")
            ])
            .result(),
        "FeatureReferenceMember"
        | "ElementReferenceMember"
        | "FeatureChainMember"
        | "InstantiatedTypeMember" => membership(entry, label),
        "MetadataAccessExpression" => {
            create(Kind::MetadataAccessExpression).steps(items![rel("ElementReferenceMember")])
        }
        "InvocationExpression" => create(Kind::InvocationExpression).steps(items![
            rel("InstantiatedTypeMember"),
            rel("EmptyResultMember")
        ]),
        "ConstructorExpression" => create(Kind::ConstructorExpression).steps(items![
            rel("InstantiatedTypeMember"),
            rel("ConstructorResultMember")
        ]),
        "ConstructorResultMember" => {
            create(Kind::ReturnParameterMembership).steps(items![owned("ConstructorResult")])
        }
        "ConstructorResult" => create(Kind::Feature),
        "AssignmentTargetBinding" => {
            create(Kind::FeatureValue).steps(items![owned("NonFeatureChainPrimaryExpression")])
        }
        "NullExpression" => create(Kind::NullExpression),
        "LiteralBoolean" => {
            create(Kind::LiteralBoolean).steps(items![set("BooleanValue", Field::Value)
                .keyword()
                .datatype()])
        }
        "LiteralInteger" => {
            create(Kind::LiteralInteger).steps(items![set("DECIMAL_VALUE", Field::Value)])
        }
        "LiteralReal" => {
            create(Kind::LiteralRational).steps(items![set("RealValue", Field::Value).datatype()])
        }
        "LiteralString" => {
            create(Kind::LiteralString).steps(items![set("STRING_VALUE", Field::Value)])
        }
        "LiteralInfinity" => create(Kind::LiteralInfinity),
        "BooleanValue" | "RealValue" | "UnaryOperator" => unmapped(),
        _ => return argument(entry, label),
    })
}

// Membership.memberElement is typed by Element, including when a
// surrounding expression places a stronger constraint on the target.
fn membership(entry: &str, label: &str) -> Rule {
    let mut rule =
        create(Kind::Membership).refs(items![reference(Field::MemberElement, Kind::Element)]);
    // SysML 8.2.2.17.5 also gives FeatureChainMember a direct name form.
    if matches!(label, "FeatureReferenceMember" | "ElementReferenceMember")
        || (label == "FeatureChainMember" && entry == "sysml")
    {
        rule = rule.steps(items![set("QualifiedName", Field::MemberElement)]);
    }
    if matches!(label, "FeatureChainMember" | "InstantiatedTypeMember") {
        rule = rule
            .endpoints(&["QualifiedName"])
            .chain(ChainEnd::Target, &[], &[]);
    }
    rule
}

fn argument(entry: &str, label: &str) -> Option<Rule> {
    Some(match label {
        "ArgumentList" => fragment(Kind::Feature),
        "PositionalArgumentList" => fragment(Kind::Feature).steps(items![rel("ArgumentMember")]),
        "NamedArgumentList" => fragment(Kind::Feature).steps(items![rel("NamedArgumentMember")]),
        "ArgumentMember" => create(Kind::ParameterMembership)
            .steps(items![set("Argument", Field::OwnedMemberParameter)]),
        "Argument" => create(Kind::Feature).steps(items![rel("ArgumentValue")]),
        "ArgumentValue" => {
            create(Kind::FeatureValue).steps(items![set("OwnedExpression", Field::Value)])
        }
        "NamedArgumentMember" => create(Kind::ParameterMembership)
            .steps(items![set("NamedArgument", Field::OwnedMemberFeature)]),
        "NamedArgument" => {
            create(Kind::Feature).steps(items![rel("ParameterRedefinition"), rel("ArgumentValue")])
        }
        "ParameterRedefinition" => create(Kind::Redefinition)
            .steps(items![set("QualifiedName", Field::RedefinedFeature)])
            .refs(items![reference(Field::RedefinedFeature, Kind::Feature)]),
        "ArgumentExpressionMember" => {
            create(Kind::ParameterMembership).steps(items![owned("ArgumentExpression")])
        }
        "ArgumentExpression" => create(Kind::Feature).steps(items![rel("ArgumentExpressionValue")]),
        "ArgumentExpressionValue" if entry == "kerml" => {
            create(Kind::FeatureValue).steps(items![set("OwnedExpressionReference", Field::Value)])
        }
        "ArgumentExpressionValue" => {
            create(Kind::FeatureValue).steps(items![owned("OwnedExpressionReference")])
        }
        "OwnedExpressionReference" => create(Kind::FeatureReferenceExpression)
            .steps(items![rel("OwnedExpressionMember")])
            .result(),
        "OwnedExpressionMember" => create(Kind::FeatureMembership)
            .steps(items![set("OwnedExpression", Field::OwnedFeatureMember)]),
        // Postfix syntax passes the inner expression to the walker. It
        // constructs the parameter, feature and value from the operand.
        "SequenceExpressionListMember" => fragment(Kind::FeatureMembership).steps(items![set(
            "SequenceExpressionList",
            Field::OwnedMemberFeature
        )]),
        "BodyArgumentMember" => fragment(Kind::ParameterMembership)
            .steps(items![set("BodyArgument", Field::OwnedMemberParameter)]),
        "BodyArgument" => fragment(Kind::Feature).steps(items![rel("BodyArgumentValue")]),
        "BodyArgumentValue" => {
            fragment(Kind::FeatureValue).steps(items![set("BodyExpression", Field::Value)])
        }
        "BodyExpression" => create(Kind::FeatureReferenceExpression)
            .steps(items![rel("ExpressionBodyMember")])
            .result(),
        "ExpressionBodyMember" => create(Kind::FeatureMembership)
            .steps(items![set("ExpressionBody", Field::OwnedMemberFeature)]),
        "ExpressionBody" => create(Kind::Expression),
        "FunctionReferenceArgumentMember" => {
            fragment(Kind::ParameterMembership).steps(items![set(
                "FunctionReferenceArgument",
                Field::OwnedMemberParameter
            )])
        }
        "FunctionReferenceArgument" => {
            fragment(Kind::Feature).steps(items![rel("FunctionReferenceArgumentValue")])
        }
        "FunctionReferenceArgumentValue" => fragment(Kind::FeatureValue)
            .steps(items![set("FunctionReferenceExpression", Field::Value)]),
        "FunctionReferenceExpression" => create(Kind::FeatureReferenceExpression)
            .steps(items![rel("FunctionReferenceMember")])
            .result(),
        "FunctionReferenceMember" => create(Kind::FeatureMembership)
            .steps(items![set("FunctionReference", Field::OwnedMemberFeature)]),
        "FunctionReference" => create(Kind::Expression).steps(items![rel("ReferenceTyping")]),
        _ => return None,
    })
}
