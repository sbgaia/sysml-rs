//! Direct typings of invocations, their results and variation alternatives.
//! Feature-valued callees require subsetting instead of typing.
use super::{Batch, Field};
use crate::{Error, Handle, Kind, Result};
use std::collections::{HashMap, HashSet};

impl Batch {
    #[doc(hidden)]
    pub fn operator_function(&self, op: &str) -> Result<Option<Handle>> {
        for package in ["BaseFunctions", "DataFunctions", "ControlFunctions"] {
            if let Some(t) = self.standard_target(&[package, op])? {
                return Ok(self.kind(t)?.is_a(Kind::Function).then_some(t));
            }
        }
        Ok(None)
    }

    #[doc(hidden)]
    pub fn trigger_function(&self, h: Handle) -> Result<Option<Handle>> {
        let name = match self.scalar_text(h, Field::Kind) {
            Some("at") => "TriggerAt",
            Some("after") => "TriggerAfter",
            Some("when") => "TriggerWhen",
            _ => return Ok(None),
        };
        Ok(match self.standard_target(&["Triggers", name])? {
            Some(t) if self.kind(t)?.is_a(Kind::Function) => Some(t),
            _ => None,
        })
    }

    /// The syntactic designation can still be unresolved or name a non-type.
    #[doc(hidden)]
    pub fn designation(&self, h: Handle) -> Result<Option<Handle>> {
        for id in self.related_children(h, false) {
            let item = self.session.store.get(id)?;
            if item.kind.is_a(Kind::Membership) && !item.kind.is_a(Kind::FeatureMembership) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    pub(super) fn referenced_element(&self, h: Handle) -> Result<Option<Handle>> {
        // An unresolved first designation cannot be replaced by a later member.
        let membership = self.designation(h)?;
        Ok(membership.and_then(|m| self.session.store.nodes()[m.slot()].target))
    }

    /// The instantiated type can be a feature. Its declaration is distinct
    /// from the implied typing used when instantiating a classifier.
    pub fn instantiated_type(&self, h: Handle) -> Result<Option<Handle>> {
        let kind = self
            .session
            .store
            .narrow(h, Kind::InstantiationExpression)?
            .kind;
        if kind.is_a(Kind::OperatorExpression) {
            // Without an operator, which an edit can leave out, there is none.
            return match self.scalar_text(h, Field::Operator) {
                Some(operator) => self.operator_function(operator),
                None => Ok(None),
            };
        }
        if kind == Kind::TriggerInvocationExpression {
            return self.trigger_function(h);
        }
        Ok(self
            .referenced_element(h)?
            .filter(|t| self.session.store.nodes()[t.slot()].kind.is_a(Kind::Type)))
    }

    pub(super) fn instantiated_classifier(&self, h: Handle) -> Result<Option<Handle>> {
        Ok(self.referenced_element(h)?.filter(|t| {
            let k = self.session.store.nodes()[t.slot()].kind;
            k.is_a(Kind::Type) && !k.is_a(Kind::Feature)
        }))
    }

    pub(super) fn explicit_specialization(&self, h: Handle) -> Result<bool> {
        for id in self.related_children(h, false) {
            let r = self.session.store.get(id)?;
            if r.kind.is_a(Kind::Specialization) && r.source == Some(h) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // A variant specializes its owning definition by typing or its owning
    // usage by subsetting. Wait for unresolved paths before adding either.
    #[doc(hidden)]
    pub fn variant_general(&self, usage: Handle, owner_kind: Kind) -> Result<Option<Handle>> {
        let Some(m) = self.parent(usage)? else {
            return Ok(None);
        };
        if self.kind(m)? != Kind::VariantMembership {
            return Ok(None);
        }
        let Some(owner) = self.parent(m)? else {
            return Ok(None);
        };
        if !self.kind(owner)?.is_a(owner_kind) || !self.flag(owner, Field::IsVariation) {
            return Ok(None);
        }
        let known = self.owned_ancestors(usage)?;
        Ok(known
            .is_some_and(|all| !all.contains(&owner))
            .then_some(owner))
    }

    /// The type and all that its owned specializations lead to. None if one
    /// of them lacks its general.
    pub(super) fn owned_ancestors(&self, h: Handle) -> Result<Option<HashSet<Handle>>> {
        let mut todo = vec![h];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            for id in self.related_children(h, false) {
                let edge = self.session.store.get(id)?;
                if edge.kind.is_a(Kind::Specialization) && edge.source == Some(h) {
                    let Some(t) = edge.target else {
                        return Ok(None);
                    };
                    todo.push(t);
                }
            }
        }
        Ok(Some(seen))
    }

    pub(super) fn implied_typings(&self) -> Result<Vec<(Handle, Handle)>> {
        if !self.bound {
            return Err(Error::Pending);
        }
        let mut result = Vec::new();
        let mut functions = HashMap::new();
        for (i, node) in self.session.store.nodes().iter().enumerate() {
            if !node.kind.is_a(Kind::Feature) {
                continue;
            }
            let h = self.session.store.at(i)?;
            if node.kind.is_a(Kind::Usage) {
                if let Some(target) = self.variant_general(h, Kind::Definition)? {
                    result.push((h, target));
                }
            }
            if !node.kind.is_a(Kind::InstantiationExpression) {
                continue;
            }
            let operator = node.kind.is_a(Kind::OperatorExpression);
            let target = if operator {
                let Some(op) = self.scalar_text(h, Field::Operator) else {
                    continue;
                };
                match functions.entry(op) {
                    std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        *e.insert(self.operator_function(op)?)
                    }
                }
            } else if node.kind == Kind::TriggerInvocationExpression {
                self.trigger_function(h)?
            } else {
                self.instantiated_classifier(h)?
            };
            let Some(t) = target else { continue };
            if node.kind.is_a(Kind::InvocationExpression) && !self.explicit_specialization(h)? {
                result.push((h, t));
            }
            if node.kind == Kind::ConstructorExpression || !self.kind(t)?.is_a(Kind::Function) {
                for &id in &node.children {
                    let edge = self.session.store.get(id)?;
                    if edge.kind == Kind::ReturnParameterMembership {
                        if let Some(feature) = edge.target {
                            if !self.explicit_specialization(feature)? {
                                result.push((feature, t));
                            }
                        }
                    }
                }
            }
        }
        Ok(result)
    }
}
