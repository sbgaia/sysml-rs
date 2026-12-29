//! The layout of an export without one, as far as its records tell it.
use super::restore::Fault;
use super::{Field, Interchange, Kind, Layout, RestoreError};
use crate::builder::Id;
use crate::library_ids::{append_name, package_id};
use crate::sources::{Source, SourceRole};
use std::ops::Range;
use std::path::PathBuf;

impl Interchange {
    /// Read the sources and the completion from the records. An implied
    /// relationship is the first record that completion adds. Every root
    /// Namespace starts a source. Beside a model, one whose package is
    /// standard, also by its identity, is a library in its grammar
    /// (KerML 8.3.4.13.3, isStandard), also after edits. A definition or usage
    /// makes SysML the grammar of a model.
    ///
    /// The records do not tell the names of the models, the grammar of
    /// others, whether other library packages were mounted as libraries, what
    /// was created after loading, and the [super::EditState]. Such sources,
    /// and all sources of a file that was read over a library,
    /// are models with this label, and an unfinished relationship is refused.
    pub fn inferred_layout(
        &self,
        label: impl Into<PathBuf>,
    ) -> std::result::Result<Layout, RestoreError> {
        let label = label.into();
        let nodes = self.records();
        let first = nodes.iter().position(|n| n.flag(Field::IsImplied));
        let count = first.unwrap_or(nodes.len());
        let completed = first.is_some() || nodes.iter().any(|n| n.flag(Field::IsImpliedIncluded));
        let roots: Vec<_> = (0..count)
            .filter(|&i| nodes[i].kind == Kind::Namespace && nodes[i].owner.is_none())
            .collect();
        if roots.len() < 2 {
            let mut layout = self.single_source(label)?;
            layout.sources[0].0.entry = self.model_grammar(0..count);
            layout.sources[0].1 = count;
            layout.completed = completed;
            return Ok(layout);
        }
        if roots[0] != 0 {
            let reason = "records before the first of several root Namespaces need a layout";
            return Err(Fault::at(0, reason).named(|_| self.identity(Id(0)).map(str::to_owned)));
        }
        let ends = roots.iter().skip(1).copied().chain([count]);
        let mut grammars: Vec<_> = roots.iter().map(|&i| self.standard_grammar(i)).collect();
        // Without its library, a file has nothing but models.
        if self.outside.is_some() || grammars.iter().all(Option::is_some) {
            grammars.fill(None);
        }
        let sources = roots.iter().zip(ends).zip(grammars);
        Ok(Layout {
            sources: sources
                .map(|((&start, end), grammar)| {
                    let source = Source {
                        path: label.clone(),
                        role: match grammar {
                            Some(_) => SourceRole::Library,
                            None => SourceRole::Model,
                        },
                        entry: grammar.unwrap_or_else(|| self.model_grammar(start..end)),
                    };
                    (source, end - start, None)
                })
                .collect(),
            completed,
            inferred: true,
            ..Layout::default()
        })
    }

    fn model_grammar(&self, records: Range<usize>) -> &'static str {
        let sysml = |kind: Kind| kind.is_a(Kind::Definition) || kind.is_a(Kind::Usage);
        match self.records()[records].iter().any(|n| sysml(n.kind)) {
            true => "sysml",
            false => "json",
        }
    }

    /// The grammar whose standard has the package of this root.
    fn standard_grammar(&self, root: usize) -> Option<&'static str> {
        let nodes = &self.model;
        let owned = |id: Id, field| nodes[id].elements(field);
        let package = owned(Id(root as u32), Field::OwnedRelationship)
            .flat_map(|id| owned(id, Field::OwnedRelatedElement))
            .find(|&id| {
                nodes[id].kind == Kind::LibraryPackage && nodes[id].flag(Field::IsStandard)
            })?;
        let mut path = String::new();
        append_name(&mut path, nodes[package].text(Field::DeclaredName)?);
        let stated = self.identity(package)?;
        ["kerml", "sysml"]
            .into_iter()
            .find(|grammar| package_id(grammar, &path).is_ok_and(|id| id.to_string() == stated))
    }
}
