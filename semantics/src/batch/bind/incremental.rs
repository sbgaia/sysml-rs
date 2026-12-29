//! A previous target is a candidate, never an installed edge. Verify it in
//! the current scopes at its normal turn, before the ordinary write and rechecks.
use super::{reference_route, Batch, Error, Field, Handle, Kind, Result, Site};
use crate::batch::codec::{Reader, Writer};
use crate::handles::HandleMap;
use crate::Visibility;

#[cfg(test)]
thread_local! {
    static REUSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Batch {
    /// Source-local coordinates survive changes to the size of earlier documents.
    /// No spans or handles from the previous load are carried into the next one.
    #[doc(hidden)]
    pub fn resolution_hints(&self) -> Vec<u8> {
        let mut out = Writer::default();
        let _index = self.session.index_names();
        for site in &self.sites {
            if site.field != Field::Type || self.came_with_library(site.owner) {
                continue;
            }
            let Some(target) = site.target else { continue };
            if self.confirm_type(site, target).is_none() {
                continue;
            }
            let (Ok(owner), Ok(goal)) = (self.location(site.owner), self.location(target)) else {
                continue;
            };
            for n in [owner.0, owner.1, goal.0, goal.1] {
                out.u32(n as u32);
            }
        }
        out.bytes
    }

    fn previous_targets(&self, hints: &[u8]) -> HandleMap<Handle> {
        let mut map = HandleMap::default();
        let at = |r: &mut Reader<'_>| {
            let doc = r.u32()? as usize;
            let offset = r.u32()? as usize;
            let slot = self.documents.get(doc)?.slots.clone().nth(offset)?;
            self.session.store.at(slot).ok()
        };
        for row in hints.as_chunks::<16>().0.iter().take(self.sites.len()) {
            let mut r = Reader::new(row);
            if let (Some(owner), Some(goal)) = (at(&mut r), at(&mut r)) {
                map.insert(owner, goal);
            }
        }
        map
    }

    fn confirm_type(&self, site: &Site, target: Handle) -> Option<(Handle, Handle)> {
        let nodes = self.session.store.nodes();
        let edge = &nodes[site.owner.slot()];
        if site.field != Field::Type || edge.kind != Kind::FeatureTyping || site.path.global {
            return None;
        }
        let feature = edge.parent?;
        if !nodes[feature.slot()].has_name || edge.source != Some(feature) {
            return None;
        }
        let holder = &nodes[nodes[feature.slot()].parent?.slot()];
        if !holder.kind.is_a(Kind::OwningMembership) || holder.target != Some(feature) {
            return None;
        }
        // Filtered imports can own an implicit package skipped by lexical lookup.
        let mut next = self.lexical_start(edge.kind, feature).ok()?;
        let owner = self.next_scope(&mut next, &mut None).ok()??;
        if holder.parent != Some(owner)
            || nodes[owner.slot()].kind != Kind::Package
            || nodes[owner.slot()].parent.is_none()
        {
            return None;
        }
        let member = nodes[target.slot()].parent?;
        let scope = nodes[member.slot()].parent?;
        let name = match site.path.parts.as_slice() {
            [name] if scope == owner => name,
            [head, name] if nodes[scope.slot()].kind == Kind::Package => {
                // A root collision or a different lexical head invalidates
                // the route, even if the old package still owns this member.
                let root = self.global(Some(site.owner), head).ok()??;
                if root.0 != scope
                    || self.lexical(site, head).ok()?? != root
                    || nodes[member.slot()].visibility != Visibility::Public
                {
                    return None;
                }
                name
            }
            _ => return None,
        };
        let item = &nodes[member.slot()];
        if !item.kind.is_a(Kind::OwningMembership)
            || item.target != Some(target)
            || item.owned_as_related
            || !nodes[target.slot()].has_name
            || name.is_empty()
            || name != &nodes[target.slot()].name
        {
            return None;
        }
        // Direct declarations precede imports and inherited members. Use the
        // binder's live index, including aliases, short names and open names.
        // Never scan a large unindexed scope for each reference.
        let index = self.session.names_in(scope);
        let candidates = index
            .as_ref()
            .map(|names| names.candidates([name.as_str()], false));
        let children = &nodes[scope.slot()].children;
        let candidates = candidates.as_deref().unwrap_or(children);
        if candidates.len() > 16 {
            return None;
        }
        let mut unique = None;
        for &id in candidates {
            let m = &nodes[id.slot()];
            if !m.owned_as_related
                && m.kind.is_a(Kind::Membership)
                && self
                    .session
                    .member_names(m, m.target)
                    .ok()?
                    .contains(&name.as_str())
                && unique.replace(id).is_some()
            {
                return None;
            }
        }
        (unique == Some(member)).then_some((target, member))
    }

    pub(super) fn settle_with_hints(
        &mut self,
        mut pending: Vec<usize>,
        hints: &[u8],
    ) -> Result<Vec<usize>> {
        let mut previous = self.previous_targets(hints);
        loop {
            let mut deferred = Vec::new();
            let round = self.round(&pending)?;
            for (n, &i) in pending.iter().enumerate() {
                let site = &self.sites[i];
                let route = reference_route(self.kind(site.owner)?, site.field)
                    .ok_or(Error::Unsupported)?;
                let candidate = match &round {
                    Some(round) => round[n],
                    None if previous.is_empty() => self.candidate(i)?,
                    None => match previous
                        .remove(&site.owner)
                        .and_then(|target| self.confirm_type(site, target))
                    {
                        Some(pair) => {
                            #[cfg(test)]
                            REUSED.with(|n| n.set(n.get() + 1));
                            Some(pair)
                        }
                        None => self.candidate(i)?,
                    },
                };
                match candidate {
                    Some(pair) if self.write(i, pair, route)? => {}
                    _ => deferred.push(i),
                }
            }
            if deferred.is_empty() || deferred.len() == pending.len() {
                return Ok(deferred);
            }
            pending = deferred;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::{prepare_buffers, PreparedSource, SourceRole};

    fn files(texts: &[&str]) -> Vec<PreparedSource> {
        let inputs: Vec<_> = texts
            .iter()
            .enumerate()
            .map(|(i, text)| (format!("{i}.sysml"), text))
            .collect();
        prepare_buffers(&inputs, SourceRole::Model, 1).unwrap()
    }

    fn check(hints: &[u8], texts: &[&str], reused: usize) -> Batch {
        REUSED.set(0);
        let batch = Batch::bind_incremental(files(texts), 2, hints).unwrap();
        let fresh = Batch::bind_prepared(files(texts), 1).unwrap();
        assert_eq!(REUSED.get(), reused, "{texts:?}");
        let snapshot = |b: &Batch| {
            b.references()
                .iter()
                .map(|site| {
                    (
                        site.owner.slot(),
                        site.target.map(Handle::slot),
                        site.text.clone(),
                        site.span,
                        site.revision,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(snapshot(&batch), snapshot(&fresh));
        assert_eq!(batch.unresolved, fresh.unresolved);
        batch
    }

    #[test]
    fn shifted_documents_and_current_spans() {
        let original = [
            "package A;",
            "package B { part def T; part x : T; }",
            "package C { part y : B::T; }",
        ];
        let batch = check(&[], &original, 0);
        let hints = batch.resolution_hints();
        assert_eq!(hints.len(), 32);
        let changed = check(
            &hints,
            &[
                "package A { part def New; }",
                "package B { part def T; part x :   T; }",
                original[2],
            ],
            2,
        );
        assert_ne!(batch.references()[0].span, changed.references()[0].span);
        check(
            &hints,
            &[
                original[0],
                "package B { part def U; part x : T; }",
                original[2],
            ],
            0,
        );
        check(
            &hints,
            &[original[0], original[1], "package C { part y : B::U; }"],
            1,
        );
    }

    #[test]
    fn ambiguous_and_shadowed_names() {
        let provider = "package B { part def T; }";
        let client = "package C { part y : B::T; }";
        let hint = check(&[], &[provider, client], 0).resolution_hints();
        assert_eq!(hint.len(), 16);
        for other in [
            "package B { part def T; }",
            "package D { package B { part def T; } }",
        ] {
            let client = if other.starts_with("package D") {
                "package C { private import D::*; part y : B::T; }"
            } else {
                client
            };
            check(&hint, &[provider, client, other], 0);
        }
        check(
            &hint,
            &[
                provider,
                "package C { part y : B::T; package B { part def T; } }",
            ],
            0,
        );
        check(&hint, &["package B { private part def T; }", client], 0);
        check(&hint, &["package B { part def T; part def T; }", client], 0);
        let local = check(&[], &["package B { part def T; part x : T; }"], 0).resolution_hints();
        let dup = check(
            &local,
            &["package B { part def T; part x : T; part def T; }"],
            0,
        );
        assert!(dup.resolution_hints().is_empty());
    }

    #[test]
    fn ambiguous_imports_and_stale_library() {
        let client = "package C { part y : B::T; }";
        let provider = "package B { part def T; }";
        let hints = check(&[], &[provider, client], 0).resolution_hints();
        // Both imported Bs are hidden, so the global B::T still applies.
        check(
            &hints,
            &[
                provider,
                "package C { part y : B::T; private import D::*; private import E::*; }",
                "package D { package B { part def T; } }",
                "package E { package B { part def T; } }",
            ],
            1,
        );
        check(
            &hints,
            &["package B { part def Earlier; part def T; }", client],
            0,
        );
        check(&[255; 16], &[provider, client], 0);

        let library = |text: &str| {
            let input =
                PreparedSource::parse("library.sysml", SourceRole::Library, text.as_bytes())
                    .unwrap();
            crate::batch::Library::from_prepared(vec![input]).unwrap()
        };
        let bound = library(provider).into_model(files(&[client]), 1).unwrap();
        let hints = bound.resolution_hints();
        assert_eq!(hints.len(), 16);
        REUSED.set(0);
        let hit = library(provider)
            .into_model_incremental(files(&[client]), 1, &hints)
            .unwrap();
        assert_eq!(REUSED.get(), 1);
        assert!(hit.references()[0].target.is_some());
        REUSED.set(0);
        let changed = library("package B { part def U; }")
            .into_model_incremental(files(&[client]), 1, &hints)
            .unwrap();
        assert_eq!(REUSED.get(), 0);
        assert!(changed.references()[0].target.is_none());
    }
}
