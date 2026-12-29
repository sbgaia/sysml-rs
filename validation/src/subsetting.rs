//! A subset must be accessible in some enclosing context. Redefinition
//! compares domains and directions in the effective context of each feature.
use super::{known, Batch, Checks, Code, Error, Field, Handle, Kind, Result, Severity};
use sysml_semantics::batch::queries::featuring_types;
use sysml_semantics::batch::queries::{direction, direction_of};

// Effective contexts for directions omit the implicit Base::Anything.
// For domain equality, a nonvariable feature also includes that type.
struct Domain {
    types: Vec<Handle>,
    variable: Option<bool>,
}

fn effective(b: &Batch, feature: Handle) -> Result<Domain> {
    let variable = known(b.is_variable(feature))?;
    let types = if variable == Some(true) {
        vec![b.owning_type(feature)?.ok_or(Error::Pending)?]
    } else {
        let types = featuring_types(b, feature)?;
        if variable.is_none() && (types.len() != 1 || b.owning_type(feature)? != Some(types[0])) {
            return Err(Error::Pending);
        }
        types
    };
    Ok(Domain { types, variable })
}

fn same_domain(b: &Batch, a: &Domain, z: &Domain) -> Result<bool> {
    let anything = b.standard_target(&["Base", "Anything"])?;
    let includes = |domain: &Domain| {
        if anything.is_some_and(|t| domain.types.contains(&t)) {
            Ok(true)
        } else {
            domain.variable.map(|v| !v).ok_or(Error::Pending)
        }
    };
    let contained = |x: &Domain, y: &Domain| {
        x.types
            .iter()
            .all(|&t| Some(t) == anything || y.types.contains(&t))
    };
    Ok(contained(a, z) && contained(z, a) && includes(a)? == includes(z)?)
}

