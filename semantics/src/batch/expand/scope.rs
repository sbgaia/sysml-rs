//! Plan against the bound graph once. A first inheritance query installs
//! only its inputs, retaining the same plan for later completion.
use super::super::{bindings::Bindings, inferred::Plan};
use super::{withheld::Withheld, Batch, Expansion, Handle, HashMap, Kind, Result};

use crate::lists::Lists;
use crate::sources::SourceRole;

#[derive(Clone, Copy)]
pub(in crate::batch) struct Receivers {
    first: Handle,
    second: Option<Handle>,
}

// Retain the roots only, never the active bitmap, across an edit.
type LibraryRoots = [Option<Handle>; 3];

#[derive(Clone, Copy)]
pub(in crate::batch) enum Request {
    All,
    Membership(Receivers),
    // Earlier membership queries and extra library bodies to restore after edits.
    Model(Option<Receivers>, LibraryRoots),
}

pub(super) struct CompletionPlan {
    pub(super) plan: Plan,
    pub(super) bindings: Bindings,
    pub(super) names: HashMap<Handle, Handle>,
    pub(super) withheld: Withheld,
}

pub(in crate::batch) struct PartialCompletion {
    active: Vec<bool>,
    request: Request,
    stage: CompletionPlan,
    snapshots: HashMap<Handle, Handle>,
    classifier_generals: std::sync::OnceLock<HashMap<Handle, Vec<Handle>>>,
}

impl Expansion {
    pub(in crate::batch) fn request(&self) -> Request {
        self.partial.as_ref().map_or(Request::All, |p| p.request)
    }
}

impl Batch {
    /// Rebind and restore the previous completion scope after a library edit.
    /// Edits confined to model sources leave completion for the next query.
    pub fn refresh(&mut self) -> Result<()> {
        let request = self.refresh_request.filter(|_| self.library_dirty);
        self.bind()?;
        match request {
            None => Ok(()),
            Some(Request::All) => self.complete(),
            Some(Request::Membership(h)) => self.refresh_memberships(h),
            Some(Request::Model(receiver, mut library)) => {
                if let Some(h) = receiver {
                    self.refresh_memberships(h)?;
                }
                for root in &mut library {
                    if let Some(h) = *root {
                        if self.containing_document(h)?.is_none() {
                            *root = None;
                        }
                    }
                }
                self.complete_scope(Request::Model(None, library))
            }
        }
    }

    fn refresh_memberships(&mut self, roots: Receivers) -> Result<()> {
        for h in [Some(roots.first), roots.second].into_iter().flatten() {
            if self.containing_document(h)?.is_some() {
                self.complete_memberships(h)?;
            }
        }
        Ok(())
    }

    pub(in crate::batch) fn installed(&self, h: Handle) -> bool {
        self.generated_flags.as_ref().is_some_and(|x| {
            x.partial
                .as_ref()
                .is_none_or(|a| a.active.get(h.slot()).copied().unwrap_or(false))
        })
    }

    // Only non-feature classifiers have all their inferred specializations
    // in the direct plan. Feature chains and generated inputs require installation.
    pub(in crate::batch) fn planned_classifier_generals(&self, h: Handle) -> &[Handle] {
        let Some(partial) = self
            .generated_flags
            .as_ref()
            .and_then(|f| f.partial.as_ref())
        else {
            return &[];
        };
        let index = partial.classifier_generals.get_or_init(|| {
            let mut index = HashMap::<Handle, Vec<Handle>>::new();
            for row in &partial.stage.plan.direct {
                if row.kind.is_a(Kind::Specialization)
                    && self.session.store.nodes()[row.source.slot()]
                        .kind
                        .is_a(Kind::Classifier)
                {
                    index.entry(row.source).or_default().push(row.target);
                }
            }
            index
        });
        index.get(&h).map_or(&[], Vec::as_slice)
    }

    /// Materialize the inputs of an inherited membership query. Each
    /// installation scans the plan, so allow one independent extension
    /// in library-backed batches before promoting a wider workload.
    pub fn complete_memberships(&mut self, receiver: Handle) -> Result<()> {
        self.session.store.narrow(receiver, Kind::Type)?;
        if self.installed(receiver) {
            return Ok(());
        }
        if self.generated_flags.as_ref().is_some_and(|f| {
            matches!(
                f.request(),
                Request::Model(..)
                    | Request::Membership(Receivers {
                        second: Some(_),
                        ..
                    })
            )
        }) {
            return self.complete_body(receiver);
        }
        self.complete_scope(Request::Membership(Receivers {
            first: receiver,
            second: None,
        }))
    }

