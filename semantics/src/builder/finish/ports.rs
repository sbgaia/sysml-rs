//! A port conjugator may omit its original port only when the containment
//! path identifies that port uniquely. An unresolved name is explicit input.
use crate::builder::{bindings::Mode, Build, BuildRecord, Field, Id, Value};
use crate::Kind;
use std::collections::HashSet;

fn parent(model: &Build, child: Id, side: Field) -> Option<Id> {
    let owner = model[child].owner?;
    let record = model.nodes.get(owner.0 as usize)?;
    let other = if side == Field::OwnedRelationship {
        Field::OwnedRelatedElement
    } else {
        Field::OwnedRelationship
    };
    (record.elements(side).filter(|&id| id == child).count() == 1
        && !record.elements(other).any(|id| id == child))
    .then_some(owner)
}

fn single(record: &BuildRecord, field: Field, id: Id) -> bool {
    record.assigned(field).eq([&Value::Element(id)])
}

fn consistent(record: &BuildRecord, field: Field, id: Id) -> bool {
    record.assigned(field).next().is_none() || single(record, field, id)
}

fn reciprocal_ancestors(model: &Build, mut element: Id) -> bool {
    // At most one visit per element on any well-formed containment path.
    for _ in 0..model.nodes.len() {
        if model[element].owner.is_none() {
            return true;
        }
        let Some(rel) = parent(model, element, Field::OwnedRelatedElement) else {
            return false;
        };
        if !model[rel].kind.is_a(Kind::Relationship) {
            return false;
        }
        let Some(owner) = parent(model, rel, Field::OwnedRelationship) else {
            return false;
        };
        element = owner;
    }
    false
}

fn original_port(model: &Build, conjugator: Id, conjugated: Id) -> Option<Id> {
    let relation = &model[conjugator];
    if !single(relation, Field::ConjugatedType, conjugated)
        || !consistent(relation, Field::Source, conjugated)
        || relation
            .assigned(Field::OwnedRelatedElement)
            .next()
            .is_some()
    {
        return None;
    }
    for id in model[conjugated].elements(Field::OwnedRelationship) {
        if id != conjugator && model.nodes.get(id.0 as usize)?.kind.is_a(Kind::Conjugation) {
            return None;
        }
    }
    let member = parent(model, conjugated, Field::OwnedRelatedElement)?;
    if model[member].kind != Kind::OwningMembership
        || !single(&model[member], Field::OwnedRelatedElement, conjugated)
        || !consistent(&model[member], Field::MemberElement, conjugated)
    {
        return None;
    }
    let port = parent(model, member, Field::OwnedRelationship)?;
    (model[port].kind.is_a(Kind::PortDefinition) && reciprocal_ancestors(model, port))
        .then_some(port)
}

