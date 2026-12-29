//! Names that a feature takes from a role, such as a parameter by position,
//! and that an open general could still supply.
use super::Names;
use crate::batch::Field;
use crate::{Handle, Kind, Result};
use std::collections::HashSet;

enum Step {
    General(Option<Handle>),
    /// What a feature redefines in its own role is one of its generals.
    Role(Handle),
}

impl Names<'_> {
    /// Whether an open general can supply the name before this role does. An
    /// end, a parameter, an objective or the rendering of a view takes its
    /// name from the first general with a feature in its place. Generals
    /// count in the order of the owner's specializations.
    pub(super) fn awaits_general(&self, feature: Handle, role: Option<Handle>) -> Result<bool> {
        self.awaits(feature, role, &mut HashSet::new())
    }

    fn awaits(
        &self,
        feature: Handle,
        role: Option<Handle>,
        checked: &mut HashSet<Handle>,
    ) -> Result<bool> {
        let b = self.batch;
        let Some(owner) = b.owning_type(feature)? else {
            return Ok(false);
        };
        if let Some(call) = b.constructor_of(owner)? {
            return Ok(role.is_none() && self.check_callee(call).is_err());
        }
        if !self.has_place(feature)? {
            return Ok(false);
        }
        let kind = self.place_by_kind(feature)?;
        let mut source = role.map(|r| b.owning_type(r)).transpose()?.flatten();
        let mut seen = HashSet::new();
        let mut todo = vec![Step::General(Some(owner))];
        if b.kind(owner)? == Kind::InvocationExpression {
            if let Some(member) = b.designation(owner)? {
                todo.push(Step::General(b.session.store.get(member)?.target));
            }
        }
        while let Some(step) = todo.pop() {
            let general = match step {
                Step::General(None) => return Ok(true),
                Step::General(Some(general)) => general,
                Step::Role(h) => {
                    // Without a role here every general of the owner counts.
                    let known = role.map(|_| self.role(h)).transpose()?.flatten();
                    if checked.insert(h) && self.awaits(h, known, checked)? {
                        return Ok(true);
                    }
                    continue;
                }
            };
            if source == Some(general) {
                return Ok(false);
            }
            if !seen.insert(general) {
                continue;
            }
            // While a general is open, the role can still be the one of the
            // library. A nearer feature then has the name.
            if let Some(kind) = kind.filter(|_| general != owner) {
                let nearer = b.own_role_feature(general, kind)?;
                if nearer.is_some() && nearer != role {
                    source = None;
                }
            }
            let first = todo.len();
            let mut last = None;
            let mut placed = b.has_unresolved() && self.takes_role(general)?;
            // An open keyword can name a base type, which then replaces the
            // default general.
            let mut keyword = false;
            for edge in b.related_children(general, false) {
                let rel = b.session.store.get(edge)?;
                if rel.kind.is_a(Kind::Specialization) && rel.source.is_none_or(|s| s == general) {
                    if keyword && b.is_required(edge)? {
                        todo.push(Step::General(None));
                    }
                    if placed && rel.kind.is_a(Kind::Redefinition) {
                        todo.push(Step::Role(general));
                        placed = false;
                    }
                    todo.push(Step::General(rel.target));
                } else if rel.kind == Kind::FeatureChaining {
                    last = Some(rel.target);
                } else if let Some(tag) =
                    rel.target.filter(|_| rel.kind.is_a(Kind::OwningMembership))
                {
                    keyword |= b.kind(tag)?.is_a(Kind::MetadataFeature)
                        && b.owned_relationships(tag, Kind::FeatureTyping)
                            .any(|t| b.session.store.nodes()[t.slot()].target.is_none());
                }
            }
            if placed {
                todo.push(Step::Role(general));
                todo.extend(self.role(general)?.map(|t| Step::General(Some(t))));
            }
            if keyword {
                todo.push(Step::General(None));
            }
            todo.extend(last.map(Step::General));
            todo[first..].reverse();
        }
        Ok(false)
    }

    // Whether a general of the owner can have a feature in the same place.
    fn has_place(&self, feature: Handle) -> Result<bool> {
        let b = self.batch;
        Ok(self.place_by_kind(feature)?.is_some()
            || b.session.store.get(feature)?.is_end
            || b.scalar_text(feature, Field::Direction).is_some())
    }

    // The membership that gives the feature its role.
    fn place_by_kind(&self, feature: Handle) -> Result<Option<Kind>> {
        let b = self.batch;
        let holder = b.parent(feature)?.map(|m| b.kind(m)).transpose()?;
        let kinds = [Kind::ObjectiveMembership, Kind::ViewRenderingMembership];
        Ok(holder.filter(|k| kinds.contains(k)))
    }

    // A stated redefinition stands in the place of the one by role.
    fn takes_role(&self, h: Handle) -> Result<bool> {
        let b = self.batch;
        let mut stated = b.owned_relationships(h, Kind::Redefinition);
        Ok(b.kind(h)?.is_a(Kind::Feature)
            && self.has_place(h)?
            && !stated.any(|r| b.is_implied(r) == Ok(false)))
    }

    // What the feature redefines in its role, installed or planned.
    fn role(&self, feature: Handle) -> Result<Option<Handle>> {
        let b = self.batch;
        let mut stored = b.owned_relationships(feature, Kind::Redefinition);
        if let Some(edge) = stored.next() {
            return Ok(b.session.store.get(edge)?.target);
        }
        if let Some(targets) = b.session.role_redefinitions.get(&feature) {
            return Ok(targets.first().copied());
        }
        self.planned_role(feature)
    }
}