    /// Install both operands of a domain query in one membership pass.
    /// Later reads retain the usual limits on independent extensions.
    pub fn complete_domain_inputs(&mut self, first: Handle, second: Handle) -> Result<()> {
        self.session.store.narrow(first, Kind::Type)?;
        self.session.store.narrow(second, Kind::Type)?;
        if first == second || self.generated_flags.is_some() {
            self.complete_memberships(first)?;
            return self.complete_memberships(second);
        }
        self.complete_scope(Request::Membership(Receivers {
            first,
            second: Some(second),
        }))
    }

    // Follow generals and the declarations that can mask inherited features.
    // Imports and flow directions can need a wider context. Complete those
    // cases in one pass, as for a restored graph with supplied identities.
    fn membership_scope(
        &self,
        roots: Receivers,
        stage: &CompletionPlan,
        previous: Option<&[bool]>,
    ) -> Result<Option<Vec<bool>>> {
        // As for model validation, a second partial pass is intended to
        // avoid materializing the rest of a library. Standalone models
        // retain their existing promotion on the next independent read.
        if self.supplied_ids.is_some()
            || (previous.is_some()
                && self
                    .documents
                    .iter()
                    .all(|d| d.source.role == SourceRole::Model))
        {
            return Ok(None);
        }
        // Installed types already have a closed set of inputs. Stop there
        // before following generated children outside the source slots.
        let mut active = previous.map_or_else(|| vec![false; self.details.len()], |a| a.to_vec());
        let mut masks = vec![false; active.len()];
        let mut generals = Vec::new();
        for row in &stage.plan.direct {
            if row.kind.is_a(Kind::Specialization) {
                generals.push((row.source, row.target));
            }
            if row.kind.is_a(Kind::Redefinition) {
                masks[row.source.slot()] = true;
            }
        }
        generals.extend(stage.plan.chains.iter().map(|&(h, [_, tail])| (h, tail)));
        generals.extend(stage.plan.crossings.iter().map(|c| (c.end, c.cross)));
        generals.extend(stage.plan.control.inputs());
        // Installing a product or its use requires the products it names.
        for p in &stage.plan.products {
            generals.extend(p.generals.iter().map(|&h| (p.cross, h)));
            generals.extend(p.dependents.iter().map(|&h| (h, p.cross)));
        }
        // The binding and the invocation input are installed together.
        for t in &stage.plan.triggers {
            generals.extend([(t.owner, t.call), (t.call, t.owner)]);
        }
        let generals = Lists::grouped(active.len(), generals);
        let mut todo = vec![roots.first];
        todo.extend(roots.second);
        while let Some(h) = todo.pop() {
            if h.slot() >= active.len() {
                return Ok(None);
            }
            if std::mem::replace(&mut active[h.slot()], true) {
                continue;
            }
            let node = self.session.store.get(h)?;
            if !node.kind.is_a(Kind::Type)
                || node.kind == Kind::FlowEnd
                || self.session.has_inheritable_imports(h)
            {
                return Ok(None);
            }
            if node.kind.is_a(Kind::Feature) {
                if let Some(owner) = self.structural_owner(h) {
                    if self.kind(owner)?.is_a(Kind::Type) {
                        todo.push(owner);
                    }
                }
            }
            todo.extend(self.session.inheritance_generals(h)?);
            todo.extend(generals.at(h.slot()));
            for edge in self.related_children(h, false) {
                let item = self.session.store.get(edge)?;
                if !item.kind.is_a(Kind::Membership) {
                    continue;
                }
                if let Some(t) = item.target {
                    let target = self.session.store.get(t)?;
                    if target.kind.is_a(Kind::Feature)
                        && (target.may_redefine
                            || masks.get(t.slot()).copied().unwrap_or(true)
                            || target.is_end
                            || item.kind.is_a(Kind::ParameterMembership))
                    {
                        todo.push(t);
                    }
                }
            }
        }
        Ok((!stage.bindings.missing_snapshot(&active)).then_some(active))
    }

