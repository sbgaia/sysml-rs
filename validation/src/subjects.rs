//! Cases and requirements have one ordered feature view. Owned features
//! precede inherited features. Importing another type's subject does not make
//! that subject a parameter of the importing type.
use super::{known, parents::Members, Batch, Checks, Code, Field, Handle, Kind, Result, Severity};

struct Rules {
    subject: Code,
    position: Code,
    objective: Option<Code>,
}

impl Rules {
    fn for_kind(kind: Kind) -> Option<Self> {
        use Code::*;
        if kind.is_a(Kind::CaseDefinition) {
            Some(Self {
                subject: CaseDefinitionOnlyOneSubject,
                position: CaseDefinitionSubjectParameterPosition,
                objective: Some(CaseDefinitionOnlyOneObjective),
            })
        } else if kind.is_a(Kind::CaseUsage) {
            Some(Self {
                subject: CaseUsageOnlyOneSubject,
                position: CaseUsageSubjectParameterPosition,
                objective: Some(CaseUsageOnlyOneObjective),
            })
        } else if kind.is_a(Kind::RequirementDefinition) {
            Some(Self {
                subject: RequirementDefinitionOnlyOneSubject,
                position: RequirementDefinitionSubjectParameterPosition,
                objective: None,
            })
        } else if kind.is_a(Kind::RequirementUsage) {
            Some(Self {
                subject: RequirementUsageOnlyOneSubject,
                position: RequirementUsageSubjectParameterPosition,
                objective: None,
            })
        } else {
            None
        }
    }
}

#[derive(Default)]
struct Parameters {
    subjects: Vec<Handle>,
    objectives: Vec<Handle>,
    // Actors and stakeholders do not count. They leave the first position to
    // the subject.
    first_input: Option<Handle>,
}

impl Parameters {
    fn add(&mut self, b: &Batch, id: Handle, inherited_by: Option<Handle>) -> Result<()> {
        let member = b.node(id)?;
        let subject = member.kind.is_a(Kind::SubjectMembership);
        let first =
            self.first_input.is_none() && (subject || (is_input(b, id)? && !is_other_role(b, id)?));
        if !(subject || first || member.kind.is_a(Kind::ObjectiveMembership)) {
            return Ok(());
        }
        if let Some(owner) = inherited_by {
            let Some(declaring) = member.parent else {
                return Ok(());
            };
            if !b.specializes(owner, declaring)? {
                return Ok(());
            }
        }
        if first {
            self.first_input = Some(id);
        }
        if subject {
            self.subjects.push(id);
        } else if member.kind.is_a(Kind::ObjectiveMembership) {
            self.objectives.push(id);
        }
        Ok(())
    }
}

fn is_input(b: &Batch, membership: Handle) -> Result<bool> {
    let member = b.node(membership)?;
    let feature = member
        .target
        .filter(|t| member.kind.is_a(Kind::FeatureMembership) && t.slot() < b.explicit_count());
    Ok(feature.is_some_and(|t| matches!(b.scalar_text(t, Field::Direction), Some("in" | "inout"))))
}

