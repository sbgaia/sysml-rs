use super::super::{featuring::Featuring, inferred::Deferred};
use super::{Action, Batch, Context, Contexts, Error, Handle, Kind, Result};
use crate::library_ids::append_name;

/// Each variable has a distinct generated Feature. Its two direct edges
/// redefine the snapshots declaration and feature it by the owning type.
#[derive(Clone)]
pub(super) struct Snapshot {
    pub variable: Handle,
    pub owner: Handle,
    pub redefined: Handle,
    pub name: String,
}

impl Batch {
    fn snapshot_name(&self, mut owner: Handle, featuring: &Featuring<'_>) -> Result<String> {
        let mut segments = Vec::new();
        while let Some(m) = self.parent(owner)? {
            let membership = self.session.store.get(m)?;
            let Some(scope) = membership.parent else {
                break;
            };
            let mut name = if membership.name.is_empty() {
                self.name(owner)?
            } else {
                &membership.name
            };
            if name.is_empty() {
                if let Some(&target) = featuring.redefinitions.get(owner).and_then(|v| v.first()) {
                    name = self.name(target)?;
                }
            }
            if name.is_empty() || !membership.kind.is_a(Kind::OwningMembership) {
                return Ok("_snapshots".into());
            }
            for &id in self.children(scope)? {
                if id == m {
                    break;
                }
                let earlier = self.session.store.get(id)?;
                if earlier.kind.is_a(Kind::OwningMembership) && earlier.name == name {
                    return Ok("_snapshots".into());
                }
            }
            segments.push(name);
            owner = scope;
        }
        let mut path = String::new();
        for segment in segments.into_iter().rev() {
            append_name(&mut path, segment);
        }
        let name = path
            .split_once("::")
            .map_or(path.as_str(), |(_, rest)| rest);
        Ok(format!("{}_snapshots", name.replace("::", "_")))
    }

    pub(super) fn snapshot_plans(
        &self,
        contexts: &Contexts<'_>,
        actions: &mut Vec<(Handle, Action)>,
        deferred: &mut Deferred,
    ) -> Result<Vec<Snapshot>> {
        let mut plans = Vec::new();
        let Some(redefined) = self.standard_target(&["Occurrences", "Occurrence", "snapshots"])?
        else {
            return Ok(plans);
        };
        if let Some((_, bindings)) = self.library_rows() {
            plans.extend_from_slice(&bindings.snapshots);
        }
        for (i, n) in self.open_nodes() {
            if !n.kind.is_a(Kind::Feature) {
                continue;
            }
            let source = self.session.store.at(i)?;
            let (origin, variable) = match contexts.featuring.domain_origin(source) {
                Err(Error::Pending) => {
                    deferred.undecided_domain(source);
                    continue;
                }
                other => other?,
            };
            // A feature chain obtains its first link's domains by derivation.
            // A multiplicity copying that chain needs actual edges for all
            // snapshots, interleaved with the already planned direct types.
            if source != origin && matches!(self.first_chaining_feature(origin), Ok(Some(_))) {
                match contexts.direct(origin) {
                    Ok(types) => {
                        for (i, &t) in types.iter().enumerate() {
                            if let Context::Snapshot(variable) = t {
                                let before = types[i + 1..].iter().find_map(|&t| match t {
                                    Context::Direct(h) => Some(h),
                                    Context::Snapshot(_) => None,
                                });
                                actions.push((source, Action::Featuring { variable, before }));
                            }
                        }
                        continue;
                    }
                    Err(Error::Pending) => (),
                    Err(error) => return Err(error),
                }
            }
            let Some(variable) = variable else { continue };
            actions.push((
                source,
                Action::Featuring {
                    variable,
                    before: None,
                },
            ));
            if source == variable {
                let membership = self.parent(variable)?.ok_or(Error::Missing)?;
                let owner = self.parent(membership)?.ok_or(Error::Missing)?;
                let name = self.snapshot_name(owner, &contexts.featuring)?;
                plans.push(Snapshot {
                    variable,
                    owner,
                    redefined,
                    name,
                });
            }
        }
        Ok(plans)
    }
}