pub(super) fn complete_port_conjugations(model: &mut Build) {
    let pending: HashSet<_> = model
        .references
        .iter()
        .filter_map(|r| {
            let node = model.nodes.get(r.owner.0 as usize)?;
            node.kind.is_a(Kind::PortConjugation).then_some(r.owner)
        })
        .collect();
    for index in 0..model.nodes.len() {
        let id = Id(index as u32);
        if !model[id].kind.is_a(Kind::PortConjugation) {
            continue;
        }
        let Some(conjugated) = parent(model, id, Field::OwnedRelationship) else {
            continue;
        };
        if !model[conjugated].kind.is_a(Kind::ConjugatedPortDefinition)
            || !consistent(&model[id], Field::ConjugatedPortDefinition, conjugated)
        {
            continue;
        }
        // This alias is derived from the owner even when the target is explicit.
        if model[id]
            .assigned(Field::ConjugatedPortDefinition)
            .next()
            .is_none()
        {
            model[id].set(
                Field::ConjugatedPortDefinition,
                Value::Element(conjugated),
                Mode::Set,
            );
        }
        if pending.contains(&id)
            || [
                Field::OriginalType,
                Field::OriginalPortDefinition,
                Field::Target,
            ]
            .iter()
            .any(|&field| model[id].assigned(field).next().is_some())
        {
            continue;
        }
        if let Some(original) = original_port(model, id, conjugated) {
            for field in [Field::OriginalPortDefinition, Field::OriginalType] {
                model[id].set(field, Value::Element(original), Mode::Set);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::{Reference, SourceSpan};

    const SPAN: SourceSpan = SourceSpan { start: 5, end: 9 };

    fn port(model: &mut Build) -> [Id; 4] {
        let original = model.create(Kind::PortDefinition, SPAN);
        let member = model.create(Kind::OwningMembership, SPAN);
        let conjugated = model.create(Kind::ConjugatedPortDefinition, SPAN);
        let relation = model.create(Kind::PortConjugation, SPAN);
        model.bind(original, Field::OwnedRelationship, member, Mode::Append);
        model.bind(member, Field::OwnedRelatedElement, conjugated, Mode::Append);
        model.bind(conjugated, Field::OwnedRelationship, relation, Mode::Append);
        model[relation].set(Field::ConjugatedType, Value::Element(conjugated), Mode::Set);
        [original, member, conjugated, relation]
    }

    #[test]
    fn original_comes_from_membership_without_creating_more_nodes() {
        let mut model = Build::default();
        let [original, _, conjugated, relation] = port(&mut model);
        for _ in 0..2 {
            complete_port_conjugations(&mut model);
            assert!(single(&model[relation], Field::OriginalType, original));
            assert!(single(
                &model[relation],
                Field::OriginalPortDefinition,
                original
            ));
            assert!(single(
                &model[relation],
                Field::ConjugatedPortDefinition,
                conjugated
            ));
            assert_eq!(model[relation].values.len(), 4);
            assert_eq!(model.nodes.len(), 4);
        }
    }

    #[test]
    fn pending_or_explicit_originals_are_preserved_per_conjugator() {
        let mut model = Build::default();
        let [_, _, _, pending] = port(&mut model);
        model.references.push(Reference {
            owner: pending,
            field: Field::OriginalType,
            expected: Kind::PortDefinition,
            span: SPAN,
            text: "Other".into(),
        });
        let [_, _, _, explicit] = port(&mut model);
        let other = model.create(Kind::Class, SPAN);
        model[explicit].set(Field::OriginalType, Value::Element(other), Mode::Set);
        let [healthy, _, _, complete] = port(&mut model);
        complete_port_conjugations(&mut model);
        assert!(model[pending]
            .assigned(Field::OriginalType)
            .next()
            .is_none());
        assert_eq!(model.references[0].text, "Other");
        assert!(single(&model[explicit], Field::OriginalType, other));
        for id in [pending, explicit] {
            assert!(model[id]
                .assigned(Field::OriginalPortDefinition)
                .next()
                .is_none());
        }
        assert!(single(
            &model[complete],
            Field::OriginalPortDefinition,
            healthy
        ));
    }

    #[test]
    fn broken_ambiguous_or_cyclic_ownership_never_supplies_a_default() {
        for damage in 0..10 {
            let mut model = Build::default();
            let [original, member, conjugated, relation] = port(&mut model);
            let extra = model.create(Kind::OwningMembership, SPAN);
            match damage {
                0 => model[original].values.clear(),
                1 => model[member].kind = Kind::Membership,
                2 => model[member].set(
                    Field::OwnedRelatedElement,
                    Value::Element(original),
                    Mode::Append,
                ),
                3 => {
                    model[relation].set(Field::ConjugatedType, Value::Element(original), Mode::Set)
                }
                4 => model[relation].set(
                    Field::OwnedRelatedElement,
                    Value::Element(extra),
                    Mode::Append,
                ),
                5 => model[member].set(Field::MemberElement, Value::Element(original), Mode::Set),
                6 => {
                    let competing = model.create(Kind::Conjugation, SPAN);
                    model.bind(
                        conjugated,
                        Field::OwnedRelationship,
                        competing,
                        Mode::Append,
                    );
                }
                7 => {
                    model.bind(conjugated, Field::OwnedRelationship, extra, Mode::Append);
                    model[extra].set(
                        Field::OwnedRelatedElement,
                        Value::Element(original),
                        Mode::Append,
                    );
                    model[original].owner = Some(extra);
                }
                8 => model[conjugated].set(
                    Field::OwnedRelationship,
                    Value::Element(relation),
                    Mode::Append,
                ),
                9 => model[original].owner = Some(extra),
                _ => unreachable!(),
            }
            complete_port_conjugations(&mut model);
            assert!(
                model[relation]
                    .assigned(Field::OriginalType)
                    .next()
                    .is_none(),
                "{damage}"
            );
        }
    }
}
