//! Collection operations use the same receiver and redefinition rules as
//! explicit feature chains. Read the fields on the evaluator's work stack.
use super::{
    chains::Path, operators, Answer, Batch, Budget, Handle, Literal, Sequence, Step, Stop,
    TransientFeature,
};

impl Batch {
    fn collection_type(&self, source: &[Literal], name: &str) -> Answer<bool> {
        let [value @ (Literal::Element(_) | Literal::Transient(_) | Literal::Target(_))] = source
        else {
            return Ok(false);
        };
        self.classified_as(value, &["Collections", name])
    }

    // Model-level evaluation retains the result feature. Calculations
    // wrap the same declaration together with caller-supplied values.
    fn constructed_type(&self, value: &Literal) -> Answer<Option<Handle>> {
        let result = match value {
            Literal::Element(h) => *h,
            Literal::Transient(t) => match t.as_ref() {
                TransientFeature::Constructed { result, .. } => *result,
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        match self.constructor_of(result)? {
            Some(call) => Ok(self.instantiated_type(call)?),
            None => Ok(None),
        }
    }

    // Only compatible collection values compare structurally. Otherwise
    // retain normal literal equality, including identity for occurrences.
    fn comparison_fields(&self, a: &Literal, b: &Literal) -> Answer<Option<(Fields, bool)>> {
        let has = |v, name| self.collection_type(std::slice::from_ref(v), name);
        let layout = if has(a, "Collection")? && has(b, "Collection")? {
            let ordered = has(a, "OrderedCollection")?;
            let array = has(a, "Array")?;
            if ordered != has(b, "OrderedCollection")?
                || array != has(b, "Array")?
                || has(a, "UniqueCollection")? != has(b, "UniqueCollection")?
                || has(a, "Map")? != has(b, "Map")?
            {
                return Ok(None);
            }
            (
                if array {
                    Fields::Array
                } else {
                    Fields::Elements
                },
                ordered,
            )
        } else if has(a, "KeyValuePair")? && has(b, "KeyValuePair")? {
            (Fields::Pair, true)
        } else {
            return Ok(None);
        };
        if let (Some(x), Some(y)) = (self.constructed_type(a)?, self.constructed_type(b)?) {
            if x != y && !self.specializes(x, y)? && !self.specializes(y, x)? {
                return Ok(None);
            }
        }
        Ok(Some(layout))
    }

    pub(super) fn schedule_binary<'a>(
        &self,
        call: Handle,
        op: &'a str,
        left: Sequence,
        right: Sequence,
        work: &mut Vec<Step<'a>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        if op != "#" {
            return Box::new(Comparison {
                call,
                negate: op.starts_with('!'),
                frames: vec![Frame::new(left, right, true)],
                fields: Fields::Elements,
            })
            .advance(self, work, budget);
        }
        if !self.collection_type(&left, "OrderedCollection")? {
            work.push(Step::Values(Some(operators::binary(
                call, op, left, right, budget,
            )?)));
            return Ok(());
        }
        let elements = self
            .standard_target(&["Collections", "Collection", "elements"])?
            .ok_or(Stop::Unsupported)?;
        if self.collection_type(&left, "Array")? {
            let dimensions = self
                .standard_target(&["Collections", "Array", "dimensions"])?
                .ok_or(Stop::Unsupported)?;
            work.push(Step::ArrayIndex(call));
            work.push(Step::Chain(Path::new([dimensions])));
            work.push(Step::Values(Some(left.clone())));
        } else {
            work.push(Step::Elements(call, op));
        }
        work.push(Step::Values(Some(right)));
        work.push(Step::Chain(Path::new([elements])));
        work.push(Step::Values(Some(left)));
        Ok(())
    }
}

// KerML 9.3.3.2.1. The empty tuple indexes a rank-zero array.
// Keep invalid tuples symbolic and out-of-bounds indices empty.
pub(super) fn array_index(
    call: Handle,
    mut elements: Sequence,
    indexes: Sequence,
    dimensions: Sequence,
) -> Sequence {
    let invalid = || vec![Literal::Element(call)];
    if indexes.len() != dimensions.len() || !valid_shape(&dimensions, elements.len()) {
        return invalid();
    }
    let mut outside = false;
    let mut offset = 0;
    for (index, size) in indexes.iter().zip(&dimensions) {
        let Literal::Integer(n) = size else {
            return invalid();
        };
        match index {
            Literal::Integer(i) if *i > 0 && i <= n => {
                // All partial products fit because the full shape was checked.
                offset = offset * (*n as usize) + (*i as usize - 1);
            }
            Literal::Integer(i) if *i > *n => outside = true,
            Literal::BigInteger(i) if i.sign() == num_bigint::Sign::Plus => outside = true,
            _ => return invalid(),
        }
    }
    if outside {
        Vec::new()
    } else {
        vec![elements.swap_remove(offset)]
    }
}

// KerML 9.3.3.2.1 sizeConstraint, including the empty product of one.
fn valid_shape(dimensions: &[Literal], count: usize) -> bool {
    dimensions
        .iter()
        .try_fold(1usize, |size, value| match value {
            Literal::Integer(n) if *n > 0 => size.checked_mul(usize::try_from(*n).ok()?),
            _ => None,
        })
        == Some(count)
}

