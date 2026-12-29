//! Schema for the tree-to-record bindings. Build one dense
//! dispatch vector per dialect, in the order chosen by the syntax crate.
use super::{Field, Kind};
use std::sync::OnceLock;
pub(super) use sysml_model::Mode;

// Promote the small property lists to static storage. No per-file setup.
macro_rules! items {
    ($($item:expr),* $(,)?) => { const { &[$($item),*] } };
}

mod behavior;
mod expression;
mod kerml;
mod namespace;
mod routes;
mod sysml;

pub(super) use expression::{operator, rewrite, role, suffix, Operator, Role, Suffix};
pub use routes::{reference_route, ReferenceRoute};
pub(super) use routes::{source_end, source_owner, target_end, target_member};

#[derive(Debug, Clone, Copy)]
pub(super) enum Op {
    Create(Kind),
    Fragment(Kind),
    Delegate,
    Caller,
    Unmapped,
    Unconstructible,
    Primary,
    Operator,
    Rewrite,
}
#[derive(Debug, Clone, Copy)]
pub(super) enum ChainEnd {
    Owned,
    Element,
    Target,
}

#[derive(Debug)]
pub(super) struct Step {
    pub child: &'static str,
    pub field: Field,
    pub mode: Mode,
    pub group: &'static [&'static str],
    pub keyword: bool,
    pub datatype: bool,
    pub owns: bool,
    pub name: bool,
}

impl Step {
    const fn when(mut self, group: &'static [&'static str]) -> Self {
        self.group = group;
        self
    }
    const fn keyword(mut self) -> Self {
        self.keyword = true;
        self
    }
    const fn datatype(mut self) -> Self {
        self.datatype = true;
        self
    }
    const fn owns(mut self) -> Self {
        self.owns = true;
        self
    }
    const fn name(mut self) -> Self {
        self.name = true;
        self
    }
}

const fn set(child: &'static str, field: Field) -> Step {
    Step {
        child,
        field,
        mode: Mode::Set,
        group: &[],
        keyword: false,
        datatype: false,
        owns: false,
        name: false,
    }
}
const fn append(child: &'static str, field: Field) -> Step {
    Step {
        mode: Mode::Append,
        ..set(child, field)
    }
}
const fn flag(child: &'static str, field: Field) -> Step {
    Step {
        mode: Mode::Flag,
        ..set(child, field)
    }
}
const fn owned(child: &'static str) -> Step {
    append(child, Field::OwnedRelatedElement)
}
const fn rel(child: &'static str) -> Step {
    append(child, Field::OwnedRelationship)
}

#[derive(Debug)]
pub(super) struct Action {
    pub guard: Option<&'static str>,
    pub field: Field,
    pub value: &'static str,
}
const fn always(field: Field, value: &'static str) -> Action {
    Action {
        guard: None,
        field,
        value,
    }
}
const fn on(child: &'static str, field: Field, value: &'static str) -> Action {
    Action {
        guard: Some(child),
        field,
        value,
    }
}

#[derive(Debug)]
pub(super) struct Xref {
    pub field: Field,
    pub expected: Kind,
}
const fn reference(field: Field, expected: Kind) -> Xref {
    Xref { field, expected }
}

#[derive(Debug)]
pub(super) struct Rule {
    pub op: Op,
    pub zero_width: bool,
    pub steps: &'static [Step],
    pub actions: &'static [Action],
    pub refs: &'static [Xref],
    pub endpoints: &'static [&'static str],
    pub direct_name: bool,
    pub result: bool,
    pub chain: bool,
    pub end: ChainEnd,
    pub chain_writers: &'static [Field],
    pub chain_callers: &'static [&'static str],
}

impl Rule {
    fn steps(mut self, s: &'static [Step]) -> Self {
        self.steps = s;
        self
    }
    fn actions(mut self, a: &'static [Action]) -> Self {
        self.actions = a;
        self
    }
    fn refs(mut self, r: &'static [Xref]) -> Self {
        self.refs = r;
        self
    }
    fn endpoints(mut self, e: &'static [&'static str]) -> Self {
        self.endpoints = e;
        self
    }
    fn direct(mut self) -> Self {
        self.direct_name = true;
        self
    }
    fn empty(mut self) -> Self {
        self.zero_width = true;
        self
    }
    fn result(mut self) -> Self {
        self.result = true;
        self
    }
    fn chain(
        mut self,
        end: ChainEnd,
        writers: &'static [Field],
        callers: &'static [&'static str],
    ) -> Self {
        self.chain = true;
        self.end = end;
        self.chain_writers = writers;
        self.chain_callers = callers;
        self
    }
}

const IDENTIFICATION: &[Step] = items![
    set("NAME", Field::DeclaredShortName)
        .name()
        .when(&["<", ">"]),
    set("NAME", Field::DeclaredName).name()
];
fn special(op: Op) -> Rule {
    Rule {
        op,
        zero_width: false,
        steps: &[],
        actions: &[],
        refs: &[],
        endpoints: &[],
        direct_name: false,
        result: false,
        chain: false,
        end: ChainEnd::Owned,
        chain_writers: &[],
        chain_callers: &[],
    }
}
fn create(k: Kind) -> Rule {
    special(Op::Create(k))
}
fn fragment(k: Kind) -> Rule {
    special(Op::Fragment(k))
}
fn delegate() -> Rule {
    special(Op::Delegate)
}
fn caller() -> Rule {
    special(Op::Caller)
}
fn unmapped() -> Rule {
    special(Op::Unmapped)
}

fn binding(entry: &str, label: &str) -> Option<Rule> {
    namespace::binding(entry, label)
        .or_else(|| expression::binding(entry, label))
        .or_else(|| kerml::binding(entry, label))
        .or_else(|| sysml::binding(entry, label))
        .or_else(|| behavior::binding(entry, label))
}

pub(super) fn lookup(entry: &str, index: usize, label: &str) -> Option<&'static Rule> {
    static SYSML: OnceLock<Vec<Option<Rule>>> = OnceLock::new();
    static KERML: OnceLock<Vec<Option<Rule>>> = OnceLock::new();
    let dialect = match entry {
        "sysml" => &SYSML,
        "kerml" => &KERML,
        _ => return None,
    };
    debug_assert_eq!(sysml_syntax::HAND_LABELS[index], label);
    dialect
        .get_or_init(|| {
            sysml_syntax::HAND_LABELS
                .iter()
                .map(|name| binding(entry, name))
                .collect()
        })
        .get(index)?
        .as_ref()
}
