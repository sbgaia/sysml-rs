//! The metaclasses and their ancestry.
mod kinds {
    include!("kinds.rs");
}
pub use kinds::{Kind, KINDS};

struct Meta {
    name: &'static str,
    bits: [u64; 3],
    is_abstract: bool,
}

impl Kind {
    pub fn from_name(name: &str) -> Option<Self> {
        KINDS.iter().copied().find(|x| x.name() == name)
    }
    pub fn name(self) -> &'static str {
        kinds::META[self as usize].name
    }
    pub fn is_abstract(self) -> bool {
        kinds::META[self as usize].is_abstract
    }
    pub fn is_a(self, ancestor: Self) -> bool {
        let n = ancestor as usize;
        kinds::META[self as usize].bits[n / 64] & (1 << (n % 64)) != 0
    }

    pub fn comparable(self, other: Self) -> bool {
        self.is_a(other) || other.is_a(self)
    }

    /// The kind of feature whose name this usage can take through a
    /// reference. A variant can take the name of the reference itself.
    pub fn naming_target(self, holder: Kind) -> Option<Kind> {
        use Kind::*;
        if self.is_a(ExhibitStateUsage) {
            Some(StateUsage)
        } else if self.is_a(IncludeUseCaseUsage) {
            Some(UseCaseUsage)
        } else if self.is_a(PerformActionUsage) {
            Some(ActionUsage)
        } else if self.is_a(RenderingUsage) && holder.is_a(ViewRenderingMembership) {
            Some(RenderingUsage)
        } else if self.is_a(ConstraintUsage) && holder.is_a(RequirementConstraintMembership) {
            Some(Feature)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts() {
        assert!(KINDS.iter().all(|k| k.is_a(Kind::Element) && k.is_a(*k)));
        let concrete = KINDS.iter().filter(|k| !k.is_abstract()).count();
        assert_eq!((KINDS.len(), concrete), (175, 167));
    }
}
