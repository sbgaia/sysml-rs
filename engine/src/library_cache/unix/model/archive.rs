//! One authenticated archive per ordered input set. Library contents enter
//! the outer key. Model contents enter the individual record keys, so a
//! model edit can reuse its siblings without trusting the project directory.
use super::*;

const SOURCES: Format = Format {
    magic: b"SYSMLEX1",
    suffix: ".sources",
    temp: ".sysml-sources.tmp",
    ..MODEL
};
const SOURCES_DIGEST: Format = Format {
    magic: b"SYSMLED1",
    suffix: ".sources.digest",
    temp: ".sysml-sources-digest.tmp",
    ..MODEL
};

pub(super) struct Pending {
    snapshot: Snapshot,
    key: Hash,
    records: Vec<Vec<u8>>,
    hints: Option<Vec<u8>>,
    #[cfg(test)]
    pub(super) reused: usize,
}

impl Pending {
    pub(super) fn store(self, model: &Batch) {
        let prior = Prior {
            key: self.key,
            filtered: model.has_package_filters(),
        };
        let hints = Some(model.resolution_hints());
        store_records(&self.snapshot, self.records, hints, prior);
    }
}

/// The bound snapshot produced from the archived records.
#[derive(Clone, Copy, Default)]
pub(super) struct Prior {
    pub(super) key: Hash,
    /// Whether a package filter anywhere in the graph could read a value.
    pub(super) filtered: bool,
}

type Records = (Vec<Vec<u8>>, Option<Vec<u8>>, Prior);

// Each prepared source ends in its text hash. The optional resolution hints
// precede a row with the exact key of the bound snapshot and its filter flag.
// An archive without the flag has a shorter last row and is a miss. Keep the
// magic, because a file with another one could never be replaced.
pub(super) fn records(snapshot: &Snapshot, count: usize) -> Option<Records> {
    records_with(snapshot, count, 1)
}

fn records_with(snapshot: &Snapshot, count: usize, workers: usize) -> Option<Records> {
    ModelInput::timed_lookup(
        ["source_archive_read_hit", "source_archive_read_miss"],
        || read_records(snapshot, count, workers),
    )
}

fn read_records(snapshot: &Snapshot, count: usize, workers: usize) -> Option<Records> {
    let mut groups = snapshot.read_groups(&snapshot.read()?, workers)?;
    let last = groups.pop()?;
    let Some((&key, &[flag @ (0 | 1)])) = last.split_first_chunk::<32>() else {
        return None;
    };
    let prior = Prior {
        key,
        filtered: flag == 1,
    };
    let hints = if groups.len() > count {
        groups.pop()
    } else {
        None
    };
    if groups.len() != count || groups.iter().any(|row| row.len() < 32) {
        return None;
    }
    Some((groups, hints, prior))
}

pub(super) fn store_records(
    snapshot: &Snapshot,
    mut records: Vec<Vec<u8>>,
    hints: Option<Vec<u8>>,
    prior: Prior,
) {
    let mut last = prior.key.to_vec();
    last.push(u8::from(prior.filtered));
    let size: usize = records.iter().map(Vec::len).sum();
    let remaining = MAX_PAYLOAD.saturating_sub(size + last.len());
    if let Some(hints) = hints.filter(|data| !data.is_empty() && data.len() <= remaining) {
        records.push(hints);
    }
    records.push(last);
    let _ = snapshot.write_groups(&records, &[]);
}

impl ModelCache {
    pub(super) fn archive(&self) -> Option<Snapshot> {
        let key = self.archive_key?;
        let user = &self.bound.user;
        Some(Snapshot {
            user: Cache {
                format: SOURCES,
                name: user.name.replace(MODEL.suffix, SOURCES.suffix),
                dir: user.dir.try_clone().ok()?,
                count: 0,
                key,
                inputs: None,
            },
            project: self
                .bound
                .project
                .as_ref()
                .map(File::try_clone)
                .transpose()
                .ok()?,
            digest_format: SOURCES_DIGEST,
        })
    }

    /// Parse the same ordered sources used for this key, optionally omitting
    /// the library prefix when a library snapshot was already found.
    pub fn prepared(
        &self,
        files: &[Source],
        bytes: &[Vec<u8>],
        workers: usize,
    ) -> Vec<PreparedSource> {
        let Some(snapshot) = self.archive() else {
            return ModelInput::timed("source_parse", || {
                sources::collect(
                    files.iter().zip(bytes).collect(),
                    workers,
                    || (),
                    |(), (file, text)| parse(file, text),
                )
            });
        };
        let prefix = files.partition_point(|s| s.role == SourceRole::Library);
        let (records, hints, _) =
            records_with(&snapshot, files.len() - prefix, workers).unwrap_or_default();
        let hashes: Vec<Hash> = ModelInput::timed("source_archive_hash", || {
            bytes[prefix..]
                .iter()
                .map(|b| Sha256::digest(b).into())
                .collect()
        });
        // Workers mix both kinds of source, so only their joint wall time is
        // meaningful. Without an archive to reuse, all of it is parsing.
        let prepared = ModelInput::timed("source_decode_or_parse", || {
            sources::collect(
                files.iter().zip(bytes).enumerate().collect(),
                workers,
                || (),
                |(), (index, (source, text))| {
                    if let Some(record) = index
                        .checked_sub(prefix)
                        .and_then(|i| records.get(i)?.strip_suffix(&hashes[i]))
                    {
                        if let Some(parsed) = PreparedSource::decode_cache(source.clone(), record) {
                            return (parsed, true);
                        }
                    }
                    (parse(source, text), false)
                },
            )
        });
        let packed = ModelInput::timed("source_archive_pack", || {
            pack(records, &hashes, &prepared[prefix..])
        });
        if let Some(records) = packed {
            if let Ok(mut slot) = self.pending.lock() {
                *slot = Some(Pending {
                    snapshot,
                    key: self.bound.user.key,
                    records,
                    hints,
                    #[cfg(test)]
                    reused: prepared.iter().filter(|(_, reused)| *reused).count(),
                });
            }
        }
        prepared.into_iter().map(|(record, _)| record).collect()
    }

    /// Take the prior graph's resolution hints for validation during rebinding.
    pub fn previous(&self) -> Option<Vec<u8>> {
        self.pending.lock().ok()?.as_mut()?.hints.take()
    }
}

// Reuse the original bytes of decoded rows. Only changed files need encoding.
fn pack(
    mut records: Vec<Vec<u8>>,
    hashes: &[Hash],
    rows: &[(PreparedSource, bool)],
) -> Option<Vec<Vec<u8>>> {
    records.resize_with(rows.len(), Vec::new);
    let mut remaining = MAX_PAYLOAD;
    for ((record, hash), (prepared, reused)) in records.iter_mut().zip(hashes).zip(rows) {
        if !reused {
            *record = prepared.encode_cache()?;
            record.extend_from_slice(hash);
        }
        remaining = remaining.checked_sub(record.len())?;
    }
    Some(records)
}
