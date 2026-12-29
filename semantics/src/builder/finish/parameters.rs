//! Supply the input parameters a send or accept action leaves unwritten.
use crate::builder::{bindings::Mode, Build, Field, Id, SourceSpan};
use crate::Kind;

/// validateSendActionParameters and validateAcceptActionUsageParameters count
/// owned inputs "whether or not they have FeatureValues" (SysML 8.3.17). The
/// notation stops at the last argument. Directed body features can supply
/// subsequent inputs (7.17.7 and 7.17.8). Preserve their identities.
pub(super) fn add_omitted_inputs(model: &mut Build) {
    for index in 0..model.nodes.len() {
        let action = Id(index as u32);
        let required = match model[action].kind {
            Kind::SendActionUsage => 3,
            Kind::AcceptActionUsage => 2,
            _ => continue,
        };
        let mut inputs = 0;
        let mut following = None;
        for id in model[action].elements(Field::OwnedRelationship) {
            if !model[id].kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            if model[id]
                .elements(Field::OwnedRelatedElement)
                .any(|f| matches!(model[f].text(Field::Direction), Some("in" | "inout")))
            {
                inputs += 1;
                following = None;
            } else {
                following.get_or_insert(id);
            }
        }
        let start = model[action].values.len();
        for _ in inputs..required {
            let membership = model.create(Kind::ParameterMembership, SourceSpan::ABSENT);
            let parameter = model.create(Kind::ReferenceUsage, SourceSpan::ABSENT);
            model.scalar(parameter, Field::Direction, "in".into(), Mode::Set);
            model.bind(
                membership,
                Field::OwnedRelatedElement,
                parameter,
                Mode::Append,
            );
            model.bind(action, Field::OwnedRelationship, membership, Mode::Append);
        }
        // Keep the new parameters together before any trailing outputs.
        if let Some(first) = following {
            let values = &mut model[action].values;
            if let Some(at) = values[..start]
                .iter()
                .position(|v| v.value == crate::builder::Value::Element(first))
            {
                values[at..].rotate_left(start - at);
            }
        }
    }
}
