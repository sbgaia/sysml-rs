use crate::{
    builder::{bindings::Mode, Build, Field, Id, SourceSpan},
    Kind,
};

fn add_if_missing(model: &mut Build, usage: Id) {
    // An explicitly declared range is itself a Multiplicity. Only inspect
    // direct members, so a cross feature's range stays on the cross feature.
    for id in model[usage].elements(Field::OwnedRelationship) {
        let member = &model[id];
        if member.kind.is_a(Kind::Membership)
            && member
                .elements(Field::OwnedRelatedElement)
                .any(|child| model[child].kind.is_a(Kind::Multiplicity))
        {
            return;
        }
    }

    let member = model.create(Kind::OwningMembership, SourceSpan::ABSENT);
    let multiplicity = model.create(Kind::Multiplicity, SourceSpan::ABSENT);
    model.bind(usage, Field::OwnedRelationship, member, Mode::Append);
    model.bind(
        member,
        Field::OwnedRelatedElement,
        multiplicity,
        Mode::Append,
    );
}

// Run after end marking, which covers both EndFeatureMembership and
// explicitly marked ends. KerML Feature ends do not synthesize members.
pub(super) fn add_end_multiplicities(model: &mut Build) {
    for index in 0..model.nodes.len() {
        let usage = &model.nodes[index];
        if usage.kind.is_a(Kind::Usage) && usage.flag(Field::IsEnd) {
            add_if_missing(model, Id(index as u32));
        }
    }
}

pub(super) fn add_default_multiplicities(model: &mut Build) {
    for index in 0..model.nodes.len() {
        let usage = &model.nodes[index];
        if !crate::builder::default_multiplicity_kind(usage.kind) {
            continue;
        }

        // A variant has no owningFeatureMembership. The variation's
        // featuring type cannot supply an owning type for the variant.
        let Some(member) = usage.owner.map(|id| &model[id]) else {
            continue;
        };
        if !member.kind.is_a(Kind::FeatureMembership)
            || !member
                .owner
                .is_some_and(|id| model[id].kind.is_a(Kind::Type))
        {
            continue;
        }

        // An explicit specialization suppresses the default even while its
        // target is unresolved.
        let suppressed = usage.elements(Field::OwnedRelationship).any(|id| {
            crate::builder::suppresses_default_multiplicity(model[id].kind)
                && !model[id].flag(Field::IsImplied)
        });
        if !suppressed {
            add_if_missing(model, Id(index as u32));
        }
    }
}
