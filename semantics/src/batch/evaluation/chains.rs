//! Evaluate a path one bound feature at a time. Nested expressions keep the
//! outer contexts while every sequence element gets its own receiver.
use super::{
    references::Reads, Answer, Batch, Budget, Handle, Kind, Literal, Sequence, Step, Stop,
    TransientFeature,
};
use std::collections::HashMap;
use std::rc::Rc;

struct Frame {
    links: Rc<[Handle]>,
    length: usize,
    instance: usize,
    value: Option<Literal>,
}

#[derive(Default)]
pub(super) struct Context {
    pub(super) target: Option<Handle>,
    // Lookup only needs the innermost occurrence of each receiver. The
    // value of self must also retain repeats and invocation arguments.
    pub(super) links: Rc<[Handle]>,
    path: Sequence,
    // A single result declaration can be instantiated repeatedly with
    // different arguments. Its default values must not share cache entries.
    instance: usize,
    next_instance: usize,
    value: Option<Literal>,
    frames: Vec<Frame>,
    bindings: HashMap<(Handle, Handle), Option<Handle>>,
}

impl Context {
    pub(super) fn enter(&mut self, receiver: Literal, budget: &mut Budget) -> Answer<()> {
        self.frames.push(Frame {
            links: Rc::clone(&self.links),
            length: self.path.len(),
            instance: self.instance,
            value: self.value.take(),
        });
        if let Literal::Transient(feature) = &receiver {
            if let TransientFeature::Chain(path) = feature.as_ref() {
                budget.spend(path.len())?;
                // The value of self starts with the target, which is no step.
                let own = match path.first() {
                    Some(Literal::Element(h) | Literal::Target(h)) => self.target == Some(*h),
                    Some(Literal::Transient(t)) => {
                        self.target.is_none() && matches!(**t, TransientFeature::EmptyTarget)
                    }
                    _ => false,
                };
                for link in &path[usize::from(own)..] {
                    self.append(link.clone(), budget)?;
                }
                return Ok(());
            }
        }
        self.append(receiver, budget)
    }

    fn append(&mut self, value: Literal, budget: &mut Budget) -> Answer<()> {
        let receiver = match &value {
            Literal::Element(h) | Literal::Target(h) => Some(*h),
            Literal::Transient(t) => match t.as_ref() {
                TransientFeature::Constructed { result, .. } => {
                    self.next_instance += 1;
                    self.instance = self.next_instance;
                    Some(*result)
                }
                _ => None,
            },
            Literal::Metaclass(_) => None,
            _ => return Err(Stop::Unsupported),
        };
        if let Some(receiver) = receiver {
            budget.spend(self.links.len() + 1)?;
            if self.links.first() != Some(&receiver) {
                self.links = std::iter::once(receiver)
                    .chain(self.links.iter().copied().filter(|&h| h != receiver))
                    .collect();
            }
        }
        self.path.push(value);
        Ok(())
    }

    pub(super) fn leave(&mut self) -> Answer<()> {
        let parent = self.frames.pop().ok_or(Stop::Unsupported)?;
        self.path.truncate(parent.length);
        self.links = parent.links;
        self.instance = parent.instance;
        self.value = parent.value;
        Ok(())
    }

    pub(super) fn key(&self, feature: Handle) -> (Handle, Rc<[Handle]>, usize) {
        (feature, Rc::clone(&self.links), self.instance)
    }

    // Longer paths can carry additional bindings from enclosing receivers.
    pub(super) fn constructed_receiver(&self) -> Option<&std::sync::Arc<TransientFeature>> {
        match self.path.as_slice() {
            [Literal::Transient(t)]
                if matches!(t.as_ref(), TransientFeature::Constructed { .. }) =>
            {
                Some(t)
            }
            _ => None,
        }
    }

    pub(super) fn supplied(
        &self,
        feature: Handle,
        budget: &mut Budget,
    ) -> Answer<Option<&Sequence>> {
        if self.instance != 0 {
            for value in self.path.iter().rev() {
                budget.spend(1)?;
                let Literal::Transient(t) = value else {
                    continue;
                };
                if let TransientFeature::Constructed { fields, .. } = t.as_ref() {
                    budget.spend(fields.len())?;
                    if let Some((_, values)) = fields.iter().find(|(h, _)| *h == feature) {
                        return Ok(Some(values));
                    }
                }
            }
        }
        Ok(None)
    }

    pub(super) fn has_receiver(&self) -> bool {
        self.target.is_some() || !self.path.is_empty()
    }

