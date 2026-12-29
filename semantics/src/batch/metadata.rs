//! Semantic metadata can supply generals before ordinary library defaults.
//! For implicit specialization only a checked syntactic metaclass cast is used.
//! Public feature evaluation instead runs the selected model-level expression.
use super::{evaluation::Evaluation, Batch, Field};
use crate::handles::HandleSet;
use crate::{Error, Handle, Kind, Result};
use std::collections::{BTreeMap, HashSet};

#[doc(hidden)]
pub fn reflective_metaclass(b: &Batch, kind: Kind) -> Result<Option<Handle>> {
    for (root, package) in [
        ("KerML", "Root"),
        ("KerML", "Core"),
        ("KerML", "Kernel"),
        ("SysML", "Systems"),
    ] {
        if let Some(t) = b.standard_target(&[root, package, kind.name()])? {
            if b.kind(t)?.is_a(Kind::Metaclass) {
                return Ok(Some(t));
            }
        }
    }
    Ok(None)
}

impl Batch {
    /// The metaclass of the abstract syntax that an element is an instance of.
    /// A library without it yields `None`.
    pub fn reflective_metaclass(&self, element: Handle) -> Result<Option<Handle>> {
        reflective_metaclass(self, self.kind(element)?)
    }

    /// Whether a metadata feature specializes the semantic metadata base.
    pub fn is_semantic(&self, metadata: Handle) -> Result<bool> {
        self.session.store.narrow(metadata, Kind::MetadataFeature)?;
        self.specializes_from_library(metadata, "Metaobjects::SemanticMetadata")
    }

    /// Whether a metadata feature specializes the reflective syntax base.
    pub fn is_syntactic(&self, metadata: Handle) -> Result<bool> {
        self.session.store.narrow(metadata, Kind::MetadataFeature)?;
        self.specializes_from_library(metadata, "KerML::Element")
    }

    /// Only a transient metaclass feature represents a syntax element.
    /// Ordinary metadata can annotate elements without representing them.
    pub fn syntax_element(
        &self,
        metadata: &super::evaluation::EvaluatedValue,
    ) -> Result<Option<Handle>> {
        use super::evaluation::EvaluatedValue;
        match metadata {
            EvaluatedValue::Metaclass(element) => {
                self.session.store.get(*element)?;
                Ok(Some(*element))
            }
            EvaluatedValue::Element(feature) => {
                self.session.store.narrow(*feature, Kind::MetadataFeature)?;
                Ok(None)
            }
            _ => Err(Error::WrongKind),
        }
    }

    pub(super) fn metadata_role(&self, edge: Handle) -> Result<bool> {
        let Some(feature) = self.parent(edge)? else {
            return Ok(false);
        };
        let Some(member) = self.parent(feature)? else {
            return Ok(false);
        };
        let Some(owner) = self.parent(member)? else {
            return Ok(false);
        };
        let kind = self.kind(owner)?;
        Ok(kind.is_a(Kind::Metaclass) || kind.is_a(Kind::MetadataFeature))
    }

