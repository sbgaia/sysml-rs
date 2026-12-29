use super::{Parsed, Parser};
impl Parser<'_, '_> {
    pub(super) fn k_path(&mut self) -> Parsed {
        self.qualified()?;
        while self.eat(".") {
            self.qualified()?;
        }
        Some(())
    }

    pub(super) fn k_conjugation(&mut self) -> Parsed {
        let part = self.mark();
        self.bump()?;
        let name = self.mark();
        self.k_path()?;
        self.finish(name, "OwnedConjugation")?;
        self.finish(part, "ConjugationPart")
    }

    pub(super) fn k_parts(&mut self, feature: bool) -> Parsed {
        loop {
            let part = self.mark();
            let (kind, owned) = match self.peek() {
                "chains" if feature => ("ChainingPart", ""),
                "inverse" if feature => ("InvertingPart", "OwnedFeatureInverting"),
                "featured" if feature => ("TypeFeaturingPart", "OwnedTypeFeaturing"),
                "disjoint" => ("DisjoiningPart", "OwnedDisjoining"),
                "unions" => ("UnioningPart", "Unioning"),
                "intersects" => ("IntersectingPart", "Intersecting"),
                "differences" => ("DifferencingPart", "Differencing"),
                _ => break,
            };
            self.bump()?;
            match kind {
                "InvertingPart" => self.expect("of")?,
                "TypeFeaturingPart" => self.expect("by")?,
                "DisjoiningPart" => self.expect("from")?,
                _ => (),
            }
            loop {
                let name = self.mark();
                if kind == "TypeFeaturingPart" {
                    self.qualified()?;
                } else {
                    self.k_path()?;
                }
                if owned.is_empty() {
                    break;
                }
                self.finish(name, owned)?;
                if kind == "InvertingPart" || !self.eat(",") {
                    break;
                }
            }
            self.finish(part, kind)?;
            if !matches!(kind, "ChainingPart" | "InvertingPart" | "TypeFeaturingPart") {
                self.finish(part, "TypeRelationshipPart")?;
            }
            if feature {
                self.finish(part, "FeatureRelationshipPart")?;
            }
        }
        Some(())
    }
}

impl Parser<'_, '_> {
    pub(super) fn k_relationship(&mut self) -> Parsed {
        let start = self.mark();
        let prefix = self.peek();
        if matches!(
            prefix,
            "specialization" | "conjugation" | "disjoining" | "inverting"
        ) {
            self.bump()?;
            self.identification()?;
            match (prefix, self.peek()) {
                (
                    "specialization",
                    "subtype" | "subclassifier" | "typing" | "subset" | "redefinition",
                )
                | ("conjugation", "conjugate")
                | ("disjoining", "disjoint")
                | ("inverting", "inverse") => (),
                _ => return None,
            }
        }
        let kind = self.peek();
        self.bump()?;
        let label = match kind {
            "subtype" => "Specialization",
            "subclassifier" => "Subclassification",
            "typing" => "FeatureTyping",
            "subset" => "Subsetting",
            "redefinition" => "Redefinition",
            "conjugate" => "Conjugation",
            "disjoint" => "Disjoining",
            "inverse" => "FeatureInverting",
            "featuring" => "TypeFeaturing",
            _ => return None,
        };
        if kind == "featuring" {
            let name = self.mark();
            self.identification()?;
            if !self.eat("of") {
                self.reset(name);
            }
        }
        let specific = self.mark();
        match kind {
            "subtype" | "subset" | "redefinition" => {
                self.k_path()?;
                self.finish(specific, "SpecificType")?;
            }
            "conjugate" | "disjoint" | "inverse" => self.k_path()?,
            _ => self.qualified()?,
        }
        let operator = self.mark();
        match kind {
            "typing" => {
                if self.eat("typed") {
                    self.expect("by")?;
                } else {
                    self.expect(":")?;
                }
                self.finish(operator, "TYPED_BY")?;
            }
            "subtype" | "subclassifier" => {
                if !self.eat(":>") {
                    self.expect("specializes")?;
                }
            }
            "subset" => {
                if !self.eat(":>") {
                    self.expect("subsets")?;
                }
            }
            "redefinition" => {
                if !self.eat(":>>") {
                    self.expect("redefines")?;
                }
            }
            "conjugate" => {
                if !self.eat("~") {
                    self.expect("conjugates")?;
                }
            }
            "disjoint" => self.expect("from")?,
            "inverse" => self.expect("of")?,
            _ => self.expect("by")?,
        }
        let general = self.mark();
        match kind {
            "subtype" | "subset" | "redefinition" | "typing" => {
                self.k_path()?;
                self.finish(general, "GeneralType")?;
            }
            "conjugate" | "disjoint" | "inverse" => self.k_path()?,
            _ => self.qualified()?,
        }
        self.relationship_body()?;
        self.finish(start, label)
    }
}
