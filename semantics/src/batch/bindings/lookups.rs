//! Select connector and value bindings on the same immutable projection.
use super::{
    Action, Anchors, Batch, Binding, Context, Contexts, Endpoint, Error, Field, Handle, Inferred,
    Kind, Result,
};
use crate::sources;

#[derive(Clone, Copy)]
enum Lookup<'a> {
    Connector(&'a Inferred),
    Value(usize),
}

#[derive(Default)]
pub(super) struct Choices {
    pub(super) actions: Vec<(Handle, Action)>,
    pub(super) default: Option<Handle>,
    pub(super) bindings: Vec<Handle>,
    pub(super) generals: Vec<Handle>,
}

impl Batch {
    pub(super) fn binding_lookups(
        &self,
        rows: &[Inferred],
        contexts: &Contexts<'_>,
        anchors: &Anchors,
        threads: usize,
    ) -> Result<Choices> {
        const PART: usize = 128;
        let kept = self.library_rows().map(|(_, bindings)| bindings);
        let mut choices = Choices {
            actions: kept.map_or_else(Vec::new, |kept| kept.actions.clone()),
            default: kept.and_then(|kept| kept.default),
            ..Choices::default()
        };
        let connectors = rows
            .iter()
            .filter(|r| r.kind == Kind::BindingConnector && r.owner.slot() >= self.settled)
            .map(Lookup::Connector);
        let values = self
            .open_nodes()
            .filter(|(_, n)| n.kind == Kind::FeatureValue)
            .map(|(i, _)| Lookup::Value(i));
        let lookups = connectors.chain(values);
        if threads == 1 || self.details.len() - self.settled < 4 * PART {
            return self.choose_bindings(choices, lookups, contexts, anchors);
        }
        let jobs: Vec<_> = lookups.collect();
        if jobs.len() < PART * 4 {
            return self.choose_bindings(choices, jobs.into_iter(), contexts, anchors);
        }
        // Each part reports only its own choices. Fold in input order so the
        // first default, first error and the order within each owner survive.
        let parts = sources::collect(
            jobs.chunks(PART).collect(),
            threads,
            || (),
            |(), part| {
                self.choose_bindings(Choices::default(), part.iter().copied(), contexts, anchors)
            },
        );
        for part in parts {
            let part = part?;
            choices.actions.extend(part.actions);
            choices.default = choices.default.or(part.default);
            choices.bindings.extend(part.bindings);
            choices.generals.extend(part.generals);
        }
        Ok(choices)
    }

