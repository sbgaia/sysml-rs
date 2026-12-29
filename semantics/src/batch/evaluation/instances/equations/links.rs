//! A binding from a bare reference to a single part gives the reference
//! that part's value. With no constraints of its own to pass back, looking
//! up the part need not follow all the incoming paths (KerML 8.4.4.6.2).
use super::*;

impl Evaluator<'_> {
    pub(super) fn direct(&mut self, place: Place) -> Answer<Option<Handle>> {
        if self.batch.kind(place.1)? != Kind::PartUsage || self.supposing {
            return Ok(None);
        }
        if self.direct.is_none() {
            self.direct = Some(HashMap::new());
            let paths = answered(self.direct_paths())?.unwrap_or_default();
            // The references add no further declarations to the part.
            for &target in paths.values() {
                let root = (PACKAGE, target);
                self.equal.entry(root).or_insert_with(|| {
                    Rc::new(Equated {
                        places: vec![root],
                        ..Equated::default()
                    })
                });
            }
            self.direct = Some(paths);
        }
        let paths = self.direct.as_ref().unwrap();
        if paths.is_empty() || place.0 == PACKAGE {
            return Ok(None);
        }
        let mut path = vec![place.1];
        let mut owner = place.0;
        while let Some(h) = self.objects[owner].feature {
            self.budget.spend(1)?;
            path.push(h);
            owner = self.objects[owner].owner;
        }
        path.reverse();
        Ok(paths.get(&path).copied())
    }

    // Fall back to the full equation search unless the only bindings
    // are from a single reference in a composite path to a package part.
    fn direct_paths(&mut self) -> Answer<HashMap<Vec<Handle>, Handle>> {
        let b = self.batch;
        let ties = b.ties()?;
        if ties.equating.is_empty() || !ties.lives.is_empty() || ties.operands {
            return Err(Stop::Unsupported);
        }
        let mut paths = HashMap::new();
        for tie in &ties.ties {
            self.budget.spend(1)?;
            if tie.value {
                for end in tie.ends.iter().take(if tie.equates { 2 } else { 1 }) {
                    let h = *end.links.last().ok_or(Stop::Unsupported)?;
                    if b.kind(h)?.is_a(Kind::OccurrenceUsage) {
                        return Err(Stop::Unsupported);
                    }
                }
                continue;
            }
            if !b.kind(tie.site)?.is_a(Kind::BindingConnector)
                || b.owning_type(tie.site)?.is_some()
                || !self.exists(tie.site)?
            {
                return Err(Stop::Unsupported);
            }
            let [a, z] = tie.ends.as_slice() else {
                return Err(Stop::Unsupported);
            };
            let (mut owner, links, target) = match (a.links.as_slice(), z.links.as_slice()) {
                ([one], [first, rest @ ..]) | ([first, rest @ ..], [one]) if !rest.is_empty() => {
                    (*first, rest, *one)
                }
                _ => return Err(Stop::Unsupported),
            };
            self.budget.spend(links.len())?;
            self.require_part(owner, false)?;
            self.require_part(target, false)?;
            if b.owning_type(target)?.is_some() || b.owning_type(owner)?.is_some() {
                return Err(Stop::Unsupported);
            }
            let mut path = vec![owner];
            for (i, &role) in links.iter().enumerate() {
                owner = self.member_role(owner, role)?.ok_or(Stop::Unsupported)?;
                self.require_part(owner, i + 1 < links.len())?;
                path.push(owner);
            }
            if b.flag(owner, Field::IsComposite)
                || ties.redefined.contains_key(&owner)
                || b.owned_relationships(owner, Kind::FeatureMembership)
                    .next()
                    .is_some()
                || paths.insert(path, target).is_some()
            {
                return Err(Stop::Unsupported);
            }
            for ty in b.complete_types(owner)? {
                if !b.specializes(target, ty)? {
                    return Err(Stop::Unsupported);
                }
            }
        }
        Ok(paths)
    }

    fn require_part(&mut self, field: Handle, inner: bool) -> Answer<()> {
        let b = self.batch;
        let roles = self.roles(field)?;
        if b.kind(field)? != Kind::PartUsage
            || !roles.1
            || inner && !b.flag(field, Field::IsComposite)
            || !inner && self.has_general_feature(field)?
            || b.parameter_binding(field).map_err(binding_error)?.is_some()
        {
            return Err(Stop::Unsupported);
        }
        for &role in &roles.0 {
            let range = b.declared_range(role)?;
            if inner && range.is_none() {
                continue;
            }
            let range = range.ok_or(Stop::Unsupported)?;
            let bounds = b.multiplicity_bound_expressions(range)?;
            if bounds.is_empty() || !bounds.iter().all(|&h| b.literal_integer_text(h) == Ok("1")) {
                return Err(Stop::Unsupported);
            }
        }
        Ok(())
    }
}
