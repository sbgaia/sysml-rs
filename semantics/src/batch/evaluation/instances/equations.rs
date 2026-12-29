//! Values that a feature gets from an equation elsewhere in its enclosing
//! instances: a binding connector, or the redefinition of a chain such as
//! engine.mass. All features that such equations connect have one value.
use super::super::operators;
use super::ties::known;
use super::*;
use crate::batch::operations::closure;
use crate::handles::HandleSet;
use std::cell::Cell;

mod agreement;
mod links;
pub(super) use agreement::{Asked, Clash};

/// A feature of one instance.
pub(super) type Place = (Instance, Handle);
/// The paths of bindings, and where they start.
pub(super) type Several = Vec<([Vec<Handle>; 2], Instance)>;

/// Two paths with the same value in the instance that declares them.
pub(super) struct Equation {
    /// The binding or the redefinition.
    site: Handle,
    paths: [Vec<Handle>; 2],
    /// The first path is a member that redefines the second one.
    redefines: bool,
}

/// The equations of a type or package. None if one of them has no known end.
type Equations = Option<Rc<[Equation]>>;

/// What the declarations of one feature say about its value.
enum Given {
    Fixed(Values),
    Default(Values),
    /// A value at the start only. The value at a later time can differ.
    Initial,
    /// It has a value that is not known.
    Open,
    /// Whoever performs the behavior supplies the value.
    Input,
    Nothing,
}

#[derive(Default)]
pub(super) struct Equated {
    pub(super) places: Vec<Place>,
    /// Places whose own value only names another place.
    pub(super) follows: Vec<Place>,
    /// Places that are introduced as further names of others.
    derived: Vec<Place>,
    /// Places of which this is one of the values. What another of them has does
    /// not hold here.
    general: Vec<Place>,
    /// The default of the first place gives way to that of the second one,
    /// which redefines it.
    redefined: Vec<(Place, Place)>,
    /// The equations that were followed from a place or are not about it.
    settled: Vec<(Place, Handle)>,
    /// Another equation applies, but not to which feature.
    open: bool,
    /// It is bound to something that the model leaves open, such as a port of a
    /// variant.
    unknown: bool,
    /// Those of them with a path to several values, and where it starts.
    several: Several,
    /// The place that has the value of all of them, if nothing states one.
    origin: Cell<Option<Place>>,
}

impl Equated {
    fn add(&mut self, place: Place) {
        if !self.places.contains(&place) {
            self.places.push(place);
        }
    }
}