    fn choose_bindings<'a>(
        &self,
        mut choices: Choices,
        lookups: impl Iterator<Item = Lookup<'a>>,
        contexts: &Contexts<'_>,
        anchors: &Anchors,
    ) -> Result<Choices> {
        for lookup in lookups {
            match lookup {
                Lookup::Connector(row) => self.choose_connector(row, contexts, &mut choices)?,
                Lookup::Value(i) => self.choose_value(i, contexts, anchors, &mut choices)?,
            }
        }
        Ok(choices)
    }

    fn choose_connector(
        &self,
        row: &Inferred,
        contexts: &Contexts<'_>,
        choices: &mut Choices,
    ) -> Result<()> {
        // The inherited transitionLink need not share a domain with the
        // succession. Its binding is featured by the succession's context
        // (SysML 8.4.14.3). Leave multiple candidates undecided.
        // The context of a feature member is its owning type. A behavior
        // call cannot be bound within itself, so it keeps the common one.
        let member = row.source != row.owner
            && self.binding_membership(row.owner, row.source, row.target)?
                == Kind::FeatureMembership;
        let domain = if member {
            Ok(Some(Context::Direct(row.owner)))
        } else if self.kind(row.owner)? == Kind::TransitionUsage
            && self.kind(row.source)?.is_a(Kind::Succession)
            && self.structural_owner(row.source) == Some(row.owner)
        {
            contexts
                .direct(row.source)
                .map(|domains| match domains[..] {
                    [only] => Some(only),
                    _ => None,
                })
        } else {
            contexts.common(row.source, row.target)
        };
        let context = match domain {
            Ok(c) => c,
            Err(Error::Pending) => {
                choices.bindings.push(row.owner);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        choices.actions.push((
            row.owner,
            Action::Binding(Binding {
                source: Endpoint::Existing(row.source),
                target: row.target,
                contexts: context.into_iter().collect(),
                initial: false,
            }),
        ));
        Ok(())
    }

    fn choose_value(
        &self,
        i: usize,
        contexts: &Contexts<'_>,
        anchors: &Anchors,
        choices: &mut Choices,
    ) -> Result<()> {
        let n = &self.session.store.nodes()[i];
        let id = self.session.store.at(i)?;
        if self.flag(id, Field::IsDefault) {
            choices.default.get_or_insert(id);
            return Ok(());
        }
        let (Some(feature), Some(value)) = (n.parent, n.target) else {
            return Ok(());
        };
        if !self.kind(feature)?.is_a(Kind::Feature) {
            return Ok(());
        }
        let Some(result) = self.effective_result(value)? else {
            if self.specializes_value(feature)? {
                choices.generals.push(feature);
            } else {
                choices.bindings.push(feature);
            }
            return Ok(());
        };
        // Missing referents leave the expression's result subsetting
        // pending. An input can still bind the value through that result
        // unless its own specialization also depends on the referent.
        if self.kind(value)? == Kind::FeatureReferenceExpression
            && self.feature_referent(value)?.is_none()
            && !self.implicit_self_operand(value)?
        {
            choices.bindings.push(value);
            if let Some(owned) = self.result_parameter(value)? {
                choices.generals.push(owned);
            }
            if self.specializes_value(feature)? {
                choices.generals.push(feature);
                return Ok(());
            }
        }
        match contexts.value_binding(feature, feature, id, [value, result], anchors) {
            Ok(Some(binding)) => choices.actions.push((feature, Action::Binding(binding))),
            Ok(None) => {}
            Err(Error::Pending) => {
                choices.bindings.push(feature);
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::{PreparedSource, SourceRole};
    use std::fmt::Write;

    #[test]
    fn parallel_choices_preserve_order_defaults_and_missing_referents() {
        let mut text = String::from("package P { class C { feature x; feature y; ");
        for i in 0..384 {
            let value = match i % 11 {
                0 => "default x",
                1 => "= missing",
                _ => "= y",
            };
            write!(text, "feature v{i} {value};").unwrap();
        }
        text.push_str("} }");
        let file = PreparedSource::parse("P.kerml", SourceRole::Model, text.as_bytes()).unwrap();
        let mut batch = Batch::bind_prepared(vec![file], 1).unwrap();
        let find = |name: &str| batch.find(name).unwrap().unwrap();
        let x = find("P::C::x");
        let y = find("P::C::y");
        let mut rows: Vec<_> = (0..384)
            .map(|i| Inferred {
                owner: find(&format!("P::C::v{i}")),
                kind: Kind::BindingConnector,
                source: if i % 2 == 0 { x } else { y },
                target: if i % 2 == 0 { y } else { x },
            })
            .collect();
        let owner = find("P::C");
        rows.extend([x, y].map(|source| Inferred {
            owner: source,
            source,
            kind: Kind::TypeFeaturing,
            target: owner,
        }));
        let select = |batch: &Batch| {
            let contexts = Contexts::new(batch, &rows).unwrap();
            let anchors = Anchors::read(batch).unwrap();
            let selected = batch
                .binding_lookups(&rows, &contexts, &anchors, batch.threads)
                .unwrap();
            let actions: Vec<_> = selected
                .actions
                .into_iter()
                .map(|(owner, action)| {
                    let Action::Binding(binding) = action else {
                        panic!()
                    };
                    (owner, binding.target, binding.contexts)
                })
                .collect();
            (
                actions,
                selected.default,
                selected.bindings,
                selected.generals,
            )
        };
        let serial = select(&batch);
        assert!(serial.0.len() > rows.len());
        assert_eq!(
            serial.0[0],
            (rows[0].owner, y, vec![Context::Direct(owner)])
        );
        assert_eq!(serial.1, batch.of_kind(Kind::FeatureValue).next());
        assert!(!serial.2.is_empty());
        assert!(serial.3.contains(&rows[1].owner));
        for workers in [2, 8] {
            batch.set_threads(workers);
            assert_eq!(select(&batch), serial);
        }
    }
}
