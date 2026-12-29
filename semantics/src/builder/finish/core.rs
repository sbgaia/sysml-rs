//! Ownership-dependent projections applied after construction. A typed end
//! remains stored separately from any source, target or member read alias.

use crate::builder::{
    bindings::{source_end, source_owner, target_end, target_member, Mode},
    Build, BuildRecord, Field, Id, Value,
};
use crate::Kind;

fn ids(model: &Build) -> impl Iterator<Item = Id> {
    (0..model.nodes.len() as u32).map(Id)
}

/// The inverse of ownedRelationship. A relationship may itself be a
/// membership's ownedRelatedElement, in which case that membership is not
/// the source of the relationship.
fn holder(model: &Build, relationship: Id) -> Option<Id> {
    let owner = model[relationship].owner?;
    if model[owner].kind.is_a(Kind::Relationship)
        && model[owner]
            .elements(Field::OwnedRelatedElement)
            .any(|x| x == relationship)
    {
        None
    } else {
        Some(owner)
    }
}

fn nonempty(node: &BuildRecord, field: Field) -> Option<&str> {
    node.text(field).filter(|text| !text.is_empty())
}

fn declared(model: &Build, member: Id, field: Field) -> Option<String> {
    let m = &model[member];
    m.elements(Field::OwnedRelatedElement)
        .chain(m.elements(Field::MemberElement))
        .find_map(|child| {
            if field == Field::DeclaredName
                && model[child].kind == Kind::ConjugatedPortDefinition
                && m.kind.is_a(Kind::OwningMembership)
                && model[child].owner == Some(member)
            {
                let owner = holder(model, member)?;
                return crate::builder::conjugate_name(model[owner].kind, model[owner].text(field));
            }
            nonempty(&model[child], field).map(String::from)
        })
}

/// Before binding, only the retained reference spelling is available. The
/// resolution pass can later refute or revise a reference-derived name.
fn projected_name(model: &Build, member: Id, sites: &[Option<usize>]) -> Option<String> {
    let m = &model[member];
    if let Some(name) = declared(model, member, Field::DeclaredName) {
        return Some(name);
    }
    let result = if m.kind == Kind::ReturnParameterMembership {
        let owner = holder(model, member).map(|id| model[id].kind);
        Some(crate::builder::return_member_name(owner)?)
    } else {
        None
    };
    let site = |id: Id, field: Field| {
        let r = &model.references[sites[id.0 as usize]?];
        if r.field != field {
            return None;
        }
        r.path().ok()?.parts.pop()
    };
    for child in m.elements(Field::OwnedRelatedElement) {
        let usage = &model[child];
        let k = usage.kind;
        let variant = m.kind == Kind::VariantMembership;
        if !variant && k.naming_target(m.kind).is_none() {
            continue;
        }
        for relationship in usage.elements(Field::OwnedRelationship) {
            if !model[relationship].kind.is_a(Kind::ReferenceSubsetting) {
                continue;
            }
            if usage.text(Field::DeclaredShortName).is_some() {
                return None;
            }
            if let Some(name) = site(relationship, Field::ReferencedFeature) {
                return Some(name);
            }
            if variant {
                continue;
            }
            for feature in model[relationship].elements(Field::OwnedRelatedElement) {
                if let Some(last) = model[feature]
                    .elements(Field::OwnedRelationship)
                    .filter(|&id| model[id].kind.is_a(Kind::FeatureChaining))
                    .last()
                {
                    if let Some(name) = site(last, Field::ChainingFeature) {
                        return Some(name);
                    }
                }
            }
        }
    }
    let mut redefines = false;
    for owner in m
        .elements(Field::OwnedRelationship)
        .chain(m.elements(Field::OwnedRelatedElement))
    {
        for edge in model[owner].elements(Field::OwnedRelationship) {
            if !model[edge].kind.is_a(Kind::Redefinition) {
                continue;
            }
            redefines = true;
            if let Some(name) = site(edge, Field::RedefinedFeature) {
                return model[owner]
                    .text(Field::DeclaredShortName)
                    .is_none()
                    .then_some(name);
            }
        }
    }
    // A written redefinition decides the name, and a chain has none to give.
    result.filter(|_| !redefines).map(str::to_owned)
}

