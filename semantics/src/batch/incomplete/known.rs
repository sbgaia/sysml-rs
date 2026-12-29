//! What is known of a list that an unresolved name can still change. Each
//! element is part of the complete list, whatever the name turns out to be.
use super::super::{
    operations::closure, properties::LinkRead, structure::distinct, Batch, LinkProperty,
};
use crate::builder::Field;
use crate::{Error, Handle, Kind, Result};
use std::collections::HashSet;

impl LinkRead {
    /// The part of a pending list that no unresolved name can take away.
    pub fn known(&self, batch: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        let batch = batch.as_ref();
        let known = batch.known_links(receiver, self.source())?;
        self.select(batch, known)
    }
}

impl Batch {
    pub(super) fn known_links(&self, h: Handle, property: LinkProperty) -> Result<Vec<Handle>> {
        use LinkProperty::*;
        match property {
            // Another type of the same end can replace each of them.
            End(_) | RelatedElement | RelatedType | TargetType
                if self.kind(h)?.is_a(Kind::Association) =>
            {
                Ok(Vec::new())
            }
            // The ends of its own are known even if it can inherit others.
            RelatedElement | RelatedFeature if self.kind(h)?.is_a(Kind::Connector) => {
                let mut known = self.links(h, End(Field::Source))?;
                known.extend(self.links(h, End(Field::Target))?);
                Ok(known)
            }
            TargetFeature => self.links(h, End(Field::Target)),
            End(_) | RelatedElement | RelatedType | TargetType | AnnotatedElement
            | ChainingFeature | TypeOperands(_) | Argument => self.links(h, property),
            Feature | FeatureMembership | DirectedFeature | Input | Output | EndFeature
            | Membership | Member => self.known_members(h, property),
            FeaturingTypes => self.known_domains(h),
            _ => Ok(Vec::new()),
        }
    }

    /// The stated generals of this type. A missing one can replace those
    /// that are implied.
    pub fn known_supertypes(&self, h: Handle) -> Result<Vec<Handle>> {
        self.resolved_supertypes(h, true)
    }

    fn resolved_supertypes(&self, h: Handle, exclude_implied: bool) -> Result<Vec<Handle>> {
        let mut edges = Vec::new();
        self.append_supertypes(h, exclude_implied, false, &mut edges)?;
        let mut known = edges.into_iter().filter_map(|(t, _)| t).collect();
        distinct(&mut known);
        Ok(known)
    }

    /// The type and the generals that it reaches through resolved names.
    pub fn known_all_supertypes(&self, h: Handle) -> Result<Vec<Handle>> {
        closure(h, |h| self.resolved_supertypes(h, false))
    }

    /// The feature and what it redefines through resolved names.
    pub fn known_all_redefined_features(&self, feature: Handle) -> Result<Vec<Handle>> {
        closure(feature, |h| {
            Ok(self.owned_redefinition_targets(h).flatten().collect())
        })
    }

    /// The nearest multiplicities on the branches that are resolved.
    pub fn known_multiplicities(&self, owner: Handle) -> Result<Vec<Handle>> {
        let mut known = Vec::new();
        let mut seen = HashSet::new();
        let mut todo = vec![owner];
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            let generals = match self.multiplicity(h) {
                Ok(Some(multiplicity)) => {
                    known.push(multiplicity);
                    continue;
                }
                Ok(None) => self.supertypes(h, false),
                Err(error) => Err(error),
            };
            todo.extend(match generals {
                Err(Error::Pending) => self.known_supertypes(h)?,
                generals => generals?,
            });
        }
        Ok(known)
    }

    /// The stated inputs of the types. A conjugation replaces
    /// them, and only features can be among them.
    pub fn known_typing_features(&self, feature: Handle) -> Result<Vec<Handle>> {
        let nodes = self.session.store.nodes();
        let mut known = self.known_supertypes(feature)?;
        let crossed: Vec<_> = self
            .owned_relationships(feature, Kind::CrossSubsetting)
            .filter_map(|edge| nodes[edge.slot()].target)
            .collect();
        known.retain(|t| nodes[t.slot()].kind.is_a(Kind::Feature) && !crossed.contains(t));
        Ok(known)
    }

    // The stated featuring types. Those of the first chaining feature follow.
    fn known_domains(&self, feature: Handle) -> Result<Vec<Handle>> {
        let mut known = Vec::new();
        let mut seen = HashSet::new();
        let mut next = Some(feature);
        while let Some(h) = next.filter(|&h| seen.insert(h)) {
            for edge in self.owned_relationships(h, Kind::TypeFeaturing) {
                if !self.is_required(edge)? {
                    known.extend(self.session.store.nodes()[edge.slot()].target);
                }
            }
            next = match self.first_chaining_feature(h) {
                Err(Error::Pending) => None,
                first => first?,
            };
        }
        distinct(&mut known);
        Ok(known)
    }

    // A declared member stays, whatever its type inherits or imports.
    fn known_members(&self, h: Handle, property: LinkProperty) -> Result<Vec<Handle>> {
        use LinkProperty::*;
        let nodes = self.session.store.nodes();
        let all = matches!(property, Membership | Member);
        let kind = if all {
            Kind::Membership
        } else {
            Kind::FeatureMembership
        };
        let mut known = Vec::new();
        for id in self.owned_relationships(h, kind) {
            let Some(member) = nodes[id.slot()].target else {
                continue;
            };
            let selected = match property {
                EndFeature => nodes[member.slot()].is_end,
                DirectedFeature | Input | Output => match self.direction_of(h, member) {
                    Ok(Some(direction)) => property.selects(direction),
                    Ok(None) | Err(Error::Pending) => false,
                    Err(error) => return Err(error),
                },
                _ => true,
            };
            if selected {
                known.push(if matches!(property, Membership | FeatureMembership) {
                    id
                } else {
                    member
                });
            }
        }
        // A missing import leaves the inherited members as they are.
        if all && self.kind(h)?.is_a(Kind::Type) && !self.open_inheritance(h, &[])? {
            match self.type_links(h, InheritedMembership) {
                Ok(rows) if matches!(property, Member) => {
                    known.extend(rows.iter().filter_map(|m| nodes[m.slot()].target));
                }
                Ok(rows) => known.extend(rows),
                Err(Error::Pending) => (),
                Err(error) => return Err(error),
            }
        }
        distinct(&mut known);
        Ok(known)
    }
}