impl Evaluator<'_> {
    // The value declared for the feature itself or for any feature that is
    // equated with it. A default applies only if none of them has a value.
    pub(super) fn equated_value(&mut self, holder: Instance, field: Handle) -> Answer<Values> {
        if let Some(target) = self.direct((holder, field))? {
            return self.member(PACKAGE, target);
        }
        let b = self.batch;
        let equated = self.equated(holder, field)?;
        // Only the sides decide whether the value rests on a default, not the checks.
        let before = self.defaults;
        // A feature that two names of an instance share has one value.
        let mut places: Vec<Place> = Vec::new();
        for &(holder, field) in [(holder, field)].iter().chain(&equated.places) {
            let known = |p: &Place| p.1 == field && self.same_object(p.0, holder);
            if !places.iter().any(known) {
                places.push((holder, field));
            }
        }
        if places.len() == 1 && !equated.open {
            let (values, default) = match self.given(holder, field)? {
                Given::Fixed(values) => (values, false),
                Given::Default(values) if self.default_holds(&equated, &values)? => (values, true),
                Given::Default(_) | Given::Initial | Given::Open => {
                    return Ok(vec![Value::Unknown(field)])
                }
                Given::Input | Given::Nothing => return self.valueless(holder, field, &[]),
            };
            let rests = default || self.defaults != before;
            // SysML 7.23.3 and A.4 give lists to usages without a number.
            self.check_number(holder, field, &values, None)?;
            let values = self.named_item((holder, field), values)?;
            let holds = (default || !self.is_said_elsewhere((holder, field), &places, true)?)
                && (default || self.has_room(&places, rests)?)
                && self.agrees_with_collections(&places, &values, default)?;
            self.defaults = before + usize::from(rests);
            return Ok(if holds {
                values
            } else {
                vec![Value::Unknown(field)]
            });
        }
        let mut open = equated.open;
        let mut failure = None;
        let mut cyclic = false;
        let mut fixed: Vec<(Place, Values)> = Vec::new();
        // Sides that a value of the others has to agree with.
        let mut unsettled: Vec<Place> = Vec::new();
        let mut defaults: Vec<(Place, Values)> = Vec::new();
        // Places without a value of their own, except for inputs.
        let mut silent: Vec<Place> = Vec::new();
        let mut input = false;
        let mut rests = false;
        // A product of units is no single value, but its expression is known.
        let mut products: Vec<Values> = Vec::new();
        let known = |values: &Values| !values.iter().any(|v| matches!(v, Value::Unknown(_)));
        for &place in &places {
            if self.repeats(place)? {
                continue;
            }
            if equated.follows.contains(&place) && self.supplied(place.0, place.1).is_none() {
                // Two fixed values for one feature, of which one names another.
                let own = b.parameter_binding(place.1).map_err(binding_error)?;
                if self.other_fixed_value(place.1, own)?.is_some() {
                    failure = Some(Stop::Unsupported);
                }
                continue;
            }
            // A unit is itself, however it is defined.
            if place != (holder, field) && self.declared_unit(place.1)? {
                fixed.push((place, self.member(place.0, place.1)?));
                continue;
            }
            let used = self.defaults;
            match self.given(place.0, place.1) {
                Ok(Given::Fixed(values)) if known(&values) => {
                    rests |= self.defaults != used;
                    fixed.push((place, values));
                }
                // KerML 8.4.4.11. A default comes from what the feature redefines.
                Ok(Given::Default(_)) if self.is_hidden(place)? => (),
                Ok(Given::Default(values)) => defaults.push((place, values)),
                Ok(Given::Fixed(values)) if self.is_product(&values)? => products.push(values),
                Ok(Given::Nothing) => silent.push(place),
                Ok(Given::Input) => input = true,
                Ok(side) => {
                    open = true;
                    if matches!(side, Given::Fixed(_) | Given::Initial) {
                        unsettled.push(place);
                    }
                }
                // A side can be computed from this very feature.
                Err(Stop::Unbounded) => {
                    open = true;
                    unsettled.push(place);
                    cyclic |= place == (holder, field);
                    self.cuts += 1;
                }
                Err(Stop::Unresolved(_) | Stop::Error(Error::Pending)) => open = true,
                Err(Stop::Unsupported) => {
                    open = true;
                    // Two fixed values leave the feature none, whatever the others say.
                    let own = b.parameter_binding(place.1).map_err(binding_error)?;
                    let fixed = own.is_some_and(|edge| !b.flag(edge, Field::IsDefault));
                    if fixed && self.other_fixed_value(place.1, own)?.is_some() {
                        failure = Some(Stop::Unsupported);
                    }
                }
                Err(stop @ Stop::Error(_)) => return Err(stop),
                // A value that cannot exist contradicts every other one.
                Err(stop) => failure = Some(stop),
            }
        }
        if let Some(stop) = failure {
            return Err(stop);
        }
        if cyclic && fixed.is_empty() {
            return Err(Stop::Unbounded);
        }
        if let Some(product) = products.pop() {
            if fixed.is_empty() && products.is_empty() && !open {
                return Ok(product);
            }
            open = true;
        }
        let mut kept = Vec::with_capacity(defaults.len());
        for (place, values) in &defaults {
            if !self.is_replaced(*place, &equated, &defaults)? {
                kept.push((*place, values.clone()));
            }
        }
        defaults = kept;
        open |= defaults.iter().any(|(_, values)| !known(values));
        if fixed.is_empty() && unsettled.is_empty() && (open || !defaults.is_empty()) {
            for &place in &silent {
                if self.is_itself(place, equated.unknown)? {
                    // Whatever else it is bound to can only be the same.
                    defaults.clear();
                    open = false;
                    break;
                }
            }
        }
        // A caller can supply something else than a default.
        let named = silent.iter().all(|place| equated.derived.contains(place));
        open |= input && (named || !defaults.is_empty());
        if fixed.is_empty() && defaults.is_empty() && !open {
            let origin = match equated.origin.get() {
                Some(known) => known,
                None => self.origin(&places, &equated.derived)?,
            };
            equated.origin.set(Some(origin));
            let own = self.actual_place(origin)? == (holder, field);
            let values = if own {
                let values = self.valueless(origin.0, origin.1, &places)?;
                // What it is bound to can say more about it, as a part of a variant does.
                for value in values.iter().filter(|_| equated.unknown) {
                    if let &Value::Object(object) = value {
                        self.objects[object].vague |=
                            self.objects[object].feature == Some(origin.1);
                    }
                }
                values
            } else {
                match self.member(origin.0, origin.1) {
                    Err(Stop::Unbounded) => {
                        self.cuts += 1;
                        return Ok(vec![Value::Unknown(field)]);
                    }
                    values => values?,
                }
            };
            // KerML 8.4.4.6.2. Equal features have the same number of values.
            for &place in &places {
                match self.check_count(place.0, place.1, &values) {
                    Err(Stop::NotEvaluable) => return Ok(vec![Value::Unknown(field)]),
                    checked => checked?,
                }
            }
            if own {
                return Ok(values);
            }
            if self.contradicts_case(&equated.follows, &values)? {
                return Ok(vec![Value::Unknown(field)]);
            }
            // The instance does not always lead back to this name. Data has one name.
            if let [Value::Object(real)] = values[..] {
                let data = match self.objects[real].feature {
                    Some(feature) => b.kind(feature)?.is_a(Kind::AttributeUsage),
                    None => false,
                };
                let step = b.kind(field)?.is_a(Kind::Step);
                if step || !data && self.exact_count(holder, field)? == Some(1) {
                    let name = self.named_as((holder, field), real)?;
                    if !self.other_names(real)?.contains(&name) {
                        return Ok(vec![Value::Object(name)]);
                    }
                }
            }
            return self.distinct(field, values);
        }
        let by_default = fixed.is_empty();
        rests |= by_default;
        let mut things = Vec::new();
        if by_default && !defaults.is_empty() {
            open = open || self.reachable(&equated, &mut things)?;
        }
        let several = fixed.len() > 1;
        let sides = if fixed.is_empty() && !open {
            defaults
        } else {
            fixed
        };
        let Some(values) = self.common(sides)? else {
            self.conflicts += usize::from(several);
            return Ok(vec![Value::Unknown(field)]);
        };
        if !self.confirmed(&equated, &unsettled, &values)?
            || self.contradicts_case(&equated.follows, &values)?
            || by_default && !self.is_tenable(&equated.places, &values, &things)?
            || !by_default && self.is_said_elsewhere((holder, field), &places, true)?
            || !by_default && !self.has_room(&places, rests)?
            || !self.agrees_with_collections(&places, &values, by_default)?
        {
            return Ok(vec![Value::Unknown(field)]);
        }
        self.check_dimension(field, &values)?;
        let own = self.distinct(field, values.clone())?;
        self.check_count(holder, field, &own)?;
        // The other sides can have room for fewer values.
        for &place in &places {
            let side = self.distinct(place.1, values.clone())?;
            match self.check_count(place.0, place.1, &side) {
                Err(Stop::NotEvaluable) => return Ok(vec![Value::Unknown(field)]),
                checked => checked?,
            }
        }
        self.defaults = before + usize::from(rests);
        Ok(own)
    }

    // Whether the default of the place gives way: the feature has a fixed value
    // under another name of the instance, or a default that redefines this one
    // (SysML 7.13.1).
    fn is_replaced(
        &mut self,
        place: Place,
        equated: &Equated,
        defaults: &[(Place, Values)],
    ) -> Answer<bool> {
        let b = self.batch;
        let roles = self.roles(place.1)?;
        for &name in &equated.follows {
            // Two features that redefine the same one are one feature here.
            let same = self.roles(name.1)?.0.iter().any(|h| roles.0.contains(h));
            if self.same_place(name, place)? || same && self.same_object(name.0, place.0) {
                return Ok(true);
            }
        }
        let edge = b.parameter_binding(place.1).map_err(binding_error)?;
        let stated = edge.and_then(|edge| b.owning_related_element(edge));
        for &(name, _) in defaults {
            if equated.redefined.contains(&(place, name)) {
                return Ok(true);
            }
            let other = b.parameter_binding(name.1).map_err(binding_error)?;
            let other = other.and_then(|edge| b.owning_related_element(edge));
            if let (Some(stated), Some(other)) = (stated, other) {
                if other != stated
                    && b.redefines_role(other, stated).map_err(binding_error)?
                    && b.redefines_role(name.1, place.1).map_err(binding_error)?
                    && self.same_place(name, place)?
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    // Whether the feature declares its own value without an expression: a part
    // of its owner, or data or a thing in a package with stated features. To bind
    // another feature to it gives that one a value, so the default of the
    // other one does not apply (KerML 7.4.11).
    fn is_itself(&mut self, (holder, field): Place, unknown: bool) -> Answer<bool> {
        let b = self.batch;
        if self.exact_count(holder, field)? != Some(1) {
            return Ok(false);
        }
        if self.is_thing(field)? {
            let mut names = b.owned_relationships(field, Kind::ReferenceSubsetting);
            if names.next().is_some() || b.is_end(field)? {
                return Ok(false);
            }
            // The model does not keep the word `ref` in a package.
            if b.flag(field, Field::IsComposite) {
                return Ok(true);
            }
            if let Some(owner) = b.owning_type(field)? {
                // A port of a part belongs to it, although it is never composite. What
                // it is bound to can say more about it.
                let owner = b.kind(owner)?;
                return Ok(!unknown
                    && b.kind(field)? == Kind::PortUsage
                    && (owner.is_a(Kind::PartUsage) || owner.is_a(Kind::PartDefinition)));
            }
        }
        for &member in self.features(field)?.iter() {
            if !b.in_language_library(member)?
                && !b.is_generated(member)?
                && (b.structural_owner(member) == Some(field)
                    || b.parameter_binding(member)
                        .map_err(binding_error)?
                        .is_some())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // A name of a constructed instance that inherits the same statement about
    // its feature as the instance itself.
    fn repeats(&mut self, place: Place) -> Answer<bool> {
        let known = self.actual_place(place)?;
        if known == place || known.1 == place.1 {
            return Ok(known != place);
        }
        let binding = |field| self.batch.parameter_binding(field);
        // Several inherited statements are not the same one.
        Ok(match (binding(known.1), binding(place.1)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        })
    }

    pub(super) fn is_equated(&mut self, holder: Instance, field: Handle) -> Answer<bool> {
        let equated = self.equated(holder, field)?;
        let same = |p: &Place| p.1 == field && self.same_object(p.0, holder);
        Ok(equated.open || !equated.places.iter().all(same))
    }

    // Whether something that is written elsewhere can give this feature a value.
    pub(super) fn is_contested(&mut self, place: Place) -> Answer<bool> {
        Ok(self.is_bound(place)? || {
            let equated = self.equated(place.0, place.1)?;
            self.reachable(&equated, &mut Vec::new())?
        })
    }

    /// Whether the feature has the value of another one. What only might be about
    /// it, such as the subject of another performance, does not count.
    pub(super) fn is_bound(&mut self, (holder, field): Place) -> Answer<bool> {
        let equated = self.equated(holder, field)?;
        // A feature whose value only reads this one gives it nothing.
        let given = |p: &Place| {
            !(p.1 == field && self.same_object(p.0, holder))
                && !(equated.follows.contains(p) && self.supplied(p.0, p.1).is_none())
        };
        Ok(equated.open || equated.places.iter().any(given))
    }

    fn given(&mut self, holder: Instance, field: Handle) -> Answer<Given> {
        let (values, build): (_, fn(Values) -> Given) = match self.stated(holder, field)? {
            Given::Fixed(values) => (values, Given::Fixed),
            said @ (Given::Default(_) | Given::Nothing) => {
                match (self.fixed_for_each(holder, field)?, said) {
                    (Some(values), _) => (values, Given::Fixed),
                    (None, Given::Default(values)) => (values, Given::Default),
                    (None, other) => return Ok(other),
                }
            }
            other => return Ok(other),
        };
        let written = values.len();
        let values = self.distinct(field, values)?;
        // The same thing written twice cannot fill two places.
        if values.len() < written {
            match self.check_count(holder, field, &values) {
                Err(Stop::NotEvaluable) => return Ok(Given::Open),
                checked => checked?,
            }
        }
        Ok(build(values))
    }

    fn stated(&mut self, holder: Instance, field: Handle) -> Answer<Given> {
        let b = self.batch;
        if let Some(values) = self.supplied(holder, field) {
            return Ok(Given::Fixed(values));
        }
        let edge = b.parameter_binding(field).map_err(binding_error)?;
        if edge.is_none_or(|e| b.in_language_library(e).unwrap_or(false)) {
            if let Some(result) = self.computed_result(holder, field)? {
                return Ok(Given::Fixed(result));
            }
        }
        let Some(edge) = edge else {
            if let Some(subject) = self.implied_subject(holder, field)? {
                return Ok(Given::Fixed(subject));
            }
            return Ok(match b.scalar_text(field, Field::Direction) {
                Some("in" | "inout") => Given::Input,
                _ => Given::Nothing,
            });
        };
        let default = b.flag(edge, Field::IsDefault);
        if b.flag(edge, Field::IsInitial) {
            // The value at a later time can differ from the initial one,
            // unless the feature is constant.
            let owner = b.structural_owner(b.ends(edge)?.1.ok_or(Stop::Unsupported)?);
            let constant = owner.is_some_and(|feature| b.flag(feature, Field::IsConstant));
            if !constant && default {
                return Ok(Given::Open);
            }
            // The sides of a binding are compared as they are at the start.
            if !constant && !self.checking {
                self.open(field, "has a value that can change later")?;
                return Ok(Given::Initial);
            }
        }
        if default {
            if let Some(subject) = self.implied_subject(holder, field)? {
                return Ok(Given::Fixed(subject));
            }
            if self.is_unbound_subject(holder)? {
                self.open(field, "has only a default, and the subject is not bound")?;
                return Ok(Given::Open);
            }
        }
        if let Some(other) = self.other_fixed_value(field, Some(edge))? {
            self.clash(field, "is fixed again after", other);
            return Err(Stop::Unsupported);
        }
        let expression = b.value_of(edge)?;
        let context = self.scope(holder, expression)?;
        // What the value constructs is one instance, by whatever name it is read.
        let whole = (self.objects[holder].same.unwrap_or(holder), field);
        let values = match self.built.get(&whole) {
            Some(values) => values.clone(),
            None => {
                let values = self.eval(expression, context)?;
                if values.iter().any(|v| matches!(v, Value::Object(_))) {
                    self.built.insert(whole, values.clone());
                }
                values
            }
        };
        self.check_dimension(field, &values)?;
        let values = self.declared_vector(holder, field, values)?;
        if !default && self.contradicts_analysis(holder, field, &values)? {
            return Ok(Given::Open);
        }
        Ok(if default {
            Given::Default(values)
        } else {
            Given::Fixed(values)
        })
    }

    // Like [Batch::other_fixed_value], but what a feature states itself holds
    // even if it also redefines a name that is missing.
    fn other_fixed_value(
        &mut self,
        field: Handle,
        selected: Option<Handle>,
    ) -> Answer<Option<Handle>> {
        let b = self.batch;
        for &role in &self.roles(field)?.0 {
            let edge = b.owned_feature_value(role).map_err(binding_error)?;
            if edge != selected && edge.is_some_and(|e| !b.flag(e, Field::IsDefault)) {
                return Ok(Some(role));
            }
        }
        Ok(None)
    }

    pub(super) fn equated(&mut self, holder: Instance, field: Handle) -> Answer<Rc<Equated>> {
        if let Some(known) = self.equal.get(&(holder, field)) {
            if self.supposed.is_empty() {
                return Ok(Rc::clone(known));
            }
        }
        let cuts = self.cuts;
        // Whether it is the same from each of them.
        let mut mutual = self.supposed.is_empty();
        let mut found = Equated {
            places: vec![(holder, field)],
            ..Equated::default()
        };
        let mut next = 0;
        while let Some(&place) = found.places.get(next) {
            next += 1;
            self.budget.spend(1)?;
            found.add(self.actual_place(place)?);
            for name in self.objects[place.0].named.clone() {
                let feature = self.objects[name].feature.ok_or(Stop::Unsupported)?;
                if let Some(field) = self.same_role(feature, place.1)? {
                    found.redefined.push((place, (name, field)));
                    found.add((name, field));
                }
            }
            mutual &= place.0 == holder && self.roles(place.1)?.0.len() == 1;
            let count = found.places.len();
            self.nested(|e| e.equate(place, &mut found))?;
            mutual &= found.places.len() == count && !found.open;
            for tied in self.nested(|e| e.tied_places(place, holder, &mut found.several))? {
                mutual &= tied.mutual;
                found.settled.push((place, tied.site));
                found.settled.push((tied.place, tied.site));
                if tied.follows {
                    found.follows.push(place);
                }
                if tied.derived {
                    found.derived.push(place);
                }
                found.add(tied.place);
            }
            for other in self.nested(|e| e.individual_places(place))? {
                found.add(other);
            }
            for (other, names_it) in self.supposed_places(place)? {
                let name = if names_it { place } else { other };
                found.follows.push(name);
                found.derived.push(name);
                found.add(other);
            }
            // Two features of one instance that redefine the same feature. Another name
            // often says nothing of its own about it.
            let names = self.other_names(place.0)?;
            for &name in [place.0].iter().chain(names.iter()) {
                if let Some(feature) = self.objects[name].feature {
                    for &field in self.same_features(feature, place.1)?.iter() {
                        let known = found.places.contains(&(name, field));
                        if !known && (name == place.0 || self.says_more((name, field), place)?) {
                            found.add((name, field));
                        }
                    }
                }
            }
            if self.has_features(place.1)? {
                continue;
            }
            for general in self.nested(|e| e.generals(place.0))? {
                let feature = self.objects[general].feature.ok_or(Stop::Unsupported)?;
                for &field in self.same_features(feature, place.1)?.iter() {
                    let nearer = self.batch.redefines_role(place.1, field);
                    if nearer.map_err(binding_error)? {
                        found.redefined.push(((general, field), place));
                    }
                    found.general.push((general, field));
                    found.add((general, field));
                }
            }
        }
        let found = Rc::new(found);
        if mutual && self.cuts == cuts {
            let all = found.places.iter().map(|&place| (place, Rc::clone(&found)));
            self.equal.extend(all);
        }
        Ok(found)
    }

    // Add the features that an equation in an enclosing instance connects
    // with this one.
    fn equate(&mut self, place: Place, found: &mut Equated) -> Answer<()> {
        let b = self.batch;
        let mut path = vec![place.1];
        let mut context = place.0;
        let mut package = None;
        loop {
            let owner = self.objects[context].feature;
            let scope = match (owner, package) {
                (Some(owner), _) => Some(owner),
                (None, Some(inner)) => b.structural_owner(inner),
                (None, None) => b.structural_owner(path[path.len() - 1]),
            };
            let Some(scope) = scope else { return Ok(()) };
            match self.equations(scope)? {
                None => found.open = true,
                Some(equations) => {
                    for equation in equations.iter() {
                        self.budget.spend(1)?;
                        for side in 0..2 {
                            self.connect(equation, side, place, &path, context, found)?;
                        }
                    }
                }
            }
            match owner {
                Some(owner) => {
                    path.push(owner);
                    context = self.objects[context].owner;
                }
                None => package = Some(scope),
            }
        }
    }

    fn connect(
        &mut self,
        equation: &Equation,
        side: usize,
        place: Place,
        path: &[Handle],
        context: Instance,
        found: &mut Equated,
    ) -> Answer<()> {
        let links = &equation.paths[side];
        let Some(&last) = links.last() else {
            return Ok(());
        };
        if !self.fills(place.1, last)? {
            return Ok(());
        }
        let mut named = links.len() == path.len();
        for (&feature, &link) in path.iter().rev().zip(links) {
            named = named && self.fills(feature, link)?;
        }
        let several = match self.place(links, context)? {
            Some(end) if self.same_place(end, place)? => {
                if !self.surely_leads(links, context, place)? {
                    return Ok(());
                }
                false
            }
            // Each of several things has the one value of the other side.
            None if self.leads_among(links, context, place.0)? => true,
            // The end is one of several values, or has none.
            None => {
                found.open |= named;
                return Ok(());
            }
            // Another instance, or the same one under a second name.
            Some(_) => return Ok(()),
        };
        let links = &equation.paths[1 - side];
        let outside = std::mem::take(&mut self.reach);
        let other = self.place(links, context);
        // Whether it is only this search that is open there.
        let returns = self.reach > self.depth;
        self.reach = self.reach.max(outside);
        let others = match other? {
            Some(other) if !several || self.has_one_value(other, false)? => vec![other],
            None if !several && self.has_one_value(place, false)? => {
                self.each_place(links, context)?
            }
            _ => Vec::new(),
        };
        found.open |= others.is_empty();
        found.unknown |= others.is_empty() && !returns;
        for other in others {
            found.settled.push((place, equation.site));
            found.settled.push((other, equation.site));
            let (of, to) = if side == 0 {
                (other, place)
            } else {
                (place, other)
            };
            if equation.redefines && self.overrides(equation, of)? {
                found.redefined.push((of, to));
            }
            let actual = self.actual_place(other)?;
            let mut known = false;
            for &place in &found.places {
                let place = self.actual_place(place)?;
                known |= place.1 == actual.1 && self.same_object(place.0, actual.0);
            }
            if !known {
                found.places.push(other);
            }
        }
        Ok(())
    }

    // The default of the member replaces that of the feature at the end of the
    // chain, unless a later declaration redefines that feature again.
    fn overrides(&mut self, equation: &Equation, end: Place) -> Answer<bool> {
        let [member, chain] = &equation.paths;
        let mut found = self.batch.structural_owner(member[0]);
        for &link in chain {
            let Some(h) = found else { return Ok(false) };
            found = self.member_role(h, link)?;
        }
        Ok(found == Some(end.1))
    }

    fn fills(&self, feature: Handle, role: Handle) -> Answer<bool> {
        let b = self.batch;
        if b.redefines_role(feature, role).map_err(binding_error)? {
            return Ok(true);
        }
        // Parameters also redefine each other by position, and so do the
        // arguments of a constructor.
        match b.owning_type(feature)? {
            Some(owner) => {
                if let Some(target) = b.positional_target(feature)? {
                    if b.redefines_role(target, role).map_err(binding_error)? {
                        return Ok(true);
                    }
                }
                let kind = b.kind(owner)?;
                Ok((kind.is_a(Kind::Behavior) || kind.is_a(Kind::Step))
                    && b.calculation_role(feature, role)?)
            }
            None => Ok(false),
        }
    }

    // The feature at the end of a path. None if the path does not lead to
    // exactly one known instance.
    pub(super) fn place(&mut self, links: &[Handle], context: Instance) -> Answer<Option<Place>> {
        let Some((&last, prefix)) = links.split_last() else {
            return Ok(None);
        };
        if prefix.is_empty() {
            return self.locate(last, context).map(Some);
        }
        let values = self.along(prefix, context);
        let Some(Value::Object(object)) = self.unless_cut(values)?.and_then(one) else {
            return Ok(None);
        };
        // A thing that contains one of its own kind has no last instance. One that
        // only has such a name does: a.n.n that is a. A path from a package
        // names a finite occurrence even if it repeats a feature.
        let real = self.objects[object].same.unwrap_or(object);
        let feature = self.objects[real].feature;
        let mut outer = self.objects[real].owner;
        while let Some(owner) = self.objects[outer].feature {
            if Some(owner) == feature && context != PACKAGE {
                return Ok(None);
            }
            outer = self.objects[outer].owner;
        }
        self.named_member(object, last)
    }

    // The bindings among the members, and the chains that they redefine.
    fn equations(&mut self, scope: Handle) -> Answer<Equations> {
        if let Some(known) = self.equations.get(&scope) {
            return Ok(known.clone());
        }
        let found: Equations = answered(self.declared_equations(scope))?.map(Into::into);
        self.equations.insert(scope, found.clone());
        Ok(found)
    }

    fn declared_equations(&mut self, scope: Handle) -> Answer<Vec<Equation>> {
        let b = self.batch;
        // The library states no equation on the features of a user's model.
        if b.in_language_library(scope)? {
            return Ok(Vec::new());
        }
        // A constructed instance has the equations of its type.
        let scope = match b.constructor_of(scope)? {
            Some(call) => b.instantiated_type(call)?.ok_or(Stop::Unresolved(call))?,
            None => scope,
        };
        let equating = &b.ties()?.equating;
        let members = if b.kind(scope)?.is_a(Kind::Type) {
            let types = closure(scope, |h| b.session.inheritance_generals(h))?;
            let said = types.iter().filter_map(|h| equating.get(h)).flatten();
            let said: HandleSet = said.copied().collect();
            let mut members = self.features(scope)?.to_vec();
            members.retain(|h| said.contains(h));
            members
        } else {
            equating.get(&scope).cloned().unwrap_or_default()
        };
        let mut found = Vec::new();
        for member in members {
            self.budget.spend(1)?;
            if b.in_language_library(member)? {
                continue;
            }
            if b.kind(member)?.is_a(Kind::BindingConnector) {
                if b.is_implied(member)? {
                    continue;
                }
                // A binding that need not exist or has an unresolved end
                // equates nothing. It still counts among what can reach a
                // feature.
                let Ok([left, right]) = <[_; 2]>::try_from(b.bound_paths(member)?) else {
                    continue;
                };
                if !self.exists(member)? {
                    continue;
                }
                found.push(Equation {
                    site: member,
                    paths: [left, right],
                    redefines: false,
                });
                continue;
            }
            for edge in b.owned_relationships(member, Kind::Redefinition) {
                if let Some(target) = b.session.store.get(edge)?.target {
                    let links = known(b.chain_links(target))?.unwrap_or_default();
                    if !links.is_empty() {
                        found.push(Equation {
                            site: edge,
                            paths: [vec![member], links],
                            redefines: true,
                        });
                    }
                }
            }
        }
        Ok(found)
    }
}
