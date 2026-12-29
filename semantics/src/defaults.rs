//! Candidate library generals for inheritance queries. A path is relative
//! to the mounted standard library. The caller must certify the target and
//! suppress self edges and redundant specializations by model identity.
use crate::Kind;

#[rustfmt::skip]
mod rules;

pub(crate) const RULE_COUNT: usize = rules::RULES.len();

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Typing {
    pub pending: bool,
    class: bool,
    data: bool,
    structure: bool,
    object_link: bool,
}

impl Typing {
    pub fn add(&mut self, kind: Kind) {
        self.class |= kind.is_a(Kind::Class);
        self.data |= kind.is_a(Kind::DataType);
        self.structure |= kind.is_a(Kind::Structure);
        self.object_link |= kind.is_a(Kind::AssociationStructure);
    }

    fn known(self, present: bool) -> Option<bool> {
        (present || !self.pending).then_some(present)
    }
}

/// A missing owner denotes a feature outside a type. An unknown end count
/// or unsettled typing must not be interpreted as negative evidence.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Facts {
    pub owner: Option<Kind>,
    pub membership: Option<Kind>,
    pub typing: Typing,
    pub owner_typing: Typing,
    pub owned_ends: Option<usize>,
    pub effective_binary: Option<bool>,
    pub conjugated: bool,
    pub individual: bool,
    pub composite: bool,
    pub negated: bool,
    pub end: bool,
    pub portion: bool,
    pub snapshot: bool,
    pub timeslice: bool,
    pub parallel_owner: Option<bool>,
    pub assumption: Option<bool>,
    pub trigger_action: Option<bool>,
    pub do_action: bool,
    // Whether the source is a state, and `None` while its name is missing.
    pub state_source: Option<Option<bool>>,
    pub else_action: Option<bool>,
    // Whether the model itself says what a multiplicity specializes.
    pub stated_range: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Candidate {
    pub rule: u8,
    pub path: &'static [&'static str],
    pub expected: Kind,
    pub relation: Kind,
}

#[derive(Debug, Default)]
pub(crate) struct Defaults {
    pub candidates: Vec<Candidate>,
    // Conditions that an unresolved name can still satisfy.
    pub pending: Vec<Candidate>,
}

/// The library path that a rule names.
pub(crate) fn path(rule: usize) -> &'static [&'static str] {
    rules::RULES[rule].path
}

struct Rule {
    path: &'static [&'static str],
    expected: Kind,
    when: When,
}

#[derive(Clone, Copy)]
enum When {
    Always,
    Individual,
    Binary,
    EffectiveBinary,
    BinaryObject,
    ObjectLink,
    HasEnds,
    ByClass,
    ByStructure,
    ByData,
    Suboccurrence,
    Portion,
    Timeslice,
    Snapshot,
    Subobject,
    Participant,
    Enclosed,
    OwnedPerformance,
    Subperformance,
    Negated(bool),
    Trigger(bool),
    Subaction,
    AcceptSubaction,
    Else(bool),
    Parallel(bool),
    StateSource(bool),
    Assumption(bool),
    Subrequirement,
    RequirementActor,
    CaseActor,
    MultiplicityOwner(Kind),
    Member(Kind),
    Owner(Kind, Kind),
    Composite(Kind, Kind),
}

impl Facts {
    pub(crate) fn is_subaction(self) -> bool {
        self.composite
            && self
                .owner
                .is_some_and(|k| k.is_a(Kind::ActionDefinition) || k.is_a(Kind::ActionUsage))
            && (!self
                .membership
                .is_some_and(|m| m.is_a(Kind::StateSubactionMembership))
                || self.do_action)
    }

    pub(crate) fn is_substate(self, parallel: bool) -> Option<bool> {
        Some(
            self.composite
                && self
                    .owner
                    .is_some_and(|k| k.is_a(Kind::StateDefinition) || k.is_a(Kind::StateUsage))
                && !self
                    .membership
                    .is_some_and(|m| m.is_a(Kind::StateSubactionMembership))
                && self.parallel_owner? == parallel,
        )
    }