pub(super) fn name_memberships(model: &mut Build) {
    let mut sites = vec![None; model.nodes.len()];
    for (i, r) in model.references.iter().enumerate() {
        if matches!(
            r.field,
            Field::ReferencedFeature | Field::RedefinedFeature | Field::ChainingFeature
        ) {
            sites[r.owner.0 as usize].get_or_insert(i);
        }
    }
    for id in ids(model) {
        if !model[id].kind.is_a(Kind::Membership) {
            continue;
        }
        if nonempty(&model[id], Field::MemberName).is_none() {
            if let Some(name) = projected_name(model, id, &sites) {
                model[id].set(Field::MemberName, Value::Text(name), Mode::Set);
            }
        }
        if nonempty(&model[id], Field::MemberShortName).is_none() {
            if let Some(short) = declared(model, id, Field::DeclaredShortName) {
                model[id].set(Field::MemberShortName, Value::Text(short), Mode::Set);
            }
        }
    }
}

pub(super) fn direct_parameters(model: &mut Build) {
    for id in ids(model) {
        if !model[id].kind.is_a(Kind::ParameterMembership) {
            continue;
        }
        let result = model[id].kind.is_a(Kind::ReturnParameterMembership);
        if !result
            && holder(model, id).is_some_and(|owner| {
                model[owner].kind.is_a(Kind::OperatorExpression)
                    && model[owner].text(Field::Operator) == Some("if")
            })
        {
            model[id].set(Field::Visibility, Value::Text("private".into()), Mode::Set);
        }
        let parameters = model[id]
            .elements(Field::OwnedRelatedElement)
            .collect::<Vec<_>>();
        for parameter in parameters {
            let p = &mut model[parameter];
            if p.kind.is_a(Kind::Feature) && p.text(Field::Direction).is_none() {
                p.set(
                    Field::Direction,
                    Value::Text(if result { "out" } else { "in" }.into()),
                    Mode::Set,
                );
            }
        }
    }
}

pub(super) fn mark_end_features(model: &mut Build) {
    for id in ids(model) {
        if model[id].kind != Kind::EndFeatureMembership {
            continue;
        }
        let ends = model[id]
            .elements(Field::OwnedRelatedElement)
            .collect::<Vec<_>>();
        for end in ends {
            if model[end].kind.is_a(Kind::Feature) {
                model[end].set(Field::IsEnd, Value::Flag(true), Mode::Set);
            }
        }
    }
}

/// A variant takes its enclosing variation's featuring type. This pass
/// precedes creation of any implied TypeFeaturing relationships.
pub(super) fn expected_featuring_type(model: &Build, mut usage: Id) -> Option<Id> {
    for _ in 0..model.nodes.len() {
        let membership = model[usage].owner?;
        let owner = holder(model, membership)?;
        if model[membership].kind.is_a(Kind::FeatureMembership) {
            return model[owner].kind.is_a(Kind::Type).then_some(owner);
        }
        if !model[owner].kind.is_a(Kind::Usage) || !model[owner].flag(Field::IsVariation) {
            return None;
        }
        usage = owner;
    }
    None
}

pub(super) fn set_composition(model: &mut Build) {
    for id in ids(model) {
        let node = &model[id];
        let kind = node.kind;
        if !kind.is_a(Kind::Usage) {
            continue;
        }
        let feature = expected_featuring_type(model, id).map(|owner| model[owner].kind);
        let allowed = feature.is_some_and(|ty| {
            !kind.is_a(Kind::PortUsage) || ty.is_a(Kind::PortDefinition) || ty.is_a(Kind::PortUsage)
        }) && node.text(Field::Direction).is_none()
            && !node.flag(Field::IsEnd);
        let default = kind == Kind::Usage
            || (kind.is_a(Kind::OccurrenceUsage) && !kind.is_a(Kind::EventOccurrenceUsage));
        // The notation makes every control node composite, also a directed one.
        let clear = !allowed && !kind.is_a(Kind::ControlNode);
        if clear && node.flag(Field::IsComposite) {
            model[id].set(Field::IsComposite, Value::Flag(false), Mode::Set);
        } else if allowed && default && node.assigned(Field::IsComposite).next().is_none() {
            model[id].set(Field::IsComposite, Value::Flag(true), Mode::Set);
        }
    }
}

