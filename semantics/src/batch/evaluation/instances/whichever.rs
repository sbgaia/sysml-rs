//! What holds for each value of a feature, or for one of them, without knowing
//! which one that is.
use super::equations::Place;
use super::ties::Tie;
use super::*;
use crate::batch::operations::closure;

impl Evaluator<'_> {
    /// The value that a collection gives the feature of each of its members. It can
    /// be declared again for the holder: `part a :> wheels;` in a definition and
    /// `part :>> wheels { ... }` in a usage of it. What is fixed there for the wheels
    /// holds for `a` as well (KerML 7.3.4.4, 7.3.4.5), read with the features of `a`.
    pub(super) fn fixed_for_each(
        &mut self,
        holder: Instance,
        field: Handle,
    ) -> Answer<Option<Values>> {
        let b = self.batch;
        // Only a default that the later declaration redefines gives way to it here.
        let own = b.parameter_binding(field).map_err(binding_error)?;
        let default = match own {
            Some(edge) => b.structural_owner(b.value_of(edge)?),
            None => None,
        };
        let mut said = Vec::new();
        let mut places = Vec::new();
        for again in self.declared_again(holder)? {
            for &found in self.same_features(again, field)?.iter() {
                let edge = b.parameter_binding(found).map_err(binding_error)?;
                let Some(edge) = edge.filter(|&edge| {
                    !b.flag(edge, Field::IsDefault) && !b.flag(edge, Field::IsInitial)
                }) else {
                    continue;
                };
                if default.is_some_and(|h| b.specializes(found, h) != Ok(true)) {
                    return Ok(None);
                }
                let stated = b.value_of(edge)?;
                let values = self.nested(|e| e.eval(stated, holder));
                self.cuts += usize::from(matches!(values, Err(Stop::Unbounded)));
                let Some(values) = answered(values)? else {
                    return Ok(None);
                };
                said.push(values);
                places.push((holder, found));
            }
        }
        if said.is_empty()
            || said
                .iter()
                .flatten()
                .any(|v| matches!(v, Value::Unknown(_)))
        {
            return Ok(None);
        }
        // Another name of the member can say something else.
        if self.is_said_elsewhere((holder, field), &places, false)? {
            return Ok(None);
        }
        self.common(places.into_iter().zip(said).collect())
    }

    /// The later declarations of the collections that this thing is a member of, and of
    /// its place in one that something around it is a member of.
    pub(super) fn declared_again(&mut self, object: Instance) -> Answer<Vec<Handle>> {
        let b = self.batch;
        let mut found = Vec::new();
        let mut path = Vec::new();
        let mut member = object;
        while let Some(feature) = self.objects[member].feature {
            let holder = self.objects[member].owner;
            if self.objects[member].constructed {
                break;
            }
            let collections = self.redeclared(feature)?;
            let names = match collections.is_empty() {
                true => Rc::default(),
                false => self.other_names(holder)?,
            };
            for &name in [holder].iter().chain(names.iter()) {
                let Some(of) = self.objects[name].feature else {
                    continue;
                };
                for &general in collections.iter() {
                    self.budget.spend(1)?;
                    let again = self.member_role(of, general)?.filter(|&h| h != general);
                    let Some(again) = again else {
                        continue;
                    };
                    if !b.specializes(feature, again)? {
                        for inside in self.same_inside(again, &path)? {
                            if !found.contains(&inside) {
                                found.push(inside);
                            }
                        }
                    }
                }
            }
            path.push(feature);
            member = holder;
        }
        Ok(found)
    }

    // The generals of the feature that something redefines. Each value asks for them.
    fn redeclared(&mut self, feature: Handle) -> Answer<Rc<[Handle]>> {
        if let Some(known) = self.redeclared.get(&feature) {
            return Ok(Rc::clone(known));
        }
        let b = self.batch;
        let redefined = &b.ties()?.redefined;
        let mut generals = Vec::new();
        if !redefined.is_empty() {
            generals = closure(feature, |h| b.session.inheritance_generals(h))?;
            generals.retain(|h| *h != feature && redefined.contains_key(h));
        }
        let generals: Rc<[Handle]> = generals.into();
        self.redeclared.insert(feature, Rc::clone(&generals));
        Ok(generals)
    }

    // Any performance of the step without a number that owns the tie, if a step that
    // subsets it surely happens once: with `perform a [1];` there is an `a` (KerML
    // 7.3.4.4), and what the body of `a` says holds. Nothing else is known about that
    // performance. The end of the tie leads from there to the place.
    pub(super) fn performed_as(
        &mut self,
        said: &Tie,
        end: usize,
        place: Place,
    ) -> Answer<Option<Instance>> {
        let ties = self.batch.ties()?;
        let step = said.holder(self.batch);
        let numbered = step.and_then(|step| ties.numbered.get(&step));
        for &tie in numbered.into_iter().flatten() {
            self.budget.spend(1)?;
            let tie = &ties.ties[tie];
            let own = tie.ends[0].links[0];
            let Some(one) = self.nested(|e| e.instance_of(Some(own), place.0))? else {
                continue;
            };
            let holder = self.objects[one].owner;
            let Some((holder, field)) = self.place(&tie.ends[1].links, holder)? else {
                continue;
            };
            let any = ((holder, field), u32::MAX);
            let object = match self.frames.get(&any) {
                Some(&known) => known,
                None => {
                    let object = self.object(field, holder, Vec::new())?;
                    self.objects[object].index = any.1;
                    self.objects[object].vague = true;
                    self.frames.insert(any, object);
                    object
                }
            };
            // Another one that performs it, such as a second car, has its own places.
            match self.place(&said.ends[end].links, object)? {
                Some(here) if self.same_place(here, place)? => return Ok(Some(object)),
                _ => continue,
            }
        }
        Ok(None)
    }
}
