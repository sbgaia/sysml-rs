//! Share the decoded path among the references of one document that have the
//! same spelling. Each reference keeps its own text and position.
use super::{Site, SitePath};
use crate::builder::Reference;
use crate::Result;
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::io::{self, Write};
use std::sync::Arc;

// 256 KiB. Further spellings replace earlier ones.
const MAX_ENTRIES: usize = 1 << 15;

/// The site that last had a spelling with this hash. The text there decides,
/// so no spelling is stored twice.
#[derive(Clone, Copy)]
struct Entry {
    tag: u32,
    site: u32,
}

const EMPTY: Entry = Entry {
    tag: 0,
    site: u32::MAX,
};

/// Each spelling has a single possible entry. Colliding spellings are decoded
/// again, which costs time but cannot change a path.
pub(super) struct Paths {
    entries: Vec<Entry>,
    counts: Counts,
}

impl Paths {
    /// For the given number of references.
    pub(super) fn new(references: usize) -> Self {
        let size = references.min(MAX_ENTRIES).next_power_of_two();
        Self {
            entries: vec![EMPTY; size],
            counts: Counts::default(),
        }
    }

    /// The path of the reference that becomes the next site. All sites since
    /// the first call must still have their original text and path.
    pub(super) fn get(&mut self, sites: &[Site], reference: &Reference) -> Result<Arc<SitePath>> {
        self.counts.references += 1;
        let mut hasher = DefaultHasher::new();
        hasher.write(reference.text.as_bytes());
        let hash = hasher.finish();
        let tag = (hash >> 32) as u32;
        let slot = hash as usize & (self.entries.len() - 1);
        let entry = &mut self.entries[slot];
        if entry.tag == tag {
            let known = sites.get(entry.site as usize);
            let known = known.filter(|site| site.text == reference.text);
            // Near the offset limit, decode again for the exact error.
            if let Some(site) = known.filter(|_| reference.offsets_fit()) {
                self.counts.shared += 1;
                return Ok(Arc::clone(&site.path));
            }
        }
        let path = Arc::new(reference.path()?.into());
        if let Ok(site) = u32::try_from(sites.len()) {
            *entry = Entry { tag, site };
        }
        Ok(path)
    }

    pub(super) fn counts(&self) -> Counts {
        self.counts
    }
}

/// How many references were mounted and how many of them shared a path.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Counts {
    references: usize,
    shared: usize,
}

impl Counts {
    pub(super) fn add(&mut self, other: Self) {
        self.references += other.references;
        self.shared += other.shared;
    }