pub(super) fn fill_source_ends(model: &mut Build) {
    for id in ids(model) {
        let kind = model[id].kind;
        if !kind.is_a(Kind::Relationship) {
            continue;
        }
        let Some(owner) = holder(model, id) else {
            continue;
        };
        let field = if kind.is_a(Kind::Annotation) {
            if model[owner].kind.is_a(Kind::AnnotatingElement) {
                continue;
            }
            Field::AnnotatedElement
        } else {
            let Some((field, expected)) = source_end(kind) else {
                continue;
            };
            if !model[owner].kind.is_a(expected) {
                continue;
            }
            field
        };
        if model[id].elements(field).next().is_none() {
            model[id].set(field, Value::Element(owner), Mode::Set);
        }
    }
}

pub(super) fn set_definition_and_usage_flags(model: &mut Build) {
    for node in &mut model.nodes {
        if (node.kind.is_a(Kind::Definition) || node.kind.is_a(Kind::Usage))
            && node.flag(Field::IsVariation)
        {
            node.set(Field::IsAbstract, Value::Flag(true), Mode::Set);
        }
        if node.kind.is_a(Kind::ConnectionDefinition) {
            node.set(Field::IsSufficient, Value::Flag(true), Mode::Set);
        }
    }
}

pub(super) fn protect_loop_variables(model: &mut Build) {
    for id in ids(model) {
        if !model[id].kind.is_a(Kind::ForLoopActionUsage) {
            continue;
        }
        let first = model[id]
            .elements(Field::OwnedRelationship)
            .find_map(|member| {
                if !model[member].kind.is_a(Kind::FeatureMembership) {
                    return None;
                }
                let feature = model[member].elements(Field::OwnedRelatedElement).next()?;
                model[feature]
                    .kind
                    .is_a(Kind::Feature)
                    .then_some((member, feature))
            });
        if let Some((member, feature)) = first {
            if model[feature].kind.is_a(Kind::ReferenceUsage)
                && matches!(model[member].text(Field::Visibility), None | Some("public"))
            {
                model[member].set(
                    Field::Visibility,
                    Value::Text("protected".into()),
                    Mode::Set,
                );
            }
        }
    }
}

fn read_alias(
    record: &mut BuildRecord,
    alias: Field,
    stored: Field,
    expected: Kind,
    model_kinds: &[Kind],
) {
    if alias == stored {
        return;
    }
    let values = record
        .elements(stored)
        .filter(|id| model_kinds[id.0 as usize].is_a(expected))
        .collect::<Vec<_>>();
    for id in values {
        record.set(alias, Value::Projected(id), Mode::Append)
    }
}

/// Refresh relationship aliases as a read view for the completed source.
/// Explicit typed assignments remain available for linking and edits.
pub(super) fn project_endpoints(model: &mut Build, outside: &[Kind]) {
    let kinds = model.nodes.iter().map(|n| n.kind);
    let kinds = kinds.chain(outside.iter().copied()).collect::<Vec<_>>();
    for id in ids(model) {
        let kind = model[id].kind;
        if !kind.is_a(Kind::Relationship) {
            continue;
        }
        model[id].values.retain(|assignment| {
            !matches!(
                (assignment.field, &assignment.value),
                (
                    Field::Source | Field::Target | Field::MemberElement,
                    Value::Projected(_)
                )
            )
        });
        if kind.is_a(Kind::Connector) || kind.is_a(Kind::Association) {
            continue;
        }
        if let Some((field, expected)) = source_end(kind) {
            read_alias(&mut model[id], Field::Source, field, expected, &kinds);
        } else {
            let source = if kind.is_a(Kind::Annotation) {
                model[id]
                    .elements(Field::OwnedRelatedElement)
                    .find(|&x| model[x].kind.is_a(Kind::AnnotatingElement))
                    .or_else(|| {
                        holder(model, id).filter(|&x| model[x].kind.is_a(Kind::AnnotatingElement))
                    })
            } else {
                source_owner(kind).and_then(|expected| {
                    holder(model, id).filter(|&owner| model[owner].kind.is_a(expected))
                })
            };
            if let Some(source) = source {
                model[id].set(Field::Source, Value::Projected(source), Mode::Set)
            }
        }
        if let Some((field, expected)) = target_end(kind) {
            read_alias(&mut model[id], Field::Target, field, expected, &kinds);
        } else if let Some(expected) = target_member(kind) {
            let first = model[id].elements(Field::OwnedRelatedElement).next();
            if let Some(member) = first.filter(|&x| model[x].kind.is_a(expected)) {
                model[id].set(Field::MemberElement, Value::Projected(member), Mode::Set);
                model[id].set(Field::Target, Value::Projected(member), Mode::Set);
            }
        }
    }
}