    pub(super) fn owned_annotating_relationships(
        &self,
        annotator: Handle,
    ) -> impl Iterator<Item = Handle> + '_ {
        let nodes = self.session.store.nodes();
        self.related_children(annotator, false).filter(move |&id| {
            let item = &nodes[id.slot()];
            item.kind == Kind::Annotation && item.target != Some(annotator)
        })
    }

    pub(super) fn annotations(&self, annotator: Handle) -> impl Iterator<Item = Handle> + '_ {
        self.owning_relationship(annotator)
            .filter(|m| self.session.store.nodes()[m.slot()].kind == Kind::Annotation)
            .into_iter()
            .chain(self.owned_annotating_relationships(annotator))
    }

    // Explicit annotations replace the owning namespace. Keep the position
    // of an unresolved target for metadata evaluation and validation.
    #[doc(hidden)]
    pub fn annotated_elements(
        &self,
        annotator: Handle,
    ) -> impl Iterator<Item = Option<Handle>> + '_ {
        let mut annotations = self
            .annotations(annotator)
            .map(|h| self.session.store.nodes()[h.slot()].target)
            .peekable();
        let owner = self
            .owner_through(annotator, Kind::OwningMembership, Kind::Namespace)
            .filter(|_| annotations.peek().is_none());
        annotations.chain(owner.map(Some))
    }

    // An earlier unbound annotation could still be the first Type. Keep
    // the first known candidate so queries can mark just that slot pending.
    #[doc(hidden)]
    pub fn annotated_type(&self, metadata: Handle) -> Result<Option<(Handle, bool)>> {
        let mut uncertain = false;
        for target in self.annotated_elements(metadata) {
            let Some(element) = target else {
                uncertain = true;
                continue;
            };
            if self.kind(element)?.is_a(Kind::Type) {
                return Ok(Some((element, uncertain)));
            }
        }
        Ok(None)
    }

    /// Evaluate the first valuation of a metadata feature's selected role.
    /// No role or valuation yields `None`. An evaluated null is an empty
    /// sequence. The metadata itself supplies the target for nested reads.
    pub fn evaluate_feature(
        &self,
        metadata: Handle,
        base_feature: Handle,
    ) -> Result<Option<Evaluation>> {
        self.session.store.narrow(metadata, Kind::MetadataFeature)?;
        self.session.store.narrow(base_feature, Kind::Feature)?;
        self.require_bound()?;
        let Some(value) = self.metadata_value(metadata, base_feature)? else {
            // An unbound metaclass can still supply an inherited role.
            self.complete_types(metadata)?;
            return Ok(None);
        };
        if !self.is_model_level_evaluable(value)? {
            return Ok(Some(Evaluation::NotEvaluable));
        }
        self.evaluate(value, Some(metadata)).map(Some)
    }

    // evaluateFeature selects the first feature that redefines the requested
    // role. A redefining feature can itself inherit the value it selects.
    #[doc(hidden)]
    pub fn metadata_value(&self, metadata: Handle, role: Handle) -> Result<Option<Handle>> {
        let mut features = Vec::new();
        for &id in self.children(metadata)? {
            let m = self.session.store.get(id)?;
            if m.kind.is_a(Kind::FeatureMembership) {
                features.push(m.target.ok_or(Error::Pending)?);
            }
        }
        features.extend(
            self.session
                .inherited(metadata)?
                .into_iter()
                .filter_map(|(m, t)| {
                    self.session.store.nodes()[m.slot()]
                        .kind
                        .is_a(Kind::FeatureMembership)
                        .then_some(t)
                }),
        );
        for feature in features {
            let mut first = None;
            let mut seen = HashSet::new();
            let mut stack = vec![feature];
            while let Some(h) = stack.pop() {
                if !seen.insert(h) {
                    continue;
                }
                let base = stack.len();
                for id in self.related_children(h, false) {
                    let rel = self.session.store.get(id)?;
                    if rel.kind == Kind::FeatureValue && first.is_none() {
                        first = Some(rel.target.ok_or(Error::Pending)?);
                    } else if rel.kind.is_a(Kind::Redefinition) && rel.source == Some(h) {
                        stack.push(rel.target.ok_or(Error::Pending)?);
                    }
                }
                stack[base..].reverse();
            }
            if seen.contains(&role) {
                return Ok(first);
            }
        }
        Ok(None)
    }

    fn syntactic_type(&self, value: Handle) -> Result<Option<Handle>> {
        if self.kind(value)? != Kind::OperatorExpression
            || self.scalar_text(value, Field::Operator) != Some("meta")
        {
            return Ok(None);
        }
        let access = self.first_argument(value)?;
        if self.kind(access)? != Kind::MetadataAccessExpression {
            return Ok(None);
        }
        let referenced = self.first_target(access, Kind::Membership)?;
        let result = self.first_target(value, Kind::ReturnParameterMembership)?;
        let cast = self.first_target(result, Kind::FeatureTyping)?;
        let name = self.name(cast)?;
        let Some(kind) = Kind::from_name(name) else {
            return Ok(None);
        };
        if !self.kind(cast)?.is_a(Kind::Metaclass)
            || !self.kind(referenced)?.is_a(Kind::Type)
            || !self.kind(referenced)?.is_a(kind)
        {
            return Ok(None);
        }
        // The standard metaclasses are grouped in nested packages and
        // re-exported, so verify their declaring library by identity.
        let roots = [
            self.standard_target(&["KerML"])?,
            self.standard_target(&["SysML"])?,
        ];
        let mut cursor = self.parent(cast)?;
        while let Some(h) = cursor {
            if roots.contains(&Some(h)) {
                return Ok(Some(referenced));
            }
            cursor = self.parent(h)?;
        }
        Ok(None)
    }

    // Bind direct valuation references and classification operands before
    // dependents search their generals. Lazy branches own their expression.
    pub(super) fn metadata_operand(&self, membership: Handle) -> bool {
        let Some(reference) = self.owning_related_element(membership) else {
            return false;
        };
        if self.session.store.nodes()[reference.slot()].kind != Kind::FeatureReferenceExpression {
            return false;
        }
        let Some(operand) = self.owner_through(reference, Kind::FeatureValue, Kind::Feature) else {
            return false;
        };
        let mut current = operand;
        if let Some(call) =
            self.owner_through(operand, Kind::ParameterMembership, Kind::OperatorExpression)
        {
            if !matches!(
                self.scalar_text(call, Field::Operator),
                Some("istype" | "hastype" | "@" | "if")
            ) {
                return false;
            }
            current = call;
        }
        while let Some(owner) = self.structural_owner(current) {
            let kind = self.session.store.nodes()[owner.slot()].kind;
            if kind.is_a(Kind::Metaclass) || kind.is_a(Kind::MetadataFeature) {
                return true;
            }
            if !kind.is_a(Kind::Feature) {
                break;
            }
            current = owner;
        }
        false
    }

    // KerML 8.4.4.13.3 and 9.2.16.2.3. During binding the annotated syntax
    // element already has a fixed metaclass. Follow a conditional baseType
    // only when this identity alone determines the selected cast. A missing
    // role, type or receiver must never select the negative branch.
    fn conditional_base(
        &self,
        metadata: Handle,
        source: Handle,
        mut value: Handle,
    ) -> Result<Option<Handle>> {
        // Each read uses the original tag, including inherited expressions
        // that refer to an overridden default. A valuation can refer back
        // to itself through other roles or a selected conditional branch.
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(value) {
                return Err(Error::Cycle);
            }
            if self.kind(value)? == Kind::FeatureReferenceExpression {
                let member = self.reference_member(value)?;
                if member.is_some_and(|m| self.session.store.nodes()[m.slot()].target.is_none()) {
                    return Err(Error::Pending);
                }
                let Some(role) = self.feature_referent(value)? else {
                    return Ok(None);
                };
                let Some(next) = self.metadata_value(metadata, role)? else {
                    return Ok(None);
                };
                value = next;
                continue;
            }
            if self.kind(value)? != Kind::OperatorExpression
                || self.scalar_text(value, Field::Operator) != Some("if")
            {
                return self.syntactic_type(value);
            }
            if !self.annotated_elements(metadata).eq([Some(source)]) {
                return Ok(None);
            }
            let parameters = |call| -> Result<Vec<Handle>> {
                self.children(call)?
                    .iter()
                    .filter_map(|id| {
                        let edge = &self.session.store.nodes()[id.slot()];
                        (edge.kind == Kind::ParameterMembership)
                            .then_some(edge.target.ok_or(Error::Pending))
                    })
                    .collect()
            };
            let [test, yes, no] = parameters(value)?[..] else {
                return Ok(None);
            };
            let guard = self.first_target(test, Kind::FeatureValue)?;
            if self.kind(guard)? != Kind::OperatorExpression {
                return Ok(None);
            }
            let [operand, classifier] = parameters(guard)?[..] else {
                return Ok(None);
            };
            let reference = self.first_target(operand, Kind::FeatureValue)?;
            if self.kind(reference)? != Kind::FeatureReferenceExpression {
                return Ok(None);
            }
            let Some(field) = self.feature_referent(reference)? else {
                return Ok(None);
            };
            let Some(role) =
                self.standard_target(&["Metaobjects", "SemanticMetadata", "annotatedElement"])?
            else {
                return Ok(None);
            };
            if !self.redefines_role(field, role)? {
                return Ok(None);
            }
            let ty = self.first_target(classifier, Kind::FeatureTyping)?;
            let Some(kind) = Kind::from_name(self.name(ty)?) else {
                return Ok(None);
            };
            if reflective_metaclass(self, kind)? != Some(ty) {
                return Ok(None);
            }
            let actual = self.kind(source)?;
            let matches = match self.scalar_text(guard, Field::Operator) {
                Some("istype" | "@") => actual.is_a(kind),
                Some("hastype") => actual == kind,
                _ => return Ok(None),
            };
            // Lazy operands wrap the inline expression in a reference.
            let branch = self.first_target(if matches { yes } else { no }, Kind::FeatureValue)?;
            if self.kind(branch)? != Kind::FeatureReferenceExpression {
                return Ok(None);
            }
            value = self.first_target(branch, Kind::FeatureMembership)?;
        }
    }

    // The metaclass that gives an annotated type a base, with its feature.
    #[doc(hidden)]
    pub fn semantic_metadata(&self) -> Result<Option<(Handle, Handle)>> {
        let semantic = self.standard_target(&["Metaobjects", "SemanticMetadata"])?;
        let role = self.standard_target(&["Metaobjects", "SemanticMetadata", "baseType"])?;
        Ok(match (semantic, role) {
            (Some(semantic), Some(role))
                if self.kind(semantic)?.is_a(Kind::Metaclass)
                    && self.kind(role)?.is_a(Kind::Feature) =>
            {
                Some((semantic, role))
            }
            _ => None,
        })
    }

    /// The type that semantic metadata annotates, and the base it names.
    pub(super) fn metadata_base(
        &self,
        metadata: Handle,
        (semantic, role): (Handle, Handle),
    ) -> Result<Option<(Handle, Handle)>> {
        let Some((source, uncertain)) = self.annotated_type(metadata)? else {
            return Ok(None);
        };
        if !self.specializes(metadata, semantic)? {
            return Ok(None);
        }
        let Some(value) = self.metadata_value(metadata, role)? else {
            return Ok(None);
        };
        if uncertain {
            return Err(Error::Pending);
        }
        let base = self.conditional_base(metadata, source, value)?;
        Ok(base.map(|base| (source, base)))
    }

    /// The bases that semantic metadata adds to the types it annotates.
    pub(super) fn semantic_generals(&self) -> Result<BTreeMap<Handle, Vec<Handle>>> {
        let mut accepted = BTreeMap::<_, Vec<_>>::new();
        let Some(semantic) = self.semantic_metadata()? else {
            return Ok(accepted);
        };
        let mut proposals = BTreeMap::<Handle, Vec<Handle>>::new();
        for (i, node) in self.open_nodes() {
            if !node.kind.is_a(Kind::MetadataFeature) {
                continue;
            }
            let h = self.session.store.at(i)?;
            // A detached tag can still name a type in an active document.
            if self.containing_document(h)?.is_none() {
                continue;
            }
            let (source, base) = match self.metadata_base(h, semantic) {
                Ok(Some(pair)) => pair,
                Ok(None) | Err(Error::Cycle | Error::Pending | Error::Missing) => continue,
                Err(e) => return Err(e),
            };
            // A classifier specializes the types of a base feature. Inheritance
            // also follows cross-subsettings, which do not contribute types.
            // Other annotated types specialize the referenced type itself.
            let targets = proposals.entry(source).or_default();
            if self.kind(source)?.is_a(Kind::Classifier) && self.kind(base)?.is_a(Kind::Feature) {
                targets.extend(self.current_types(base)?);
            } else {
                targets.push(base);
            }
        }
        // Check the whole proposal set before accepting a new edge so a
        // cycle does not depend on which annotation was visited first.
        for (&source, targets) in &proposals {
            for &target in targets {
                let mut seen = HandleSet::default();
                let mut todo = vec![target];
                while let Some(h) = todo.pop() {
                    if !seen.insert(h) {
                        continue;
                    }
                    if h == source {
                        break;
                    }
                    self.explicit_generals(h, &mut todo)?;
                    if let Some(extra) = proposals.get(&h) {
                        todo.extend(extra);
                    }
                }
                if !seen.contains(&source) {
                    let known = accepted.entry(source).or_default();
                    if !known.contains(&target) {
                        known.push(target);
                    }
                }
            }
        }
        Ok(accepted)
    }
}
