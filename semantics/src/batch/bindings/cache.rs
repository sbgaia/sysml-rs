//! Persist the reusable part of completion in installation order. Snapshot
//! contexts name their variable. Generated features exist only after installation.
use super::{Action, Anchors, Binding, Bindings, Context, Endpoint, Inferred, Snapshot};
use crate::batch::{
    codec::{Reader, Writer},
    inferred::TriggerReceiver,
    shared::LibraryRows,
};

impl Writer {
    pub(in crate::batch) fn plan(&mut self, (rows, bindings): &(LibraryRows, Bindings)) {
        self.pairs(&rows.featurings);
        self.vec(&rows.dependents, |w, list| w.handles(list));
        self.vec(&rows.direct, |w, row| {
            w.handle(row.owner);
            w.kind(row.kind);
            w.handle(row.source);
            w.handle(row.target);
        });
        self.vec(&rows.triggers, |w, t| {
            w.handle(t.owner);
            w.handle(t.call);
            w.handle(t.receiver);
            w.handle(t.role);
        });
        self.pairs(&rows.roles);
        self.pairs(&rows.defaults);

        let anchors = bindings.anchors;
        self.optional_handle(anchors.self_links);
        for position in anchors.positions {
            self.optional_handle(position);
        }
        self.optional_handle(anchors.participant);
        self.optional_handle(anchors.things);
        self.optional_handle(anchors.that);
        self.optional_handle(anchors.start.map(|[_, start]| start));
        self.optional_handle(bindings.default);
        self.vec(&bindings.snapshots, |w, s| {
            w.handle(s.variable);
            w.handle(s.owner);
            w.handle(s.redefined);
            w.string(&s.name);
        });
        self.vec(&bindings.actions, |w, (owner, action)| {
            w.handle(*owner);
            match action {
                Action::Binding(binding) => {
                    w.u8(0);
                    w.endpoint(binding.source);
                    w.handle(binding.target);
                    w.vec(&binding.contexts, |w, c| w.context(*c));
                    w.bool(binding.initial);
                }
                Action::Featuring { variable, before } => {
                    w.u8(1);
                    w.handle(*variable);
                    w.optional_handle(*before);
                }
            }
        });
    }

    fn endpoint(&mut self, source: Endpoint) {
        match source {
            Endpoint::Existing(h) => {
                self.u8(0);
                self.handle(h);
            }
            Endpoint::Value([first, second]) => {
                self.u8(1);
                self.handle(first);
                self.handle(second);
            }
            Endpoint::Subject {
                outer,
                that,
                domain,
            } => {
                self.u8(2);
                self.handle(outer);
                self.handle(that);
                self.context(domain);
            }
        }
    }

    fn context(&mut self, context: Context) {
        match context {
            Context::Direct(h) => {
                self.u8(0);
                self.handle(h);
            }
            Context::Snapshot(variable) => {
                self.u8(1);
                self.handle(variable);
            }
        }
    }
}

