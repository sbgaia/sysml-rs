//! Reuse a pristine bound snapshot if a single model source changed only in
//! white space, notes, literal values or the text of comments. The semantics
//! crate compares both parses and replaces every span of that source. Set
//! SYSML_TRY_TRACE to see which kind of edit was reused, or why none was.
use super::*;

fn trace(message: std::fmt::Arguments<'_>) {
    if env::var_os("SYSML_TRY_TRACE").is_some() {
        // Unlike eprintln, do not panic if stderr cannot be written.
        let _ = writeln!(io::stderr(), "literal patch {message}");
    }
}

fn skip<T>(reason: &str) -> Option<T> {
    trace(format_args!("skipped: {reason}"));
    None
}

impl ModelCache {
    pub(crate) fn load_literal(
        &mut self,
        files: &[Source],
        bytes: &[Vec<u8>],
        workers: usize,
    ) -> Option<(Batch, Vec<usize>)> {
        if env::var_os("SYSML_DISABLE_LITERAL_PATCH").is_some() {
            return skip("disabled by the environment");
        }
        let Some(snapshot) = self.archive() else {
            return skip("no source archive for this set of files");
        };
        let prefix = files.partition_point(|s| s.role == SourceRole::Library);
        let Some((mut records, _, prior)) = archive::records(&snapshot, files.len() - prefix)
        else {
            return skip("no matching source archive");
        };
        let mut changed = None;
        for (i, (record, text)) in records.iter().zip(&bytes[prefix..]).enumerate() {
            let hash: Hash = Sha256::digest(text).into();
            let (encoded, previous) = record.split_last_chunk::<32>()?;
            if previous != &hash {
                if changed.is_some() {
                    return skip("more than one model source changed");
                }
                changed = Some((i, encoded, hash));
            }
        }
        let Some((i, encoded, hash)) = changed else {
            return skip("no model source changed");
        };
        let index = prefix + i;
        let Some(old) = PreparedSource::decode_cache(files[index].clone(), encoded) else {
            return skip("the archived source cannot be decoded");
        };
        let new = parse(&files[index], &bytes[index]);
        // Avoid restoring a graph for ordinary name and structure edits, or
        // for new values if the archive says that a filter could read them.
        if let Err(reason) = old.literal_edit(&new, prior.filtered) {
            return skip(reason);
        }

        // The authenticated archive includes the exact key of its bound graph.
        // Concurrent replacement of either snapshot can only cause a miss.
        let current = std::mem::replace(&mut self.bound.user.key, prior.key);
        let previous = self.load(workers);
        self.bound.user.key = current;
        let Some((mut batch, mut counts)) = previous else {
            return skip("no bound snapshot has the archived key");
        };
        // The files of a live library are not among these sources.
        let document = index + self.live_files();
        let edit = match batch.try_literal_patch(document, &old, &new) {
            Ok(edit) => edit,
            Err(reason) => return skip(reason),
        };
        counts[document] = new.record().outcome.as_ref().ok()?.dropped_references;
        records[i] = new.encode_cache()?;
        records[i].extend_from_slice(&hash);
        if self.store(&batch, &counts).is_ok() {
            // A patch keeps every element, so the filter flag still holds.
            let patched = archive::Prior {
                key: current,
                ..prior
            };
            archive::store_records(&snapshot, records, Some(batch.resolution_hints()), patched);
        }
        trace(format_args!("applied to document {document}"));
        trace(format_args!("reused document {document}: {edit}"));
        Some((batch, counts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_edit_requires_one_change_and_matching_bound_snapshot() {
        verify_edit(false);
        verify_edit(true);
    }

    #[test]
    fn archived_filter_flag_refuses_values_but_allows_layout() {
        let dir = env::temp_dir().join(format!("sysml-literal-filter-{}", std::process::id()));
        let files = ["a.sysml", "b.sysml"].map(|name| Source {
            path: dir.join(name),
            role: SourceRole::Model,
            entry: "sysml",
        });
        let inputs = |a: &str, b: &str| vec![a.as_bytes().to_vec(), b.as_bytes().to_vec()];
        let open = |data: &[Vec<u8>]| ModelCache::at(&dir, &files, data).unwrap();
        let publish = |data: &[Vec<u8>]| {
            let cache = open(data);
            let model = Batch::bind_prepared(cache.prepared(&files, data, 1), 1).unwrap();
            cache.store(&model, &[0, 0]).unwrap();
        };
        let edit = |data: &[Vec<u8>]| open(data).load_literal(&files, data, 1).is_some();
        let one = "package B { attribute x = 1; }";
        let two = "package B { attribute x = 2; }";
        let spaced = "package B {\n  attribute x = 1;\n}";

        // The key of the archive does not depend on the text of the models.
        let filter = "package A { filter true; }";
        let snapshot = open(&inputs(filter, one)).archive().unwrap();
        let archived = || archive::records(&snapshot, files.len());
        publish(&inputs(filter, one));
        assert!(archived().unwrap().2.filtered);
        assert!(!edit(&inputs(filter, two)));
        assert!(edit(&inputs(filter, spaced)));
        assert!(archived().unwrap().2.filtered);
        assert!(!edit(&inputs(filter, two)));

        let plain = "package A;";
        publish(&inputs(plain, two));
        assert!(!archived().unwrap().2.filtered);
        assert!(edit(&inputs(plain, one)));
        let (mut records, hints, prior) = archived().unwrap();
        assert!(!prior.filtered);

        // The check of this graph would pass, so only the flag can refuse.
        let filtered = archive::Prior {
            filtered: true,
            ..prior
        };
        archive::store_records(&snapshot, records.clone(), hints, filtered);
        assert!(!edit(&inputs(plain, two)));
        assert!(edit(&inputs(plain, spaced)));

        // An archive from before the flag is a miss that can be replaced.
        records.push(prior.key.to_vec());
        snapshot.write_groups(&records, &[]).unwrap();
        assert!(archived().is_none());
        assert!(!edit(&inputs(plain, two)));
        publish(&inputs(plain, one));
        assert!(edit(&inputs(plain, two)));
        fs::remove_dir_all(&dir).unwrap();
    }

    fn verify_edit(grouped: bool) {
        let dir = env::temp_dir().join(format!("sysml-literal-{}", std::process::id()));
        let mut files = ["a.sysml", "b.sysml"]
            .map(|name| Source {
                path: dir.join(name),
                role: SourceRole::Model,
                entry: "sysml",
            })
            .to_vec();
        let mut bytes = vec![
            b"package A;".to_vec(),
            b"package B { attribute x = 1; }".to_vec(),
        ];
        if grouped {
            files.insert(
                0,
                Source {
                    path: dir.join("lib.sysml"),
                    role: SourceRole::Library,
                    entry: "sysml",
                },
            );
            bytes.insert(0, b"package Kit;".to_vec());
        }
        let prefix = usize::from(grouped);
        let counts = vec![0; files.len()];
        let open = |data: &[Vec<u8>]| ModelCache::at(&dir, &files, data).unwrap();
        let initial = open(&bytes);
        let original = if grouped {
            let library = Library::bind_prepared(vec![parse(&files[0], &bytes[0])], 1).unwrap();
            initial
                .library_cache()
                .unwrap()
                .store(&library, &[0])
                .unwrap();
            library
                .into_model(initial.prepared(&files[1..], &bytes[1..], 1), 1)
                .unwrap()
        } else {
            Batch::bind_prepared(initial.prepared(&files, &bytes, 1), 1).unwrap()
        };
        initial.store(&original, &counts).unwrap();

        // Each edit starts from the snapshot that the one before it stored.
        for text in [
            "package B { attribute x = 2; }",
            "// note\npackage B {\n  attribute x = 2;\n}\n",
            "// other\npackage B {\n  attribute x = 2;\n}\n",
            "package B { attribute x = 1234; }",
        ] {
            bytes[prefix + 1] = text.as_bytes().to_vec();
            let mut next = open(&bytes);
            assert!(next.load(1).is_none());
            let (patched, dropped) = next.load_literal(&files, &bytes, 1).unwrap();
            assert_eq!(dropped, counts);
            let clean = Batch::bind_prepared(
                files.iter().zip(&bytes).map(|(f, b)| parse(f, b)).collect(),
                1,
            )
            .unwrap();
            assert_eq!(patched.encode_cache(), clean.encode_cache());
            assert_eq!(next.load(1).unwrap().0.encode_cache(), clean.encode_cache());
        }

        bytes[prefix + 1] = b"package B { attribute y = 2; }".to_vec();
        assert!(open(&bytes).load_literal(&files, &bytes, 1).is_none());
        bytes[prefix + 1] = b"package B { attribute x = 3; }".to_vec();
        bytes[prefix] = b"package C;".to_vec();
        assert!(open(&bytes).load_literal(&files, &bytes, 1).is_none());

        // Publish the older bound graph without replacing the source archive.
        initial.store(&original, &counts).unwrap();
        bytes[prefix] = b"package A;".to_vec();
        assert!(open(&bytes).load_literal(&files, &bytes, 1).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
