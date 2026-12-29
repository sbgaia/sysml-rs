//! Ownership constraints on annotations and implied relationships.
use super::{Checks, Code, Error, Handle, Kind, Result};
use sysml_semantics::batch::{queries::Side, LinkProperty};
use sysml_semantics::builder::{source_owner, stored_end, target_member, Field};

impl Checks<'_> {
    pub(super) fn element(&mut self, h: Handle, kind: Kind) -> Result<()> {
        let b = self.batch;
        if kind == Kind::Annotation {
            self.annotation(h)?;
        } else if kind.is_a(Kind::Relationship) {
            self.required_owner(h, kind)?;
        }
        self.required_content(h, kind)?;
        self.required_ends(h, kind)?;
        if b.unset_kind(h)? {
            self.undecided(
                h,
                Code::ElementKind,
                "The required value 'kind' is missing. The rules that depend on it are not decided.",
            )?;
        }
        for &id in b.children(h)? {
            let item = b.node(id)?;
            if !item.owned_as_related && item.kind.is_a(Kind::Relationship) && b.is_implied(id)? {
                if !b.includes_implied(h)? {
                    self.error(
                        h,
                        Code::ElementIsImpliedIncluded,
                        "This element owns an implied relationship, so its isImpliedIncluded must be true.",
                    )?;
                }
                break;
            }
        }
        Ok(())
    }

    // The notation provides the owner, but an edit can put a relationship
    // below any element.
    fn required_owner(&mut self, h: Handle, kind: Kind) -> Result<()> {
        let required = match kind {
            Kind::FeatureValue => Some(Kind::Feature),
            Kind::PortConjugation => Some(Kind::ConjugatedPortDefinition),
            _ => source_owner(kind),
        };
        let Some(required) = required else {
            return Ok(());
        };
        let b = self.batch;
        let owner = match b.owning_related_element(h) {
            Some(owner) => Some(b.kind(owner)?),
            None => None,
        };
        if !owner.is_some_and(|o| o.is_a(required)) {
            self.error(
                h,
                Code::RelationshipOwner,
                format!(
                    "The owner of this {} must be a {}, but it is {}.",
                    kind.name(),
                    required.name(),
                    owner.map_or("nothing", Kind::name)
                ),
            )?;
        }
        Ok(())
    }

    // A membership owns exactly its member. Any other relationship whose
    // notation has no body can own only what it relates. An edit can add or
    // take away elements in each of them.
    fn required_content(&mut self, h: Handle, kind: Kind) -> Result<()> {
        let b = self.batch;
        let member = target_member(kind);
        let is_type = kind.is_a(Kind::Type);
        let bodiless = is_type
            || matches!(kind, Kind::Annotation | Kind::PortConjugation)
            || (source_owner(kind).is_some()
                && !kind.is_a(Kind::Import)
                && kind != Kind::Membership);
        if !kind.is_a(Kind::Relationship) || !bodiless {
            return Ok(());
        }
        let mut owned = b.related_children(h, true).peekable();
        let missing = member.is_some() && owned.peek().is_none();
        let unrelated = if is_type && owned.peek().is_some() {
            match b.links(h, LinkProperty::RelatedElement) {
                Ok(related) => owned.any(|content| !related.contains(&content)),
                Err(open!()) => {
                    return self.undecided(
                        h,
                        Code::RelationshipContent,
                        format!(
                            "Not everything that this {} relates is known, so it is open whether that includes the element that it owns.",
                            kind.name()
                        ),
                    )
                }
                Err(error) => return Err(error),
            }
        } else {
            let item = b.node(h)?;
            owned.any(|content| Some(content) != item.source && Some(content) != item.target)
        };
        if missing || unrelated {
            let text = match member {
                Some(member) => format!(
                    "This {} must own exactly one {}.",
                    kind.name(),
                    member.name()
                ),
                None => format!(
                    "This {} can own only an element that it relates.",
                    kind.name()
                ),
            };
            self.error(h, Code::RelationshipContent, text)?;
        }
        Ok(())
    }

    // The notation always names these ends. An edit can leave one out, and
    // then no name is unresolved.
    fn required_ends(&mut self, h: Handle, kind: Kind) -> Result<()> {
        let b = self.batch;
        for (side, end) in [(Side::Source, Field::Source), (Side::Target, Field::Target)] {
            let Some((property, _)) = stored_end(kind, end) else {
                continue;
            };
            let present = side.stored(b.node(h)?).is_some()
                || (kind == Kind::Dependency && !b.dependency_end(h, side).is_empty());
            if !present && !self.unresolved.contains_key(&h) {
                self.error(
                    h,
                    Code::RelationshipEnds,
                    format!("This {} has no {}.", kind.name(), property.name()),
                )?;
            }
        }
        Ok(())
    }

    fn annotation(&mut self, h: Handle) -> Result<()> {
        let b = self.batch;
        let owner = b.owning_related_element(h);
        let owns_annotator = b.children(h)?.iter().any(|id| {
            let child = &b.nodes()[id.slot()];
            child.owned_as_related && child.kind.is_a(Kind::AnnotatingElement)
        });
        let owner_annotates =
            owner.is_some_and(|id| b.nodes()[id.slot()].kind.is_a(Kind::AnnotatingElement));
        if owner_annotates == owns_annotator {
            self.error(
                h,
                Code::AnnotationAnnotatingElement,
                "The annotation must either own its annotating element or belong to it.",
            )?;
        }
        let target = b.node(h)?.target;
        if owner.is_some() && target.is_none() {
            self.undecided(
                h,
                Code::AnnotationAnnotatedElementOwnership,
                "The annotated element is unresolved.",
            )?;
        } else if (owner.is_some() && owner == target) != owns_annotator {
            self.error(
                h,
                Code::AnnotationAnnotatedElementOwnership,
                "An annotation owns its annotating element exactly when the annotated element owns the annotation.",
            )?;
        }
        Ok(())
    }
}
