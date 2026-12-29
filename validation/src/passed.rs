//! A name found past an unresolved general or import can still get another
//! target. What rests on such a reference is not certain.
use super::{Batch, Code, Diagnostic, Handle, Kind, Result, Severity};
use std::collections::{HashMap, HashSet};

/// Leave the findings undecided whose element rests on such a reference.
pub(super) fn weaken_passed(batch: &Batch, findings: &mut [Diagnostic]) -> Result<()> {
    if batch.passed_names().is_empty() {
        return Ok(());
    }
    let mut open = Open {
        batch,
        found: batch.passed_names().keys().copied().collect(),
    };
    open.spread()?;
    for d in findings {
        if d.severity != Severity::Undecided && open.judged(d.element, d.code)? {
            d.severity = Severity::Undecided;
            d.message.push_str(
                " This can follow from a name that an unresolved general or import could change.",
            );
        }
    }
    Ok(())
}

/// The elements that rest on a passed reference.
struct Open<'a> {
    batch: &'a Batch,
    found: HashSet<Handle>,
}

impl Open<'_> {
    // From each marked element go on to what can rest on it: its owner, the
    // references to it and, for a type, those written inside it. An element
    // is marked once, whatever the order of the text. Libraries never refer
    // to the model, so theirs matter only if one of them has a passed name.
    fn spread(&mut self) -> Result<()> {
        let b = self.batch;
        let mut references = HashMap::<_, Vec<_>>::new();
        let mut libraries = false;
        for &h in &self.found {
            libraries |= b.in_library_source(h)?;
        }
        for doc in b.documents() {
            if libraries || doc.source.role == super::SourceRole::Model {
                for h in self.inside(doc.root)? {
                    if let Some(target) = b.node(h)?.target {
                        references.entry(target).or_default().push(h);
                    }
                }
            }
        }
        let mut todo: Vec<_> = self.found.iter().copied().collect();
        while let Some(h) = todo.pop() {
            let mut near = references.remove(&h).unwrap_or_default();
            near.extend(b.parent(h)?);
            if b.kind(h)?.is_a(Kind::Type) {
                near.extend(self.inside(h)?);
            }
            for h in near {
                if !self.found.contains(&h) && self.rests(h)? {
                    self.found.insert(h);
                    todo.push(h);
                }
            }
        }
        Ok(())
    }

    fn inside(&self, root: Handle) -> Result<Vec<Handle>> {
        let mut all = vec![root];
        let mut next = 0;
        while let Some(&h) = all.get(next) {
            all.extend(self.batch.children(h)?);
            next += 1;
        }
        Ok(all)
    }

    fn rests(&self, h: Handle) -> Result<bool> {
        let b = self.batch;
        let node = b.node(h)?;
        // A connector is both, and has no target.
        if node.kind.is_a(Kind::Type) {
            return Ok(b.children(h)?.iter().any(|m| self.found.contains(m)));
        }
        if !node.kind.is_a(Kind::Relationship) {
            return Ok(false);
        }
        let Some(target) = node.target else {
            return Ok(false);
        };
        if !self.found.contains(&target) {
            return Ok(node.kind.is_a(Kind::Specialization) && self.inherited(h, target)?);
        }
        // A member matters to its owner as an end, an argument or a value,
        // and metadata because it can supply a base type.
        Ok(!node.kind.is_a(Kind::OwningMembership)
            || node.kind.is_a(Kind::FeatureValue)
            || b.kind(target)?.is_a(Kind::MetadataFeature)
            || b.is_end(target)?
            || match node.parent {
                Some(owner) => b.kind(owner)?.is_a(Kind::Expression),
                None => false,
            })
    }

    // Whether an open type around the relationship inherits the target.
    fn inherited(&self, edge: Handle, target: Handle) -> Result<bool> {
        let b = self.batch;
        let home = b.structural_owner(target);
        if home.is_none() || b.in_library_source(target)? {
            return Ok(false);
        }
        let mut open = false;
        let mut around = b.parent(edge)?;
        while let Some(h) = around {
            if Some(h) == home {
                return Ok(false);
            }
            open |= self.found.contains(&h);
            around = b.parent(h)?;
        }
        Ok(open)
    }

    // Members are counted and compared together with inherited ones. A
    // reference to a feature is judged in all the types around it.
    fn judged(&self, element: Handle, code: Code) -> Result<bool> {
        let b = self.batch;
        let kind = b.kind(element)?;
        let nested = kind.is_a(Kind::Specialization) || kind == Kind::FeatureChaining;
        let counted = [
            Kind::ParameterMembership,
            Kind::ResultExpressionMembership,
            Kind::ObjectiveMembership,
            Kind::ViewRenderingMembership,
        ];
        let levels = if nested {
            usize::MAX
        } else if counted.into_iter().any(|k| kind.is_a(k)) {
            2
        } else if code == Code::NamespaceDistinguishability {
            3
        } else {
            1
        };
        let mut around = Some(element);
        for _ in 0..levels {
            let Some(h) = around else { break };
            if self.found.contains(&h) {
                return Ok(true);
            }
            around = b.parent(h)?;
        }
        Ok(false)
    }
}
