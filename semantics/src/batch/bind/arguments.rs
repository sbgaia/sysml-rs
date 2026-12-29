//! Resolve named arguments in the inherited and enclosing scopes of the call.
use super::{Batch, Error, Field, Handle, Kind, Result, Search};

impl Batch {
    pub(in crate::batch) fn argument_scope(
        &self,
        edge: Handle,
    ) -> Result<Option<(Handle, Handle)>> {
        let Some(parameter) = self.parent(edge)? else {
            return Ok(None);
        };
        let Some(relation) = self.parent(parameter)? else {
            return Ok(None);
        };
        if !self.kind(relation)?.is_a(Kind::ParameterMembership) {
            return Ok(None);
        }
        if let Some(owner) = self.argument_call(parameter)? {
            let callee = self.first_target(owner, Kind::Membership)?;
            return Ok(Some((owner, callee)));
        }
        Ok(None)
    }

    // A named input is a redefinition. The invoked behavior supplies the
    // starting namespace for full resolution. A surrounding feature can
    // resolve the spelling without being a valid parameter of that behavior.
    pub(super) fn argument_target(
        &self,
        call: Handle,
        callee: Handle,
        name: &str,
    ) -> Result<Option<(Handle, Handle)>> {
        let local = self.local(callee, name, Search::Visible, None)?;
        if local.is_some() || !self.kind(callee)?.is_a(Kind::Behavior) {
            return Ok(local);
        }

        // A missing general may yet supply an input. An ambiguous inherited
        // name is likewise not a definite miss.
        self.require_settled_generals(callee, name, None)?;
        let rows = self.session.local_rows(callee, name, true, Some(self))?;
        if rows.iter().any(|r| r.owned && r.names.contains(&name)) {
            return Err(Error::Pending);
        }
        // The invocation inherits the behavior's parameters, not its enclosing
        // packages. Continue lexical lookup outside the invocation.
        self.search_outward(call, self.parent(call)?, name, None)
    }

    /// Whether an unresolved named argument can still acquire a target.
    /// Other references and definitive lookup misses return false.
    pub fn argument_pending(&self, index: usize) -> Result<bool> {
        let site = self.references().get(index).ok_or(Error::Missing)?;
        let [name] = site.path.parts.as_slice() else {
            return Ok(false);
        };
        if site.field != Field::RedefinedFeature || site.target.is_some() || site.path.global {
            return Ok(false);
        }
        let answer = self
            .argument_scope(site.owner)
            .and_then(|scope| match scope {
                Some((call, callee)) => self.argument_target(call, callee, name),
                None => Ok(None),
            });
        match answer {
            Ok(None) => Ok(false),
            Ok(Some((feature, _))) => Ok(self.kind(feature)?.is_a(site.expected)),
            Err(Error::Cycle | Error::Missing | Error::Pending) => Ok(true),
            Err(error) => Err(error),
        }
    }
}
