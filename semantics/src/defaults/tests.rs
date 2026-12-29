use super::*;
use std::collections::BTreeSet;

fn has(d: &Defaults, path: &str) -> bool {
    d.candidates.iter().any(|r| r.path.join("::") == path)
}

#[test]
fn every_concrete_type_has_distinct_paths_and_the_right_relationship_family() {
    for &kind in crate::KINDS {
        let d = defaults(kind, &Facts::default());
        let mut seen = BTreeSet::new();
        for candidate in &d.candidates {
            assert!(seen.insert(candidate.path), "{kind:?}");
            let relation = if kind.is_a(Kind::Feature) {
                Kind::Subsetting
            } else if kind.is_a(Kind::Classifier) {
                Kind::Subclassification
            } else {
                Kind::Specialization
            };
            assert_eq!(candidate.relation, relation);
            assert!(candidate.expected.is_a(Kind::Type));
        }
        let eligible =
            !kind.is_abstract() && kind.is_a(Kind::Type) && kind != Kind::ConjugatedPortDefinition;
        assert_eq!(!seen.is_empty(), eligible, "{kind:?}");
    }
}

#[test]
fn specific_defaults_precede_ancestors_and_preserve_multiple_inheritance() {
    let facts = Facts::default();
    let part = defaults(Kind::PartUsage, &facts);
    assert_eq!(part.candidates[0].path, ["Parts", "parts"]);
    assert!(has(&part, "Items::items"));
    assert!(has(&part, "Occurrences::occurrences"));
    assert!(has(&part, "Base::things"));
    let metadata = defaults(Kind::MetadataDefinition, &facts);
    assert_eq!(metadata.candidates[0].path, ["Metadata", "MetadataItem"]);
    for path in [
        "Items::Item",
        "Metaobjects::Metaobject",
        "Objects::Object",
        "Occurrences::Occurrence",
        "Base::Anything",
    ] {
        assert!(has(&metadata, path), "{path}");
    }
    assert!(defaults(
        Kind::Class,
        &Facts {
            conjugated: true,
            ..facts
        }
    )
    .candidates
    .is_empty());
}

#[test]
fn unresolved_typing_keeps_the_unconditional_general_without_guessing() {
    let mut facts = Facts::default();
    facts.typing.pending = true;
    let d = defaults(Kind::Feature, &facts);
    assert!(!d.pending.is_empty());
    assert_eq!(d.candidates.len(), 1);
    assert_eq!(d.candidates[0].path, ["Base", "things"]);
    facts.typing.add(Kind::Structure);
    let known = defaults(Kind::Feature, &facts);
    assert!(!known.pending.is_empty());
    assert!(has(&known, "Objects::objects"));
    assert!(has(&known, "Occurrences::occurrences"));
    assert!(!has(&known, "Base::dataValues"));
    facts.typing.add(Kind::DataType);
    let both = defaults(Kind::Feature, &facts);
    assert!(has(&both, "Base::dataValues"));
    assert!(both.pending.is_empty());
}

#[test]
fn binary_conditional_is_decided_independently_for_owned_ends() {
    let mut facts = Facts::default();
    let unknown = defaults(Kind::ConnectionDefinition, &facts);
    assert!(!unknown.pending.is_empty());
    assert!(has(&unknown, "Connections::Connection"));
    assert!(!has(&unknown, "Connections::BinaryConnection"));
    for count in 0..=3 {
        facts.owned_ends = Some(count);
        let d = defaults(Kind::ConnectionDefinition, &facts);
        assert!(d.pending.is_empty());
        for path in [
            "Connections::BinaryConnection",
            "Objects::BinaryLinkObject",
            "Links::BinaryLink",
        ] {
            assert_eq!(has(&d, path), count == 2);
        }
    }
    facts.owned_ends = Some(2);
    facts.typing.add(Kind::AssociationStructure);
    let connector = defaults(Kind::Connector, &facts);
    assert!(has(&connector, "Links::links"));
    assert!(has(&connector, "Objects::binaryLinkObjects"));
}