    fn applies(self, kind: Kind, when: When) -> Option<bool> {
        let owner = |k| self.owner.is_some_and(|o| o.is_a(k));
        let member = |k| self.membership.is_some_and(|m| m.is_a(k));
        let action = || owner(Kind::ActionDefinition) || owner(Kind::ActionUsage);
        let state = || owner(Kind::StateDefinition) || owner(Kind::StateUsage);
        let requirement = || owner(Kind::RequirementDefinition) || owner(Kind::RequirementUsage);
        let performance = || owner(Kind::Behavior) || owner(Kind::Step);
        let structure = || {
            owner(Kind::Structure)
                || (owner(Kind::Feature)
                    && self.owner_typing.known(self.owner_typing.structure) == Some(true))
        };
        let occurrence = || {
            owner(Kind::Class)
                || owner(Kind::OccurrenceUsage)
                || (owner(Kind::Feature)
                    && self.owner_typing.known(self.owner_typing.class) == Some(true))
        };
        let typed_owner_pending = owner(Kind::Feature) && self.owner_typing.pending;
        // The metamodel redefines the types of a usage. All those of an
        // attribute are data types (SysML 8.3.7.3), those of an occurrence
        // are classes (8.3.9.4) and those of an action behaviors (8.3.17.4),
        // which are no structures. An unresolved name cannot be another kind.
        let typed = |present, never: Kind| {
            if kind.is_a(never) {
                Some(present)
            } else {
                self.typing.known(present)
            }
        };
        let binary = || {
            self.effective_binary
                .or_else(|| self.owned_ends.map(|n| n == 2))
        };
        use When::*;
        Some(match when {
            Always => true,
            Individual => self.individual,
            Binary => self.owned_ends? == 2,
            EffectiveBinary => binary()?,
            BinaryObject => binary()? && self.typing.known(self.typing.object_link)?,
            ObjectLink => self.typing.known(self.typing.object_link)?,
            HasEnds => self.owned_ends? > 0,
            ByClass => typed(self.typing.class, Kind::AttributeUsage)?,
            ByStructure if kind.is_a(Kind::ActionUsage) => self.typing.structure,
            ByStructure => typed(self.typing.structure, Kind::AttributeUsage)?,
            ByData => typed(self.typing.data, Kind::OccurrenceUsage)?,
            Suboccurrence | Portion => {
                let required = if matches!(when, Portion) {
                    self.portion || self.timeslice || self.snapshot
                } else {
                    self.composite
                };
                if !required || self.owner.is_none() {
                    false
                } else {
                    let child =
                        kind.is_a(Kind::OccurrenceUsage) || self.typing.known(self.typing.class)?;
                    if child && !occurrence() && typed_owner_pending {
                        return None;
                    }
                    child && occurrence()
                }
            }
            Timeslice => self.timeslice,
            Snapshot => self.snapshot,
            Subobject | OwnedPerformance => {
                let required = self.composite
                    && self.owner.is_some()
                    && (matches!(when, OwnedPerformance)
                        || self.typing.known(self.typing.structure)?);
                let open = typed_owner_pending && !owner(Kind::ActionUsage);
                if required && !structure() && open {
                    return None;
                }
                required && structure()
            }
            Participant => self.end && (owner(Kind::Association) || owner(Kind::Connector)),
            Enclosed => performance(),
            Subperformance => self.composite && performance(),
            Negated(v) => self.negated == v,
            Trigger(v) => self.trigger_action? == v,
            Subaction | AcceptSubaction => {
                self.is_subaction() && (!matches!(when, AcceptSubaction) || !self.trigger_action?)
            }
            Else(v) => self.else_action? == v,
            Parallel(v) => self.is_substate(v)?,
            StateSource(v) => {
                self.composite
                    && (if v { state() } else { action() })
                    && self.state_source? == Some(v)
            }
            Assumption(v) => {
                self.composite
                    && member(Kind::RequirementConstraintMembership)
                    && self.assumption? == v
            }
            Subrequirement => {
                self.composite
                    && requirement()
                    && !(member(Kind::RequirementConstraintMembership) && self.assumption?)
            }
            RequirementActor => member(Kind::ActorMembership) && requirement(),
            CaseActor => member(Kind::ActorMembership) && !requirement(),
            // A default for a multiplicity that names no range of its own. No
            // rule narrows a stated one (KerML 8.3.3.1.9).
            MultiplicityOwner(k) => kind == Kind::Multiplicity && !self.stated_range && owner(k),
            Member(k) => member(k),
            Owner(a, b) => owner(a) || owner(b),
            Composite(a, b) => self.composite && (owner(a) || owner(b)),
        })
    }
}

/// Requirements are ordered from the concrete kind to its ancestors.
/// Only decided candidates are returned, even while others are pending.
pub(crate) fn defaults(kind: Kind, facts: &Facts) -> Defaults {
    let mut result = Defaults::default();
    if facts.conjugated || kind == Kind::ConjugatedPortDefinition {
        return result;
    }
    let relation = if kind.is_a(Kind::Feature) {
        Kind::Subsetting
    } else if kind.is_a(Kind::Classifier) {
        Kind::Subclassification
    } else {
        Kind::Specialization
    };
    for &index in rules::plan(kind) {
        let rule = &rules::RULES[index as usize];
        let into = match facts.applies(kind, rule.when) {
            None => &mut result.pending,
            Some(false) => continue,
            Some(true) => &mut result.candidates,
        };
        into.push(Candidate {
            rule: index,
            path: rule.path,
            expected: rule.expected,
            relation,
        });
    }
    result
}

#[cfg(test)]
mod tests;