    /// Print one line for all the documents if SYSML_TRY_PROFILE is 1.
    pub(super) fn report(self) {
        if std::env::var_os("SYSML_TRY_PROFILE").is_some_and(|value| value == "1") {
            let _ = writeln!(
                io::stderr(),
                "mounted references: {}, decoded paths: {}, shared paths: {}",
                self.references,
                self.references - self.shared,
                self.shared
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::Batch;
    use crate::builder::{Id, SourceSpan};
    use crate::sources::{PreparedSource, SourceRole};
    use crate::Error;

    fn at(start: u32, text: &str) -> Reference {
        let end = start.saturating_add(text.len() as u32);
        reference(SourceSpan { start, end }, text)
    }

    fn reference(span: SourceSpan, text: &str) -> Reference {
        Reference {
            owner: Id(0),
            field: crate::builder::Field::Type,
            expected: crate::Kind::Type,
            span,
            text: text.into(),
        }
    }

    // Mount like Batch does, with everything but the spelling from one site.
    fn mount(references: &[Reference]) -> Result<(Vec<Site>, Counts)> {
        let model = Batch::parse("a.kerml", "class A; feature f : A;").unwrap();
        let template = &model.references()[0];
        let mut paths = Paths::new(references.len());
        let mut sites = Vec::new();
        for r in references {
            let path = paths.get(&sites, r)?;
            sites.push(Site {
                text: r.text.clone(),
                span: r.span,
                path,
                ..template.clone()
            });
        }
        Ok((sites, paths.counts()))
    }

    #[test]
    fn equal_spellings_share_a_path_and_keep_their_positions() {
        let (sites, counts) = mount(&[at(0, "A::'b c'"), at(40, "A::'b c'")]).unwrap();
        assert!(Arc::ptr_eq(&sites[0].path, &sites[1].path));
        assert_eq!(sites[1].path.parts, ["A", "b c"]);
        assert_eq!(sites[1].text, "A::'b c'");
        assert_eq!((sites[0].span.start, sites[1].span.start), (0, 40));
        let expected = Counts {
            references: 2,
            shared: 1,
        };
        assert_eq!(counts, expected);
    }

    #[test]
    fn only_the_raw_spelling_is_a_key() {
        let texts = ["A", "'A'", "$::A", "'$'::A", "A::B", "A :: B", "'A::B'"];
        let references: Vec<_> = texts.iter().map(|text| at(0, text)).collect();
        let (sites, counts) = mount(&references).unwrap();
        assert_eq!(counts.shared, 0);
        for (site, r) in sites.iter().zip(&references) {
            let path = r.path().unwrap();
            assert_eq!(site.path.global, path.global, "{}", r.text);
            assert_eq!(site.path.parts, path.parts, "{}", r.text);
        }
        assert!(sites[2].path.global && !sites[3].path.global);
    }

    #[test]
    fn one_entry_for_all_spellings_still_gives_each_its_path() {
        let model = Batch::parse("a.kerml", "class A; feature f : A;").unwrap();
        let mut sites = model.references().to_vec();
        sites.truncate(1);
        let mut paths = Paths::new(0);
        for text in ["B", "C", "C", "B", "B::C", "B"] {
            let path = paths.get(&sites, &at(0, text)).unwrap();
            assert_eq!(path.parts.join("::"), text);
            let mut site = sites[0].clone();
            (site.text, site.path) = (text.into(), path);
            sites.push(site);
        }
        assert_eq!(paths.counts().shared, 1);
    }

    #[test]
    fn a_shared_spelling_still_checks_its_own_offsets() {
        let last = u32::MAX - 1;
        assert!(mount(&[at(0, "A"), at(last, "A")]).is_ok());
        assert_eq!(mount(&[at(last, "AB")]).err(), Some(Error::Limit));
        let repeated = mount(&[at(0, "AB"), at(last, "AB")]);
        assert_eq!(repeated.err(), Some(Error::Limit));
        // Only the names need offsets, not the space after them.
        let (sites, counts) = mount(&[at(0, "A  "), at(last, "A  ")]).unwrap();
        assert_eq!(sites[1].path.parts, ["A"]);
        assert_eq!(counts.shared, 0);
        let absent = || reference(SourceSpan::ABSENT, "AB");
        assert_eq!(mount(&[absent(), absent()]).unwrap().1.shared, 1);
    }

    #[test]
    fn invalid_spellings_report_the_position_of_each_reference() {
        for text in ["A::", "A B", "", "::A", "A::''"] {
            let alone = at(30, text).path().unwrap_err();
            assert!(matches!(alone, Error::Syntax(_, at) if at >= 30));
            let after = mount(&[at(0, "A"), at(30, text), at(60, text)]);
            assert_eq!(after.err(), Some(alone), "{text}");
        }
    }

    #[test]
    fn documents_share_within_themselves_and_edits_stay_local() {
        let text = |name: &str| {
            format!("package {name} {{ class A; class B; feature f : A; feature g : A; }}")
        };
        let files = ["P", "Q"].map(|name| {
            let file = format!("{name}.kerml");
            PreparedSource::parse(file, SourceRole::Model, text(name).as_bytes()).unwrap()
        });
        let mut model = Batch::from_prepared(files.into()).unwrap();
        let named = |model: &Batch, text: &str| -> Vec<usize> {
            let sites = model.references().iter().enumerate();
            sites
                .filter(|(_, site)| site.text == text)
                .map(|(i, _)| i)
                .collect()
        };
        let [a, b, c, d] = named(&model, "A")[..] else {
            panic!("expected four references");
        };
        let shared = |i: usize, j: usize| {
            let sites = model.references();
            Arc::ptr_eq(&sites[i].path, &sites[j].path)
        };
        assert!(shared(a, b) && shared(c, d) && !shared(b, c));

        let edit = model.references()[a].retarget("B");
        model.edit_model(&[edit]).unwrap();
        model.bind().unwrap();
        let sites = model.references();
        assert_eq!(sites[a].path.parts, ["B"]);
        assert_eq!(sites[b].path.parts, ["A"]);
        assert_eq!(sites[a].target, model.find("P::B").unwrap());
        assert_eq!(sites[b].target, model.find("P::A").unwrap());
    }
}
