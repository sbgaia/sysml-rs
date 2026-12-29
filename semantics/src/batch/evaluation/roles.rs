//! Match feature roles by identity through transitive redefinitions.
use super::{Answer, Batch, Handle, Kind, Stop};
use std::collections::HashSet;

impl Batch {
    #[doc(hidden)]
    pub fn redefines_role(&self, field: Handle, role: Handle) -> crate::Result<bool> {
        let mut work = vec![field];
        let mut seen = HashSet::new();
        while let Some(h) = work.pop() {
            if h == role {
                return Ok(true);
            }
            if self.session.store.get(h)?.may_redefine && seen.insert(h) {
                for &edge in self.children(h)? {
                    let rel = self.session.store.get(edge)?;
                    if rel.kind.is_a(Kind::Redefinition)
                        && rel.target.is_none()
                        && self.may_be_redefined(role, h)?
                    {
                        return Err(crate::Error::Pending);
                    }
                }
                self.session
                    .direct_redefinitions(h, |next| work.push(next))?;
            }
        }
        Ok(false)
    }

    // Whether the missing name in a redefinition by this feature could be the
    // role. It is looked up in the generals of the owning type (KerML
    // 8.2.3.5.1), so it cannot be a feature that the type itself declares,
    // unless that one in turn redefines an inherited feature.
    fn may_be_redefined(&self, role: Handle, by: Handle) -> crate::Result<bool> {
        let Some(owner) = self.owning_type(by)? else {
            return Ok(true);
        };
        if self.has_unknown_general(owner)? {
            return Ok(true);
        }
        let mut todo = vec![role];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            let Some(home) = self.owning_type(h)? else {
                continue;
            };
            if home != owner && self.specializes(owner, home)?
                || self.redefinition_targets(h).any(|target| target.is_none())
            {
                return Ok(true);
            }
            self.session
                .direct_redefinitions(h, |next| todo.push(next))?;
        }
        Ok(false)
    }

    // Ambiguous and unbound overrides cannot supply a definite value.
    pub(super) fn effective_feature(
        &self,
        context: Handle,
        role: Handle,
    ) -> Answer<Option<Handle>> {
        let mut result = None;
        let mut consider = |id: Handle| -> Answer<()> {
            let member = self.session.store.get(id)?;
            if member.kind.is_a(Kind::FeatureMembership) {
                let field = member.target.ok_or(Stop::Unsupported)?;
                let matches = match self.redefines_role(field, role) {
                    Err(crate::Error::Pending) => return Err(Stop::Unsupported),
                    other => other?,
                };
                if matches && result.replace(field).is_some_and(|prior| prior != field) {
                    return Err(Stop::Unsupported);
                }
            }
            Ok(())
        };
        for &id in self.children(context)? {
            consider(id)?;
        }
        for (id, _) in self.inherited(context)? {
            consider(id)?;
        }
        // Before completion the positional redefinitions are still
        // proposals. Use the same positions as the installer.
        if !self.is_completed(context)? {
            if let Some(call) = self.constructor_of(context)? {
                let mut pairs = Vec::new();
                self.constructor_arguments(call, None, &mut pairs)?;
                for (field, target) in pairs {
                    if self.redefines_role(target, role)?
                        && result.replace(field).is_some_and(|prior| prior != field)
                    {
                        return Err(Stop::Unsupported);
                    }
                }
            }
        }
        Ok(result)
    }
}