// Reading self builds its chain anew each time.
fn is_same(a: &Literal, b: &Literal) -> bool {
    let (Literal::Transient(x), Literal::Transient(y)) = (a, b) else {
        return a == b;
    };
    match (x.as_ref(), y.as_ref()) {
        (TransientFeature::EmptyTarget, TransientFeature::EmptyTarget) => true,
        (TransientFeature::Chain(x), TransientFeature::Chain(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| is_same(x, y))
        }
        (x, y) => x == y,
    }
}

// A sequence is ordered. Within a collection, ordering and uniqueness
// come from the collection datatype (KerML 9.3.3.2). Consume one match
// at a time so a bag cannot reuse a duplicate from the other operand.
struct Frame {
    left: Sequence,
    right: Sequence,
    ordered: bool,
    candidate: usize,
}

impl Frame {
    fn new(left: Sequence, right: Sequence, ordered: bool) -> Self {
        Self {
            left,
            right,
            ordered,
            candidate: 0,
        }
    }

    fn accept(&mut self, equal: bool) {
        if equal {
            self.left.pop();
            self.right.swap_remove(self.candidate);
            self.candidate = 0;
        } else if self.ordered {
            self.candidate = self.right.len();
        } else {
            self.candidate += 1;
        }
    }
}

#[derive(Clone, Copy)]
enum Fields {
    Elements,
    Array,
    Pair,
}

pub(super) struct Comparison {
    call: Handle,
    negate: bool,
    frames: Vec<Frame>,
    fields: Fields,
}

impl Comparison {
    // Read both receivers through the normal chain machinery. A new
    // comparison frame waits for its elements and optional dimensions.
    pub(super) fn resume(
        mut self: Box<Self>,
        batch: &Batch,
        work: &mut Vec<Step<'_>>,
        values: &mut Vec<Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let mut pop = || values.pop().flatten().ok_or(Stop::Unsupported);
        let frame = self.frames.last_mut().ok_or(Stop::Unsupported)?;
        frame.right = pop()?;
        frame.left = pop()?;
        let compatible = match self.fields {
            Fields::Elements => true,
            Fields::Array => {
                let right = pop()?;
                let left = pop()?;
                if !valid_shape(&left, frame.left.len()) || !valid_shape(&right, frame.right.len())
                {
                    values.push(Some(vec![Literal::Element(self.call)]));
                    return Ok(());
                }
                left == right
            }
            Fields::Pair => {
                // Both key and val are ordered sequences. Preserve their
                // boundary even when either is empty (9.3.3.2.4).
                let right_key = pop()?;
                let left_key = pop()?;
                let same = left_key.len() == right_key.len();
                frame.left.extend(left_key);
                frame.right.extend(right_key);
                same
            }
        };
        if !compatible {
            self.frames.pop();
            self.frames
                .last_mut()
                .ok_or(Stop::Unsupported)?
                .accept(false);
        }
        self.advance(batch, work, budget)
    }

    fn advance(
        mut self: Box<Self>,
        batch: &Batch,
        work: &mut Vec<Step<'_>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        loop {
            budget.spend(1)?;
            let frame = self.frames.last_mut().ok_or(Stop::Unsupported)?;
            if frame.left.len() != frame.right.len() || frame.candidate == frame.right.len() {
                let equal = frame.left.is_empty() && frame.right.is_empty();
                self.frames.pop();
                if let Some(parent) = self.frames.last_mut() {
                    parent.accept(equal);
                    continue;
                }
                work.push(Step::Values(Some(vec![Literal::Boolean(
                    equal != self.negate,
                )])));
                return Ok(());
            }
            if frame.ordered {
                frame.candidate = frame.right.len() - 1;
            }
            let a = frame.left.last().ok_or(Stop::Unsupported)?;
            let b = &frame.right[frame.candidate];
            let Some((fields_to_read, ordered)) = batch.comparison_fields(a, b)? else {
                if !frame.ordered {
                    // A long scalar can be considered repeatedly in a bag.
                    for value in [a, b] {
                        match value {
                            Literal::String(s) => budget.spend(s.len())?,
                            Literal::BigInteger(n) => budget.spend(n.bits() as usize)?,
                            _ => {}
                        }
                    }
                }
                frame.accept(operators::equal(a, b));
                continue;
            };
            let (a, b) = (a.clone(), b.clone());
            // A constructor result can read itself again after the field
            // read has completed. Detect cycles only on the current path.
            budget.spend(self.frames.len())?;
            if self.frames.iter().rev().skip(1).any(|parent| {
                parent.left.last().is_some_and(|left| is_same(left, &a))
                    && (parent.right.get(parent.candidate)).is_some_and(|right| is_same(right, &b))
            }) {
                return Err(Stop::Unbounded);
            }
            self.fields = fields_to_read;
            self.frames
                .push(Frame::new(Vec::new(), Vec::new(), ordered));
            work.push(Step::Compare(self));
            let mut fields = |path: &[&str]| -> Answer<()> {
                let field = batch.standard_target(path)?.ok_or(Stop::Unsupported)?;
                for receiver in [&b, &a] {
                    work.push(Step::Chain(Path::new([field])));
                    work.push(Step::Values(Some(vec![receiver.clone()])));
                }
                Ok(())
            };
            match fields_to_read {
                Fields::Pair => {
                    fields(&["Collections", "KeyValuePair", "val"])?;
                    fields(&["Collections", "KeyValuePair", "key"])?;
                }
                Fields::Elements | Fields::Array => {
                    fields(&["Collections", "Collection", "elements"])?;
                    if matches!(fields_to_read, Fields::Array) {
                        fields(&["Collections", "Array", "dimensions"])?;
                    }
                }
            }
            return Ok(());
        }
    }
}
