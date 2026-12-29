//! Normalize transition features before naming, then insert omitted sources.
use crate::builder::{bindings::Mode, Build, Field, Id, Reference, SourceSpan, Value};
use crate::Kind;
use std::collections::HashMap;

fn parameter(model: &Build, action: Id, position: usize) -> Option<Id> {
    let membership = model[action]
        .elements(Field::OwnedRelationship)
        .filter(|&m| model[m].kind.is_a(Kind::ParameterMembership))
        .nth(position)?;
    model[membership]
        .elements(Field::OwnedRelatedElement)
        .next()
}

// The first trigger's input supplies the name of the transition's second
// parameter. Its first parameter represents the source.
fn name_payload(model: &mut Build, transition: Id, action: Id) {
    let Some(to) = parameter(model, transition, 1) else {
        return;
    };
    if model[to].text(Field::DeclaredName).is_some() {
        return;
    }
    if let Some(name) =
        parameter(model, action, 0).and_then(|from| model[from].text(Field::DeclaredName))
    {
        model.scalar(to, Field::DeclaredName, name.to_owned(), Mode::Set);
    }
}

pub(super) fn complete_transitions(model: &mut Build) {
    for index in 0..model.nodes.len() {
        let transition = Id(index as u32);
        if model[transition].kind != Kind::TransitionUsage {
            continue;
        }
        let mut trigger = None;
        for id in model[transition].elements(Field::OwnedRelationship) {
            let member = &model[id];
            if member.kind.is_a(Kind::TransitionFeatureMembership)
                && member.text(Field::Kind) == Some("trigger")
            {
                trigger = member.elements(Field::OwnedRelatedElement).next();
                break;
            }
        }

        if let Some(action) = trigger {
            name_payload(model, transition, action);
        }
    }
}

fn owner(model: &Build, feature: Id) -> Option<Id> {
    model[model[feature].owner?].owner
}

fn predecessor(model: &Build, feature: Id) -> bool {
    let node = &model[feature];
    if !node.kind.is_a(Kind::Feature) {
        return false;
    }
    if node.text(Field::Direction).is_some()
        && owner(model, feature).is_some_and(|id| {
            model[id].kind.is_a(Kind::Behavior) || model[id].kind.is_a(Kind::Step)
        })
    {
        return false;
    }
    if !node.kind.is_a(Kind::Connector) {
        return true;
    }
    // A message is a FlowUsage without owned end features.
    node.kind.is_a(Kind::FlowUsage)
        && !node.elements(Field::OwnedRelationship).any(|m| {
            model[m].kind.is_a(Kind::FeatureMembership)
                && model[m].elements(Field::OwnedRelatedElement).any(|f| {
                    model[f].kind.is_a(Kind::Feature)
                        && (model[m].kind.is_a(Kind::EndFeatureMembership)
                            || model[f]
                                .assigned(Field::IsEnd)
                                .any(|flag| *flag == Value::Flag(true)))
                })
        })
}

// Index an affected type once. A long run of target transitions shares the
// preceding feature and must not rescan all earlier siblings at each step.
// The membership of `first a;` stands for the feature that it names.
fn index_sources(model: &Build, scope: Id, sources: &mut HashMap<Id, Option<Id>>) {
    let state =
        model[scope].kind.is_a(Kind::StateDefinition) || model[scope].kind.is_a(Kind::StateUsage);
    let mut previous = None;
    for id in model[scope].elements(Field::OwnedRelationship) {
        let relation = &model[id];
        if !relation.kind.is_a(Kind::Membership) {
            continue;
        }
        let field = if relation.kind.is_a(Kind::OwningMembership) {
            Field::OwnedRelatedElement
        } else {
            Field::MemberElement
        };
        let Some(member) = relation.elements(field).next() else {
            // An alias has a name. It declares no usage and is skipped.
            let named = relation.text(Field::MemberName).is_some()
                || relation.text(Field::MemberShortName).is_some();
            if !state && relation.kind == Kind::Membership && !named {
                previous = Some(id);
            }
            continue;
        };
        if model[member].kind.is_a(Kind::TransitionUsage) {
            if model[member].owner == Some(id) {
                sources.insert(member, previous);
            }
        } else if predecessor(model, member)
            // SysML 7.18.3 allows the preceding state or the entry action.
            && (!state
                || model[member].kind.is_a(Kind::StateUsage)
                || (relation.kind == Kind::StateSubactionMembership
                    && relation.text(Field::Kind) == Some("entry")))
        {
            previous = Some(member);
        }
    }
}

pub(super) fn add_transition_sources(model: &mut Build) {
    let mut sources = HashMap::new();
    let mut named = Vec::new();
    for index in 0..model.nodes.len() {
        let transition = Id(index as u32);
        let node = &model[transition];
        if node.kind != Kind::TransitionUsage {
            continue;
        }
        let first = node
            .elements(Field::OwnedRelationship)
            .find(|&m| model[m].kind.is_a(Kind::Membership));
        // A written source may still have an unresolved memberElement.
        if first.is_some_and(|m| !model[m].kind.is_a(Kind::ParameterMembership)) {
            continue;
        }
        if !sources.contains_key(&transition) {
            if let Some(scope) =
                owner(model, transition).filter(|&id| model[id].kind.is_a(Kind::Type))
            {
                index_sources(model, scope, &mut sources);
            }
        }
        let membership = model.create(Kind::Membership, SourceSpan::ABSENT);
        match sources.get(&transition) {
            Some(&Some(first)) if model[first].kind == Kind::Membership => {
                named.push((membership, first));
            }
            Some(&Some(feature)) => {
                model.bind(membership, Field::MemberElement, feature, Mode::Set);
            }
            _ => (),
        }
        model.bind(
            transition,
            Field::OwnedRelationship,
            membership,
            Mode::Append,
        );
        let values = &mut model[transition].values;
        let first = values
            .iter()
            .position(|v| v.field == Field::OwnedRelationship)
            .unwrap();
        values[first..].rotate_right(1);
    }
    name_sources(model, &named);
}

// Each source refers to the same name as the membership of `first`.
fn name_sources(model: &mut Build, named: &[(Id, Id)]) {
    if named.is_empty() {
        return;
    }
    let written: HashMap<_, _> = model.references.iter().map(|r| (r.owner, r)).collect();
    let copy = |&(owner, first)| {
        let reference = written.get(&first)?;
        Some(Reference {
            owner,
            text: reference.text.clone(),
            ..**reference
        })
    };
    let references: Vec<_> = named.iter().filter_map(copy).collect();
    model.references.extend(references);
}
