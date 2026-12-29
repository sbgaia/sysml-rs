//! Namespace::membership combines declared, inherited and imported members.
//! Names that local imports share are checked where they are used. An
//! imported member can still reach a descendant through inheritance.
use super::{
    parents::Members, Batch, Checks, Code, Diagnostic, Error, Field, Handle, Kind, Result, Severity,
};
use std::collections::HashSet;
use sysml_semantics::{Gate, Visibility};

const CODE: Code = Code::NamespaceDistinguishability;
const OPEN_NAMES: &str = "An unresolved name leaves open whether two members have the same name.";

/// Say in the undecided findings which name is missing.
pub(super) fn name_what_is_missing(batch: &Batch, findings: &mut [Diagnostic]) -> Result<()> {
    let waits = |d: &&mut Diagnostic| d.code == CODE && d.message == OPEN_NAMES;
    let mut open: Vec<_> = findings.iter_mut().filter(waits).collect();
    if open.is_empty() {
        return Ok(());
    }
    let elements: Vec<_> = open.iter().map(|d| d.element).collect();
    let missing = batch.missing_references(&elements)?;
    for (d, index) in open.iter_mut().zip(missing) {
        let site = index.map(|index| &batch.references()[index]);
        if let Some(site) = site.filter(|site| site.target.is_none()) {
            let name = site.text.trim_matches('\'');
            d.message = format!("'{name}' is not found, so two members can have the same name.");
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Owned,
    Alias,
    Inherited,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Access {
    Public,
    NonPrivate,
    All,
}

impl Access {
    fn admits(self, visibility: Visibility) -> bool {
        match self {
            Access::Public => visibility == Visibility::Public,
            Access::NonPrivate => visibility != Visibility::Private,
            Access::All => true,
        }
    }
}

/// Whether an unresolved import is reachable through a non-private import of
/// a general. Such an import can add a name to this type, but does not
/// invalidate the memberships already found. Local imports are omitted since
/// their names are checked where they are used.
pub(super) fn incomplete_imports(b: &Batch, receiver: Handle) -> Result<bool> {
    let mut work: Vec<_> = b
        .inheritance_generals(receiver)?
        .into_iter()
        .map(|h| (h, Access::NonPrivate, false))
        .collect();
    let mut seen = HashSet::new();
    while let Some((h, access, recursive)) = work.pop() {
        if h == receiver || !seen.insert((h, access, recursive)) {
            continue;
        }
        // A constant false condition rejects every import of the package.
        if b.import_condition(h)? != Some(Gate::No) {
            for id in b.owned_relationships(h, Kind::Import) {
                let edge = b.node(id)?;
                if !access.admits(edge.visibility) {
                    continue;
                }
                let Some(target) = b.imported_element(id) else {
                    return Ok(true);
                };
                let recursive = b.flag(id, Field::IsRecursive);
                // A plain named import selects one membership, already bound.
                if (recursive || !edge.kind.is_a(Kind::MembershipImport))
                    && b.kind(target)?.is_a(Kind::Namespace)
                {
                    let access = if b.flag(id, Field::IsImportAll) {
                        Access::All
                    } else {
                        Access::Public
                    };
                    work.push((target, access, recursive));
                }
            }
        }
        if recursive {
            for id in b.owned_relationships(h, Kind::OwningMembership) {
                let edge = b.node(id)?;
                if let Some(target) = edge.target.filter(|_| access.admits(edge.visibility)) {
                    if b.kind(target)?.is_a(Kind::Namespace) {
                        work.push((target, access, true));
                    }
                }
            }
        }
        if b.kind(h)?.is_a(Kind::Type) {
            // Private members of a general are never inherited.
            let access = match access {
                Access::Public => Access::Public,
                Access::NonPrivate | Access::All => Access::NonPrivate,
            };
            let generals = b.inheritance_generals(h)?;
            work.extend(generals.into_iter().map(|g| (g, access, false)));
        }
    }
    Ok(false)
}

struct Member<'a> {
    id: Handle,
    mark: Handle,
    origin: Origin,
    declared: bool,
    kind: Option<Kind>,
    names: [Option<&'a str>; 2],
}

type Class = (Option<Kind>, Origin, bool);

impl Member<'_> {
    fn class(&self) -> Class {
        (self.kind, self.origin, self.declared)
    }
}

impl<'a> Checks<'a> {
    fn member(&self, id: Handle, inherited: bool) -> Result<Member<'a>> {
        let b = self.batch;
        let edge = b.node(id)?;
        let owned = edge.kind.is_a(Kind::OwningMembership);
        let mark = if owned {
            edge.target.ok_or(Error::Pending)?
        } else {
            id
        };
        let node = b.node(mark)?;
        let (long, short) = self.names.member(id)?;
        Ok(Member {
            id,
            mark,
            origin: if inherited {
                Origin::Inherited
            } else if owned {
                Origin::Owned
            } else {
                Origin::Alias
            },
            declared: !b.is_implied(id)? && (node.has_name || node.short.is_some()),
            kind: edge.target.map(|t| b.kind(t)).transpose()?,
            names: [short, long.filter(|_| long != short)],
        })
    }

    pub(super) fn namespace(&mut self, h: Handle, inherited: Option<&Members>) -> Result<()> {
        let b = self.batch;
        // A generated element has the names of what it refers to, and those
        // are judged there.
        if self.in_implied || b.is_implied(h)? {
            return Ok(());
        }
        let mut rows = Vec::new();
        let mut pending = false;
        let mut include = |id, inherited| -> Result<()> {
            match self.member(id, inherited) {
                Ok(row) if row.names != [None, None] => rows.push(row),
                Ok(_) => {}
                Err(open!()) => pending = true,
                Err(error) => return Err(error),
            }
            Ok(())
        };
        for id in b.owned_relationships(h, Kind::Membership) {
            include(id, false)?;
        }
        if let Some(inherited) = inherited {
            for &(id, _) in inherited {
                include(id, true)?;
            }
            pending |= self.parents.incomplete_names.contains(&h);
        } else {
            // A missing general can hide any inherited member by redefining
            // it, so only the declared ones can already conflict.
            pending = true;
        }

        // Keep equal spellings in membership order without allocating
        // a separate list for every distinct name.
        let mut names = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            names.extend(row.names.into_iter().flatten().map(|name| (name, index)));
        }
        names.sort_unstable();
        let mut conflicts = Vec::new();
        for group in names.chunk_by(|a, b| a.0 == b.0) {
            if group.len() < 2 {
                continue;
            }
            let name = group[0].0;
            // Keep the spelling when the marked element alone cannot
            // identify it, e.g. a clash involving a short name.
            let declared_here = group.iter().all(|&(_, i)| {
                let row = &rows[i];
                row.origin == Origin::Owned && row.declared && row.names == [None, Some(name)]
            });
            // Many inherited members can share a name, but they differ in
            // few ways. Compare each member with these instead of all others.
            // A cycle can list one membership twice, which is no conflict.
            let mut classes = Vec::<(Class, Handle, bool)>::new();
            for &(_, i) in group {
                let (class, id) = (rows[i].class(), rows[i].id);
                match classes.iter_mut().find(|c| c.0 == class) {
                    Some((_, first, several)) => *several |= *first != id,
                    None => classes.push((class, id, false)),
                }
            }
            let mut inherited = false;
            for &(_, i) in group {
                let a = &rows[i];
                let mut local = None;
                // An unresolved name can make this feature redefine, and so
                // hide, an inherited one.
                let masks = a.origin == Origin::Owned && b.may_redefine(a.mark);
                for &((kind, origin, declared), id, several) in &classes {
                    if id == a.id && !several {
                        continue;
                    }
                    let (Some(k), Some(kind)) = (a.kind, kind) else {
                        pending = true;
                        continue;
                    };
                    if !k.comparable(kind) {
                        continue;
                    }
                    match (a.origin, origin) {
                        (Origin::Inherited, Origin::Inherited) => inherited = true,
                        (_, Origin::Inherited) if masks => pending = true,
                        (Origin::Inherited, _) | (Origin::Owned, Origin::Alias) => {}
                        (Origin::Owned, Origin::Owned) if !a.declared && declared => {}
                        // Only a pair declared here proves a duplicate declaration.
                        // A third, inherited member can share the same spelling.
                        _ if a.declared && declared && origin != Origin::Inherited => {
                            local = Some(Severity::Error);
                        }
                        _ => {
                            local.get_or_insert(Severity::Warning);
                        }
                    }
                }
                if let Some(severity) = local {
                    conflicts.push((i, (!declared_here).then_some(name), a.mark, severity));
                }
            }
            if inherited {
                conflicts.push((rows.len(), Some(name), h, Severity::Error));
            }
        }
        conflicts.sort_by_key(|&(i, ..)| i);
        for (_, name, mark, severity) in conflicts {
            let message = match name {
                Some(name) => format!("More than one compatible member uses the name {name:?}."),
                None => "Choose a distinct name for each member declared here.".into(),
            };
            self.report(mark, CODE, severity, message)?;
        }
        if pending {
            self.undecided(h, CODE, OPEN_NAMES)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conflicts(file: &str, text: &str) -> Vec<Severity> {
        use sysml_semantics::sources::{PreparedSource, SourceRole};

        let base =
            b"standard library package Base { classifier Anything; feature things : Anything; }";
        let mut batch = Batch::from_prepared(vec![
            PreparedSource::parse("Base.kerml", SourceRole::Library, base).unwrap(),
            PreparedSource::parse(file, SourceRole::Model, text.as_bytes()).unwrap(),
        ])
        .unwrap();
        crate::validate_model_sources(&mut batch)
            .unwrap()
            .into_iter()
            .filter(|d| d.code == CODE)
            .map(|d| d.severity)
            .collect()
    }

    #[test]
    fn duplicate_declarations_are_errors() {
        for members in [
            "part def A; part def A;",
            "part def <X> A; item def X;",
            "part a; part a;",
            "package A; package A;",
        ] {
            let text = format!("package P {{ {members} }}");
            assert_eq!(
                conflicts("p.sysml", &text),
                [Severity::Error; 2],
                "{members}"
            );
        }
        let text = "package P { part def A; part def B; alias A for B; }";
        assert_eq!(conflicts("p.sysml", text), [Severity::Error]);
        assert_eq!(
            conflicts("p.kerml", "package P { class A; classifier A; }"),
            [Severity::Error; 2]
        );
    }

    #[test]
    fn different_scopes_or_incomparable_metaclasses_can_share_a_name() {
        let text = "package P { part def A; action def A; } package Q { part def A; }";
        assert!(conflicts("p.sysml", text).is_empty());
    }

    #[test]
    fn inherited_memberships_must_be_distinguishable() {
        let text = "classifier A { feature x; } classifier B { feature x; } classifier C specializes A, B;";
        assert_eq!(conflicts("p.kerml", text), [Severity::Error]);
        let text = "classifier A { feature x; } classifier B specializes A; classifier C specializes A, B;";
        assert!(conflicts("p.kerml", text).is_empty());
    }

    #[test]
    fn inherited_and_unresolved_members_are_not_duplicate_declarations() {
        let text = "classifier A { feature x; } classifier B specializes A { feature x; }";
        assert_eq!(conflicts("p.kerml", text), [Severity::Warning]);
        let text =
            "classifier A { feature x; } classifier B specializes A { feature x; feature x; }";
        assert_eq!(conflicts("p.kerml", text), [Severity::Error; 2]);
        let text = "package P { package A; alias A for Missing; }";
        assert_eq!(conflicts("p.kerml", text), [Severity::Undecided]);
    }
}