    // Bound the number of independent library reads. Each additional root
    // scans the plan once, even when it needs very few generated elements.
    pub(in crate::batch) fn complete_body(&mut self, receiver: Handle) -> Result<()> {
        if receiver.slot() >= self.details.len() {
            return self.complete();
        }
        let Some(i) = self.containing_document(receiver)? else {
            return self.complete();
        };
        if self.documents[i].source.role == SourceRole::Model {
            return self.complete_model_sources();
        }
        let mut roots = match self.generated_flags.as_ref().map(Expansion::request) {
            Some(Request::Model(_, roots)) => roots,
            Some(Request::Membership(_)) => LibraryRoots::default(),
            _ => return self.complete(),
        };
        if self.body_complete(receiver) {
            return Ok(());
        }
        let Some(next) = roots.iter_mut().find(|r| r.is_none()) else {
            return self.complete();
        };
        *next = Some(receiver);
        self.complete_scope(Request::Model(None, roots))
    }

    #[doc(hidden)]
    pub fn complete_model_sources(&mut self) -> Result<()> {
        if self
            .documents
            .iter()
            .all(|d| d.source.role == SourceRole::Library)
            && !self.is_partially_expanded()
        {
            return Ok(());
        }
        self.complete_scope(Request::Model(None, LibraryRoots::default()))
    }

    // Only the validation scope includes entire type bodies. A membership
    // request alone cannot settle constraints on arbitrary nested features.
    #[doc(hidden)]
    pub fn body_complete(&self, h: Handle) -> bool {
        self.generated_flags.as_ref().is_some_and(|flags| {
            flags.partial.as_ref().is_none_or(|p| {
                matches!(p.request, Request::Model(..))
                    && p.active.get(h.slot()).copied().unwrap_or(true)
            })
        })
    }

    // Walk current containment rather than original file ranges. Follow
    // explicit and planned references into the library, including the body
    // of an owning type when a nested feature is referenced directly.
    fn model_scope(
        &self,
        stage: &CompletionPlan,
        library: LibraryRoots,
    ) -> Result<Option<Vec<bool>>> {
        if self.supplied_ids.is_some()
            || self
                .documents
                .iter()
                .all(|d| d.source.role == SourceRole::Model)
        {
            return Ok(None);
        }
        // A previous model walk closed over all source inputs of this plan.
        // Installation adds only generated children beyond the source slots,
        // and edits retire the plan. Keep the old mask intact for rollback.
        let prior = self
            .generated_flags
            .as_ref()
            .and_then(|f| f.partial.as_ref());
        let mut active = match prior {
            Some(p) if matches!(p.request, Request::Model(..)) => p.active.clone(),
            _ => vec![false; self.details.len()],
        };
        let mut inputs = Vec::new();
        for row in &stage.plan.direct {
            if !active[row.owner.slot()] {
                inputs.extend([(row.owner, row.source), (row.owner, row.target)]);
            }
        }
        for &(h, links) in &stage.plan.chains {
            inputs.extend(links.map(|link| (h, link)));
        }
        for c in &stage.plan.crossings {
            inputs.extend(c.first.into_iter().chain([c.cross]).map(|h| (c.end, h)));
        }
        inputs.extend(stage.plan.control.inputs());
        for p in &stage.plan.products {
            let named = p.factors.iter().chain(&p.generals);
            let named = named.chain(p.defaults.iter().flatten());
            inputs.extend(named.map(|&h| (p.cross, h)));
            inputs.extend(p.dependents.iter().map(|&h| (h, p.cross)));
        }
        for t in &stage.plan.triggers {
            inputs.extend([t.call, t.receiver, t.role].map(|h| (t.owner, h)));
        }
        stage.bindings.add_inputs(&mut inputs);
        let inputs = Lists::grouped(active.len(), inputs);
        let mut todo: Vec<_> = self
            .documents
            .iter()
            .filter(|d| d.source.role == SourceRole::Model)
            .map(|d| d.root)
            .collect();
        todo.extend(library.into_iter().flatten());
        // An earlier inheritance read may have installed only part of
        // a type body. Cover the rest before treating that type as ready.
        if let Some(p) = prior.filter(|p| matches!(p.request, Request::Membership(_))) {
            for (i, &installed) in p.active.iter().enumerate() {
                if installed {
                    todo.push(self.session.store.at(i)?);
                }
            }
        }
        while let Some(h) = todo.pop() {
            if h.slot() >= active.len() || std::mem::replace(&mut active[h.slot()], true) {
                continue;
            }
            let node = self.session.store.get(h)?;
            if node.kind == Kind::FlowEnd {
                return Ok(None);
            }
            todo.extend(&node.children);
            todo.extend(node.source);
            // Namespace imports supply names during binding. Only a type
            // can inherit the imported members during validation.
            if !node.kind.is_a(Kind::Import)
                || node
                    .parent
                    .is_some_and(|p| self.session.store.nodes()[p.slot()].kind.is_a(Kind::Type))
            {
                todo.extend(node.target);
            }
            if let Some(owner) = self.structural_owner(h) {
                if self.kind(owner)?.is_a(Kind::Type) {
                    todo.push(owner);
                }
            }
            todo.extend(inputs.at(h.slot()));
        }
        Ok(Some(active))
    }