// Whether the type declaring a subject writes another input before it.
fn follows_input(b: &Batch, subject: Handle) -> Result<bool> {
    let Some(declaring) = b.parent(subject)? else {
        return Ok(false);
    };
    for &id in b
        .children(declaring)?
        .iter()
        .take_while(|&&id| id != subject)
    {
        if is_input(b, id)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_other_role(b: &Batch, membership: Handle) -> Result<bool> {
    let kind = b.kind(membership)?;
    Ok(kind.is_a(Kind::ActorMembership) || kind.is_a(Kind::StakeholderMembership))
}

// Whether the type writes an input other than an actor or a stakeholder. A
// type can declare those two alone and keep the subject it inherits.
fn writes_input(b: &Batch, owner: Handle) -> Result<bool> {
    for &id in b.children(owner)? {
        if !is_other_role(b, id)? && is_input(b, id)? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Checks<'_> {
    pub(super) fn subjects(
        &mut self,
        owner: Handle,
        kind: Kind,
        members: Option<&Members>,
    ) -> Result<()> {
        let Some(rules) = Rules::for_kind(kind) else {
            return Ok(());
        };
        let b = self.batch;
        let mut own = Parameters::default();
        for &id in b.children(owner)? {
            own.add(b, id, None)?;
        }
        let mut inherited = Parameters::default();
        let known = members.is_some();
        if let Some(rows) = members {
            for &(id, _) in rows {
                inherited.add(b, id, Some(owner))?;
            }
        }

        if let Some(code) = rules.objective {
            self.limit(
                owner,
                code,
                &own.objectives,
                known.then_some(inherited.objectives.len()),
                "This case has more than one objective.",
            )?;
        }
        let message = if own.subjects.is_empty() && inherited.subjects.len() > 1 {
            self.inherited_subjects(owner, &inherited.subjects)?
        } else {
            "This declaration has more than one subject parameter.".into()
        };
        self.limit(
            owner,
            rules.subject,
            &own.subjects,
            known.then_some(inherited.subjects.len()),
            &message,
        )?;

        // The owned features come first in the feature list, so an input of
        // this type precedes an inherited subject. Actors and stakeholders
        // are the exception, since a requirement can declare them alone.
        // Without own inputs, the first inherited one must be the subject.
        let subject = own.subjects.first().or(inherited.subjects.first()).copied();
        let displaced = match (own.first_input, inherited.first_input) {
            (None, Some(id)) => Some(id) != subject,
            _ => false,
        };
        let severity = match subject {
            _ if displaced && self.parents.incomplete_names.contains(&owner) => Severity::Undecided,
            _ if displaced => Severity::Error,
            _ if own.subjects.is_empty() && writes_input(b, owner)? => Severity::Error,
            Some(id) if follows_input(b, id)? => Severity::Error,
            Some(_) => return Ok(()),
            None if known => Severity::Error,
            None => Severity::Undecided,
        };
        // An inherited issue belongs to the affected type in this source.
        let mark = match own.subjects.first() {
            Some(&m) => b.node(m)?.target.unwrap_or(owner),
            None => owner,
        };
        self.report(
            mark,
            rules.position,
            severity,
            if severity == Severity::Undecided {
                "An unresolved name leaves the inherited parameters open, so the first input is not known."
            } else {
                "The first input parameter must be the subject."
            },
        )
    }

    // Name the subjects. One written here redefines the subject of each general,
    // so it is the repair unless one general has several itself.
    fn inherited_subjects(&self, owner: Handle, subjects: &[Handle]) -> Result<String> {
        let b = self.batch;
        let mut names = Vec::new();
        let mut declaring = Vec::new();
        for &id in subjects {
            let member = b.node(id)?;
            let name = match member.target {
                Some(subject) => known(self.names.qualified_name(subject))?.flatten(),
                None => None,
            };
            names.push(name.unwrap_or_else(|| "one without a name".into()));
            declaring.extend(member.parent);
        }
        let mut message = format!(
            "This declaration inherits more than one subject parameter: {}.",
            names.join(" and ")
        );
        for general in b.inheritance_generals(owner)? {
            let mut count = 0;
            for &from in &declaring {
                count += usize::from(b.specializes(general, from)?);
            }
            if count > 1 {
                return Ok(message);
            }
        }
        message += " Redefine them with one: write 'subject;' in its body.";
        Ok(message)
    }

    pub(super) fn limit(
        &mut self,
        owner: Handle,
        code: Code,
        own: &[Handle],
        inherited: Option<usize>,
        message: &str,
    ) -> Result<()> {
        // A second written member always violates the limit. The first
        // written member may still conflict with an inherited one.
        if inherited.is_none() {
            self.undecided(
                own.first().copied().unwrap_or(owner),
                code,
                "An unresolved name leaves open how many of these are inherited.",
            )?;
        }
        if own.is_empty() && inherited.is_some_and(|n| n > 1) {
            return self.error(owner, code, message);
        }
        let skip = usize::from(inherited.unwrap_or(0) == 0);
        for &id in own.iter().skip(skip) {
            self.error(id, code, message)?;
        }
        Ok(())
    }
}