#[test]
fn contextual_candidates_preserve_composition_and_member_roles() {
    let mut facts = Facts {
        owner: Some(Kind::PartDefinition),
        ..Default::default()
    };
    assert!(has(
        &defaults(Kind::PortUsage, &facts),
        "Parts::Part::ownedPorts"
    ));
    assert!(!has(
        &defaults(Kind::PartUsage, &facts),
        "Items::Item::subparts"
    ));
    facts.composite = true;
    assert!(has(
        &defaults(Kind::PartUsage, &facts),
        "Items::Item::subparts"
    ));
    facts.owner = Some(Kind::RequirementDefinition);
    facts.membership = Some(Kind::RequirementConstraintMembership);
    let unknown = defaults(Kind::RequirementUsage, &facts);
    assert!(!unknown.pending.is_empty());
    facts.assumption = Some(true);
    let assumption = defaults(Kind::RequirementUsage, &facts);
    assert!(has(
        &assumption,
        "Requirements::RequirementCheck::assumptions"
    ));
    assert!(!has(
        &assumption,
        "Requirements::RequirementCheck::subrequirements"
    ));
    assert!(has(
        &defaults(Kind::Invariant, &facts),
        "Performances::trueEvaluations"
    ));
    facts.negated = true;
    let d = defaults(Kind::Invariant, &facts);
    assert!(!has(&d, "Performances::trueEvaluations"));
    assert!(has(&d, "Performances::falseEvaluations"));
}

#[test]
fn the_transfer_default_requires_an_owned_end_for_every_flow_kind() {
    for kind in [
        Kind::Flow,
        Kind::FlowUsage,
        Kind::SuccessionFlow,
        Kind::SuccessionFlowUsage,
    ] {
        for count in [None, Some(0), Some(1), Some(2)] {
            let facts = Facts {
                owned_ends: count,
                ..Facts::default()
            };
            let answer = defaults(kind, &facts);
            assert_eq!(
                has(&answer, "Transfers::flowTransfers"),
                count.is_some_and(|n| n > 0),
                "{kind:?} with {count:?} ends"
            );
        }
    }
}

#[test]
fn usage_collections_distinguish_references_from_composite_features() {
    // SysML 8.4 limits each of these collections to composite usages. The
    // abbreviated OCL of some rules only tests the owning type.
    use Kind::*;
    let subcalculations = "Calculations::Calculation::subcalculations";
    let checked = "Items::Item::checkedConstraints";
    let subviews = "Views::View::subviews";
    let subrenderings = "Views::Rendering::subrenderings";
    for (feature, owner, path, reference, composite) in [
        (
            CalculationUsage,
            CalculationDefinition,
            subcalculations,
            false,
            true,
        ),
        (
            CalculationUsage,
            CalculationUsage,
            subcalculations,
            false,
            true,
        ),
        (
            CalculationUsage,
            ActionDefinition,
            subcalculations,
            false,
            false,
        ),
        (
            UseCaseUsage,
            UseCaseDefinition,
            subcalculations,
            false,
            true,
        ),
        (RequirementUsage, ConnectionDefinition, checked, false, true),
        (ConstraintUsage, ItemUsage, checked, false, true),
        (ConstraintUsage, ActionUsage, checked, false, false),
        (ViewUsage, ViewDefinition, subviews, false, true),
        (ViewUsage, ViewUsage, subviews, false, true),
        (ViewUsage, ItemDefinition, subviews, false, false),
        (
            RenderingUsage,
            RenderingDefinition,
            subrenderings,
            false,
            true,
        ),
        (RenderingUsage, ViewDefinition, subrenderings, false, false),
    ] {
        for (is_composite, expected) in [(false, reference), (true, composite)] {
            let facts = Facts {
                owner: Some(owner),
                composite: is_composite,
                ..Facts::default()
            };
            assert_eq!(
                has(&defaults(feature, &facts), path),
                expected,
                "{feature:?} in {owner:?}, composite={is_composite}"
            );
        }
    }
}