impl Checks<'_> {
    // KerML 8.3.3.3.4: a parameter redefines the one at its position, also if it
    // names another one. A value for one of them is then the value of both.
    fn second_parameter(&mut self, parameter: Handle, target: Handle) -> Result<()> {
        let b = self.batch;
        let directed = |h: &Handle| b.scalar_text(*h, Field::Direction).is_some();
        for edge in b.owned_relationships(parameter, Kind::Redefinition) {
            let named = b.node(edge)?.target.filter(directed);
            let (Some(named), true, false) = (named, directed(&target), b.is_required(edge)?)
            else {
                continue;
            };
            let related = |x, y| Ok::<_, Error>(b.specializes(x, y)? || b.specializes(y, x)?);
            let owners = (b.owning_type(named)?, b.owning_type(target)?);
            if matches!(owners, (Some(x), Some(y)) if related(x, y)?) && !related(named, target)? {
                let message = format!(
                    "This parameter redefines '{}' by name and '{}' by its position: both have \
                     one value. Write the parameters in the order of the original.",
                    b.name(named)?,
                    b.name(target)?
                );
                let code = Code::ParameterRedefinitionPosition;
                self.report(edge, code, Severity::Warning, message)?;
            }
        }
        Ok(())
    }

    // An actor or stakeholder also redefines the one at its position if it was
    // meant as a further one. For other parameters a new name is usual.
    fn replaced_role(&mut self, parameter: Handle, target: Handle) -> Result<()> {
        let b = self.batch;
        let role = |h| match b.parent(h)?.map(|m| b.kind(m)).transpose()? {
            Some(k) if k.is_a(Kind::ActorMembership) => Ok(Some("actor")),
            Some(k) if k.is_a(Kind::StakeholderMembership) => Ok(Some("stakeholder")),
            _ => Ok::<_, Error>(None),
        };
        let (Some(own), Some(inherited)) = (role(parameter)?, role(target)?) else {
            return Ok(());
        };
        for edge in b.owned_relationships(parameter, Kind::Redefinition) {
            if !b.is_required(edge)? {
                return Ok(());
            }
        }
        let names = b.current_names()?;
        let (Some(name), Some(old)) = (names.escaped_name(parameter)?, names.escaped_name(target)?)
        else {
            return Ok(());
        };
        if name == old {
            return Ok(());
        }
        let message = format!(
            "The {own} {name} replaces the inherited {inherited} {old}, because both have the \
             same position. Write \"{inherited} :>> {old};\" before it to keep both, or \
             \"{own} {name} :>> {old};\" to replace it on purpose."
        );
        let code = Code::ParameterRedefinitionPosition;
        self.report(parameter, code, Severity::Warning, message)
    }

    pub(super) fn subsetting_context(&mut self, edge: Handle) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let relation = b.node(edge)?;
        let redefinition = relation.kind.is_a(Kind::Redefinition);
        let implied = b.is_required(edge)?;
        if implied && !redefinition {
            return Ok(());
        }
        if self.in_implied {
            return Ok(());
        }
        let (Some(source), Some(target)) = (relation.source, relation.target) else {
            for code in [
                SubsettingFeaturingTypes,
                RedefinitionFeaturingTypes,
                RedefinitionDirectionConformance,
            ] {
                if code == SubsettingFeaturingTypes || redefinition {
                    self.undecided(
                        edge,
                        code,
                        "The subsetted or redefined feature is unresolved.",
                    )?;
                }
            }
            if let (Some(source), false) = (relation.source, implied) {
                self.subsetting_bounds(edge, source, None, redefinition)?;
            }
            return Ok(());
        };
        // An implied redefinition constrains its source feature. Its
        // direction diagnostic is attached to that source.
        if implied {
            self.second_parameter(source, target)?;
            self.replaced_role(source, target)?;
            return self.check_direction(source, source, target);
        }
        self.subsetting_bounds(edge, source, Some(target), redefinition)?;
        if relation.kind == Kind::Subsetting {
            self.inherited_number(edge, source)?;
        }
        self.decide(
            edge,
            SubsettingFeaturingTypes,
            match b.can_access(source, target) {
                // The owning type features it in any case, a variable
                // through its snapshots.
                Err(Error::Pending) => match b.owning_type(source)? {
                    Some(owner)
                        if known(b.is_featured_within(target, Some(owner)))? == Some(true) =>
                    {
                        Ok(true)
                    }
                    _ => Err(Error::Pending),
                },
                access => access,
            },
            "The subsetted feature must be accessible in an enclosing featuring type. \
             A feature of another feature needs a path with dots, such as engine.fuelPort.",
            "The featuring types or their specializations are incomplete.",
        )?;
        if !redefinition {
            return Ok(());
        }
        self.check_direction(edge, source, target)?;
        // A chain created as the endpoint names a nested feature.
        if b.parent(target)? == Some(edge) {
            return Ok(());
        }
        let differ = effective(b, source)
            .and_then(|a| same_domain(b, &a, &effective(b, target)?))
            .map(|same| !same);
        self.decide(
            edge,
            RedefinitionFeaturingTypes,
            differ,
            "The redefining and redefined features must have different featuring types.",
            "The featuring types of the two features are not all known.",
        )
    }

    // Whether a parameter can still redefine one of another direction. Results
    // are always outputs, subjects always inputs, and ends have no direction.
    fn may_turn(&self, feature: Handle) -> Result<bool> {
        let b = self.batch;
        if !b.open_redefinitions(feature) || b.is_end(feature)? {
            return Ok(false);
        }
        let fixed = |kind: Kind| {
            [Kind::ReturnParameterMembership, Kind::SubjectMembership]
                .iter()
                .any(|&fixed| kind.is_a(fixed))
        };
        let membership = b.parent(feature)?.map(|m| b.kind(m)).transpose()?;
        Ok(!membership.is_some_and(fixed))
    }

    /// The direction of a feature that can still redefine another.
    pub(super) fn open_direction(&mut self, feature: Handle) -> Result<()> {
        if !self.may_turn(feature)? {
            return Ok(());
        }
        self.undecided(
            feature,
            Code::RedefinitionDirectionConformance,
            "An unresolved name can make this feature redefine another.",
        )
    }

    fn check_direction(&mut self, marked: Handle, source: Handle, target: Handle) -> Result<()> {
        let code = Code::RedefinitionDirectionConformance;
        let b = self.batch;
        // open_direction() already covers this feature.
        let covered = marked == source && self.may_turn(source)?;
        let Some(expected) = direction(b, target) else {
            return Ok(());
        };
        let actual = direction(b, source);
        if expected == "inout" && actual.is_some() {
            return Ok(());
        }
        let domain = match effective(b, source) {
            Ok(d) => d,
            Err(open!()) if covered => return Ok(()),
            Err(open!()) => {
                return self.undecided(
                    marked,
                    code,
                    "The redefining feature's context is incomplete.",
                )
            }
            Err(e) => return Err(e),
        };
        for context in domain.types {
            let required = match direction_of(b, context, target) {
                Ok(Some(d)) => d,
                Ok(None) => continue,
                Err(open!()) if covered => continue,
                Err(open!()) => {
                    self.undecided(marked, code, "The inherited direction is unresolved.")?;
                    continue;
                }
                Err(e) => return Err(e),
            };
            if actual != Some(required) {
                self.error(
                    marked,
                    code,
                    "The direction must conform to that of the redefined feature in this context.",
                )?;
            }
        }
        Ok(())
    }
}