    pub(super) fn receiver(&mut self, batch: &Batch, budget: &mut Budget) -> Answer<Literal> {
        if let Some(value) = &self.value {
            return Ok(value.clone());
        }
        let target = match self.target {
            None => Literal::Transient(TransientFeature::EmptyTarget.into()),
            Some(t) if batch.kind(t)?.is_a(Kind::Feature) => Literal::Element(t),
            Some(t) => Literal::Target(t),
        };
        if self.path.is_empty() {
            return Ok(target);
        }
        budget.spend(self.path.len() + 1)?;
        let links = std::iter::once(target)
            .chain(self.path.iter().cloned())
            .collect();
        let value = Literal::Transient(TransientFeature::Chain(links).into());
        self.value = Some(value.clone());
        Ok(value)
    }

    /// The feature of a receiver or of the target that is the role or
    /// redefines it.
    pub(super) fn select(
        &mut self,
        batch: &Batch,
        role: Handle,
        budget: &mut Budget,
    ) -> Answer<Option<Handle>> {
        budget.spend(self.links.len() + usize::from(self.target.is_some()))?;
        for &receiver in self.links.iter().chain(self.target.iter()) {
            let field = match self.bindings.entry((receiver, role)) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    *e.insert(batch.effective_feature(receiver, role)?)
                }
            };
            if field.is_some() {
                return Ok(field);
            }
        }
        Ok(None)
    }
}

impl Batch {
    pub(super) fn chain_links(&self, feature: Handle) -> Answer<Vec<Handle>> {
        let mut links = Vec::new();
        for &id in self.children(feature)? {
            let item = self.session.store.get(id)?;
            if item.kind == Kind::FeatureChaining {
                links.push(item.target.ok_or(Stop::Unresolved(id))?);
            }
        }
        Ok(links)
    }

    pub(super) fn value_path(&self, end: Handle) -> Answer<Vec<Handle>> {
        let links = self.chain_links(end)?;
        Ok(if links.is_empty() { vec![end] } else { links })
    }

    /// The path that a dot adds to its operand.
    pub(super) fn dotted_path(&self, call: Handle) -> Answer<Vec<Handle>> {
        for edge in self.owned_relationships(call, Kind::Membership) {
            if !self.kind(edge)?.is_a(Kind::ParameterMembership) {
                let feature = self.session.store.get(edge)?.target;
                return self.value_path(feature.ok_or(Stop::Unresolved(call))?);
            }
        }
        Err(Stop::Unsupported)
    }

    pub(super) fn dot(
        &self,
        call: Handle,
        work: &mut Vec<Step<'_>>,
        values: &mut [Option<Sequence>],
    ) -> Answer<()> {
        let source = values.last_mut().ok_or(Stop::Unsupported)?;
        if source.is_none() {
            *source = Some(vec![Literal::Element(call)]);
            return Ok(());
        }
        let links = self.dotted_path(call)?;
        if self.kind(links[0])?.is_a(Kind::Feature) {
            work.push(Step::Chain(Path::new(links)));
        } else {
            *source = Some(vec![Literal::Element(call)]);
        }
        Ok(())
    }
}

pub(super) struct Path {
    links: Rc<[Handle]>,
    at: usize,
}

impl Path {
    pub(super) fn new(links: impl Into<Rc<[Handle]>>) -> Self {
        Self {
            links: links.into(),
            at: 0,
        }
    }

    pub(super) fn start(
        self,
        reads: &mut Reads,
        work: &mut Vec<Step<'_>>,
        values: &mut Vec<Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let source = values.pop().flatten().ok_or(Stop::Unsupported)?;
        Box::new(Gather {
            path: self,
            remaining: source.into_iter(),
            output: Vec::new(),
        })
        .advance(reads, work, values, budget)
    }
}

pub(super) struct Gather {
    path: Path,
    remaining: std::vec::IntoIter<Literal>,
    output: Sequence,
}

impl Gather {
    fn advance(
        mut self: Box<Self>,
        reads: &mut Reads,
        work: &mut Vec<Step<'_>>,
        values: &mut Vec<Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let Some(value) = self.remaining.next() else {
            values.push(Some(self.output));
            return Ok(());
        };
        let feature = self.path.links[self.path.at];
        let tail = (self.path.at + 1 < self.path.links.len()).then(|| Path {
            links: Rc::clone(&self.path.links),
            at: self.path.at + 1,
        });
        let next = match value {
            Literal::Metaclass(element) => Step::Reflect(element, feature),
            _ => Step::Read(feature),
        };
        reads.context.enter(value, budget)?;
        work.push(Step::Gather(self));
        if let Some(tail) = tail {
            work.push(Step::Chain(tail));
        }
        work.push(next);
        Ok(())
    }

    pub(super) fn resume(
        mut self: Box<Self>,
        reads: &mut Reads,
        work: &mut Vec<Step<'_>>,
        values: &mut Vec<Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        reads.context.leave()?;
        let result = values.pop().flatten().ok_or(Stop::Unsupported)?;
        budget.spend(result.len())?;
        self.output.extend(result);
        self.advance(reads, work, values, budget)
    }
}