impl Reader<'_> {
    pub(in crate::batch) fn plan(&mut self) -> Option<(LibraryRows, Bindings)> {
        let rows = LibraryRows {
            featurings: self.pairs()?,
            dependents: self.vec(Self::handles)?,
            direct: self.vec(|r| {
                Some(Inferred {
                    owner: r.handle()?,
                    kind: r.kind()?,
                    source: r.handle()?,
                    target: r.handle()?,
                })
            })?,
            triggers: self.vec(|r| {
                Some(TriggerReceiver {
                    owner: r.handle()?,
                    call: r.handle()?,
                    receiver: r.handle()?,
                    role: r.handle()?,
                })
            })?,
            roles: self.pairs()?,
            defaults: self.pairs()?,
        };
        let anchors = self.anchors()?;
        let default = self.optional_handle()?;
        let snapshots = self.vec(|r| {
            Some(Snapshot {
                variable: r.handle()?,
                owner: r.handle()?,
                redefined: r.handle()?,
                name: r.string()?,
            })
        })?;
        // Snapshot plans follow the original slot scan, one per variable.
        if snapshots.is_empty()
            || !snapshots.is_sorted_by(|a, b| a.variable.slot() < b.variable.slot())
        {
            return None;
        }
        let actions = self.vec(|r| {
            let owner = r.handle()?;
            let action = match r.u8()? {
                0 => Action::Binding(Binding {
                    source: r.endpoint()?,
                    target: r.handle()?,
                    contexts: r.vec(Self::context)?,
                    initial: r.bool()?,
                }),
                1 => Action::Featuring {
                    variable: r.handle()?,
                    before: r.optional_handle()?,
                },
                _ => return None,
            };
            if matches!(&action, Action::Binding(b) if b.initial && anchors.start.is_none()) {
                return None;
            }
            if action.needs_snapshot(|v| {
                snapshots
                    .binary_search_by_key(&v.slot(), |s| s.variable.slot())
                    .is_err()
            }) {
                return None;
            }
            Some((owner, action))
        })?;
        Some((
            rows,
            Bindings {
                anchors,
                default,
                snapshots,
                actions,
            },
        ))
    }

    fn anchors(&mut self) -> Option<Anchors> {
        let self_links = self.optional_handle()?;
        let positions = [self.optional_handle()?, self.optional_handle()?];
        let participant = self.optional_handle()?;
        let things = self.optional_handle()?;
        let that = self.optional_handle()?;
        let start = match self.optional_handle()? {
            Some(start) => Some([that?, start]),
            None => None,
        };
        Some(Anchors {
            self_links,
            positions,
            participant,
            things,
            that,
            start,
        })
    }

    fn endpoint(&mut self) -> Option<Endpoint> {
        Some(match self.u8()? {
            0 => Endpoint::Existing(self.handle()?),
            1 => Endpoint::Value([self.handle()?, self.handle()?]),
            2 => Endpoint::Subject {
                outer: self.handle()?,
                that: self.handle()?,
                domain: self.context()?,
            },
            _ => return None,
        })
    }

    fn context(&mut self) -> Option<Context> {
        Some(match self.u8()? {
            0 => Context::Direct(self.handle()?),
            1 => Context::Snapshot(self.handle()?),
            _ => return None,
        })
    }
}

#[test]
fn cached_actions_retain_order_and_use_the_restored_store() {
    use crate::{Kind, Store};

    let mut store = Store::new().unwrap();
    let owner = store.create(Kind::Class, "C".into()).unwrap();
    let variable = store.create(Kind::Feature, "v".into()).unwrap();
    let target = store.create(Kind::Feature, "t".into()).unwrap();
    let binding = |source| {
        (
            variable,
            Action::Binding(Binding {
                source,
                target,
                contexts: vec![Context::Direct(owner), Context::Snapshot(variable)],
                initial: false,
            }),
        )
    };
    let bindings = Bindings {
        anchors: Anchors {
            self_links: None,
            positions: [Some(variable), Some(target)],
            participant: None,
            things: None,
            that: Some(target),
            start: Some([target, variable]),
        },
        default: None,
        snapshots: vec![Snapshot {
            variable,
            owner,
            redefined: target,
            name: "C_snapshots".into(),
        }],
        actions: vec![
            binding(Endpoint::Existing(variable)),
            (
                variable,
                Action::Featuring {
                    variable,
                    before: Some(target),
                },
            ),
            binding(Endpoint::Value([variable, target])),
            binding(Endpoint::Subject {
                outer: variable,
                that: target,
                domain: Context::Snapshot(variable),
            }),
        ],
    };
    let mut plan = (LibraryRows::default(), bindings);
    let mut writer = Writer::default();
    writer.store(&store);
    let offset = writer.bytes.len();
    writer.plan(&plan);

    let mut reader = Reader::new(&writer.bytes);
    let restored = reader.store().unwrap();
    let decoded = reader.plan().unwrap();
    assert!(reader.done());
    assert_ne!(variable, decoded.1.snapshots[0].variable);
    let mut inputs = Vec::new();
    decoded.1.add_inputs(&mut inputs);
    for (owner, input) in inputs {
        restored.get(owner).unwrap();
        restored.get(input).unwrap();
    }
    let mut encoded = Writer::default();
    encoded.plan(&decoded);
    assert_eq!(encoded.bytes, writer.bytes[offset..]);

    plan.1.snapshots[0].variable = target;
    writer.bytes.truncate(offset);
    writer.plan(&plan);
    let mut reader = Reader::new(&writer.bytes);
    let _store = reader.store().unwrap();
    assert!(reader.plan().is_none());
}