    // Explicit edges replace the provisional paths of an installed type.
    // The settled paths of a withheld one remain in their place.
    fn keep_withheld(&mut self, installed: impl Fn(Handle) -> bool) {
        let flags = self.generated_flags.as_ref().unwrap();
        let known = &mut self.session.library_generals;
        for (&h, targets) in &flags.withheld.generals {
            if installed(h) {
                known.resize(known.len().max(h.slot() + 1));
                known.set(h.slot(), targets.iter().copied());
            }
        }
        for (&h, targets) in &flags.withheld.redefined {
            if installed(h) {
                self.session.store.nodes_mut()[h.slot()].may_redefine = true;
                self.session.role_redefinitions.insert(h, targets.clone());
            }
        }
    }

    pub(super) fn complete_scope(&mut self, request: Request) -> Result<()> {
        self.complete_scope_with(request, std::convert::identity, |_| Ok(()))
    }

    // Only the JSON writer may observe a provisional promotion. No handle
    // allocated during the transaction may escape if the writer fails.
    pub(in crate::batch) fn complete_scope_with<E>(
        &mut self,
        mut request: Request,
        engine_error: fn(crate::Error) -> E,
        on_full: impl FnOnce(&Self) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        let (mut stage, active, prior) = if let Some(flags) = &self.generated_flags {
            let Some(prior) = &flags.partial else {
                return Ok(());
            };
            let active = if let Request::Model(_, library) = request {
                let roots = match prior.request {
                    Request::Membership(roots) => Some(roots),
                    Request::Model(_, _) if library.iter().all(Option::is_none) => return Ok(()),
                    Request::Model(roots, _) => roots,
                    Request::All => unreachable!(),
                };
                request = Request::Model(roots, library);
                self.model_scope(&prior.stage, library)
                    .map_err(engine_error)?
            } else if let (
                Request::Membership(Receivers {
                    first,
                    second: None,
                }),
                Request::Membership(next),
            ) = (prior.request, request)
            {
                request = Request::Membership(Receivers {
                    first,
                    second: Some(next.first),
                });
                self.membership_scope(next, &prior.stage, Some(&prior.active))
                    .map_err(engine_error)?
            } else {
                None
            };
            let prior = self
                .generated_flags
                .as_mut()
                .unwrap()
                .partial
                .take()
                .unwrap();
            (
                prior.stage,
                active,
                Some((prior.active, prior.snapshots, prior.request)),
            )
        } else {
            let library = self.settle_library().map_err(engine_error)?;
            let stage = self.stage(library);
            self.settled = 0;
            let mut stage = stage.map_err(engine_error)?;
            let active = match request {
                Request::All => None,
                Request::Membership(receiver) => self
                    .membership_scope(receiver, &stage, None)
                    .map_err(engine_error)?,
                Request::Model(_, library) => {
                    self.model_scope(&stage, library).map_err(engine_error)?
                }
            };
            self.generated_flags = Some(Expansion {
                omitted: false,
                partial: None,
                export_runs: Vec::new(),
                ids: std::sync::OnceLock::new(),
                implied: if active.is_some() {
                    Vec::new()
                } else {
                    Vec::with_capacity(stage.plan.direct.len())
                },
                deferred: std::mem::take(&mut stage.plan.deferred),
                withheld: std::mem::take(&mut stage.withheld),
                flow_directions: Vec::new(),
            });
            (stage, active, None)
        };
        self.ties.take();
        let start = self.session.store.nodes().len();
        let installed = prior
            .as_ref()
            .map(|(_, snapshots, _)| snapshots.clone())
            .unwrap_or_default();
        // A step can allocate several records. Record boundaries only when
        // selection changes, so earlier handles stay valid through promotion.
        let mut runs = Vec::new();
        let mut open = None;
        let mut step = 0;
        let selected = |h: Handle, slot: usize| {
            if active.is_none() && prior.is_none() {
                return true;
            }
            let take = active.as_ref().is_none_or(|a| a[h.slot()])
                && prior.as_ref().is_none_or(|(a, _, _)| !a[h.slot()]);
            if take {
                open.get_or_insert((step, slot));
            } else if let Some((index, first)) = open.take() {
                runs.push((index, first..slot));
            }
            step += 1;
            take
        };
        let result = self
            .install_completion(&stage, installed, selected)
            .and_then(|snapshots| {
                if active.is_none() {
                    self.complete_flow_directions()?;
                }
                Ok(snapshots)
            });
        let result = result.map_err(engine_error).and_then(|snapshots| {
            if let Some((index, first)) = open {
                runs.push((index, first..self.session.store.nodes().len()));
            }
            self.variability.take();
            let flags = self.generated_flags.as_mut().unwrap();
            flags.ids.take();
            flags.export_runs.extend(runs);
            if active.is_none() {
                flags.export_runs.sort_unstable_by_key(|(index, _)| *index);
                let names = std::mem::replace(
                    &mut self.name_roles,
                    std::sync::OnceLock::from(Ok(std::mem::take(&mut stage.names))),
                );
                let roles = std::mem::take(&mut self.session.role_redefinitions);
                let generals = std::mem::take(&mut self.session.library_generals);
                self.keep_withheld(|_| true);
                if let Err(error) = on_full(self) {
                    stage.names = self.name_roles.take().unwrap().unwrap();
                    self.name_roles = names;
                    self.session.role_redefinitions = roles;
                    self.session.library_generals = generals;
                    let flags = self.generated_flags.as_mut().unwrap();
                    flags.export_runs.retain(|(_, range)| range.start < start);
                    // complete_flow_directions appended exactly one assignment per end.
                    for h in flags.flow_directions.drain(..) {
                        self.details[h.slot()].values_mut().pop();
                    }
                    return Err(error);
                }
            }
            Ok(snapshots)
        });
        let snapshots = match result {
            Ok(s) => s,
            Err(error) => {
                self.ties.take();
                self.session.store.discard_suffix(start);
                if let Some((active, snapshots, request)) = prior {
                    let flags = self.generated_flags.as_mut().unwrap();
                    flags.implied.truncate(start - self.details.len());
                    flags.partial = Some(Box::new(PartialCompletion {
                        stage,
                        active,
                        snapshots,
                        classifier_generals: Default::default(),
                        request,
                    }));
                } else {
                    self.generated_flags = None;
                }
                return Err(error);
            }
        };
        if let Some(active) = active {
            // Name lookup on the remaining sources must use the original
            // role order, before generated parameters entered the graph.
            let mut roles = stage.names.clone();
            for row in &stage.plan.direct {
                if row.kind == Kind::Redefinition && !active[row.source.slot()] {
                    roles.entry(row.source).or_insert(row.target);
                }
            }
            self.name_roles = std::sync::OnceLock::from(Ok(roles));
            let known = &mut self.session.library_generals;
            for slot in (0..known.len()).filter(|&slot| active[slot]) {
                known.clear(slot);
            }
            self.session
                .role_redefinitions
                .retain(|h, _| !active[h.slot()]);
            self.keep_withheld(|h| active[h.slot()]);
            self.generated_flags.as_mut().unwrap().partial = Some(Box::new(PartialCompletion {
                stage,
                request,
                active,
                classifier_generals: Default::default(),
                snapshots,
            }));
        }
        Ok(())
    }
}
