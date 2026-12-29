//! Scope-aware transaction scheduling. A worker owns the profile.
//! Only owned data crosses threads. Dropped tickets and leases cancel their work.
use super::*;
use futures_channel::oneshot::{self, Receiver, Sender};
use indexed::Action;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    ReadOnly,
    ReadWrite,
    VersionChange,
}
struct Spec {
    scope: Batch,
    partition: String,
    db: String,
    stores: Vec<String>,
    mode: Mode,
    connection: bool,
}
impl Spec {
    fn conflicts(&self, b: &Self) -> bool {
        if self.partition != b.partition || self.db != b.db {
            return false;
        }
        if self.mode == Mode::VersionChange || b.mode == Mode::VersionChange {
            return true;
        }
        !self.connection
            && !b.connection
            && (self.mode != Mode::ReadOnly || b.mode != Mode::ReadOnly)
            && self.stores.iter().any(|s| b.stores.contains(s))
    }
}
struct Waiting {
    id: u64,
    spec: Spec,
    ready: Sender<Result<()>>,
    blocked: Option<Sender<()>>,
    change: Option<Sender<()>>,
}
struct Active {
    spec: Spec,
    dbs: Map<indexed::Db>,
    log: Vec<Action>,
    size: usize,
    count: usize,
    change: Option<Sender<()>>,
}
impl Active {
    fn open(s: &Storage, spec: Spec, change: Option<Sender<()>>) -> Result<Self> {
        let mut dbs = s.snapshot(&spec.partition, &spec.db)?;
        if spec.connection {
            if !dbs.contains_key(&spec.db) {
                return Err(Error::Missing);
            }
            dbs.clear();
        } else if spec.mode != Mode::VersionChange {
            indexed::run(
                &mut dbs,
                spec.db.clone(),
                Action::Transaction {
                    stores: spec.stores.clone(),
                    read_only: true,
                    requests: vec![],
                },
            )?;
        }
        Ok(Self {
            spec,
            dbs,
            log: vec![],
            size: 0,
            count: 0,
            change,
        })
    }
    fn execute_checked(&mut self, a: Action, recover: bool) -> Result<Value> {
        if !recover || a.scope().is_some_and(|(_, w)| !w) {
            return self.execute(a);
        }
        let backup = encode(&self.dbs)?;
        let result = self.execute(a);
        if result.is_err() {
            self.dbs = serde_json::from_slice(&backup).map_err(backend)?
        }
        result
    }
    fn execute(&mut self, a: Action) -> Result<Value> {
        if self.spec.connection {
            return Err(Error::State);
        }
        if matches!(a, Action::Abort) {
            return Err(Error::Abort);
        }
        self.count += 1;
        self.size += encode(&a)?.len();
        if self.count > 512 || self.size > 32 * MIB {
            return Err(Error::Quota);
        }
        if self.spec.mode != Mode::VersionChange {
            let (target, write) = a.scope().ok_or(Error::State)?;
            if !self.spec.stores.iter().any(|s| s == target) {
                return Err(Error::Missing);
            }
            if write && self.spec.mode == Mode::ReadOnly {
                return Err(Error::ReadOnly);
            }
        } else if matches!(a, Action::Transaction { .. }) {
            return Err(Error::State);
        }
        let out = indexed::run(&mut self.dbs, self.spec.db.clone(), a.clone())?;
        if encode(&out)?.len() > 32 * MIB {
            return Err(Error::Quota);
        }
        if a.scope().is_some_and(|(_, write)| write)
            || matches!(a, Action::Upgrade { .. } | Action::DeleteDb)
        {
            self.log.push(a)
        }
        Ok(out)
    }
    fn commit(mut self, s: &mut Storage) -> Result<()> {
        // Replay only writes against the latest partition, preserving disjoint updates.
        if !self.log.is_empty() {
            for action in self.log {
                self.spec.scope.ops.push(Op::Db {
                    name: self.spec.db.clone(),
                    action,
                })
            }
            s.apply(self.spec.scope)?;
        }
        Ok(())
    }
}
enum Msg {
    Start(Waiting),
    Request(u64, Action, bool, Sender<Result<Value>>),
    End(u64, bool, Option<Sender<Result<()>>>),
    Apply(Batch, Sender<Result<Reply>>),
    Stop(Sender<Result<Box<Storage>>>),
}
#[derive(Clone)]
pub struct Scheduler {
    tx: mpsc::Sender<Msg>,
    counter: Arc<AtomicU64>,
}
struct Lease {
    tx: mpsc::Sender<Msg>,
    id: u64,
    live: bool,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if self.live {
            let _ = self.tx.send(Msg::End(self.id, false, None));
        }
    }
}
pub struct Ticket {
    lease: Lease,
    ready: Receiver<Result<()>>,
    blocked: Receiver<()>,
    change: Receiver<()>,
}
pub struct Transaction {
    lease: Lease,
    change: Receiver<()>,
}
impl Ticket {
    pub async fn blocked(&mut self) -> Result<()> {
        (&mut self.blocked).await.map_err(|_| Error::State)
    }
    pub async fn wait(self) -> Result<Transaction> {
        self.ready.await.map_err(|_| Error::State)??;
        Ok(Transaction {
            lease: self.lease,
            change: self.change,
        })
    }
}
impl Transaction {
    pub async fn version_change(&mut self) -> Result<()> {
        (&mut self.change).await.map_err(|_| Error::State)
    }
    pub async fn request(&mut self, a: Action) -> Result<Value> {
        self.submit(a, false).await
    }
    /// Roll back only this operation. The event host then decides whether to abort.
    pub async fn request_with_savepoint(&mut self, a: Action) -> Result<Value> {
        self.submit(a, true).await
    }
    async fn submit(&mut self, a: Action, recover: bool) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.lease
            .tx
            .send(Msg::Request(self.lease.id, a, recover, tx))
            .map_err(|_| Error::State)?;
        rx.await.map_err(|_| Error::State)?
    }
    async fn finish(mut self, commit: bool) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.lease
            .tx
            .send(Msg::End(self.lease.id, commit, Some(tx)))
            .map_err(|_| Error::State)?;
        self.lease.live = false;
        rx.await.map_err(|_| Error::State)?
    }
    pub async fn commit(self) -> Result<()> {
        self.finish(true).await
    }
    pub async fn abort(self) -> Result<()> {
        self.finish(false).await
    }
}
impl Scheduler {
    pub fn new(storage: Storage) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("waypoint-indexeddb".into())
            .spawn(move || worker(storage, rx))
            .map_err(backend)?;
        Ok(Self {
            tx,
            counter: Arc::new(AtomicU64::new(1)),
        })
    }
    pub fn begin(&self, scope: Batch, db: &str, stores: &[&str], mode: Mode) -> Result<Ticket> {
        self.enqueue(scope, db, stores, mode, false)
    }
    pub fn connect(&self, scope: Batch, db: &str) -> Result<Ticket> {
        self.enqueue(scope, db, &[], Mode::ReadOnly, true)
    }
    fn enqueue(
        &self,
        scope: Batch,
        db: &str,
        stores: &[&str],
        mode: Mode,
        connection: bool,
    ) -> Result<Ticket> {
        if !scope.ops.is_empty()
            || (!connection && mode != Mode::VersionChange && stores.is_empty())
        {
            return Err(Error::Data);
        }
        if stores.len() > 1024
            || db.len() > 16384
            || stores.iter().any(|s| s.len() > 16384)
            || encode(&scope)?.len() > 65536
        {
            return Err(Error::Quota);
        }
        let spec = Spec {
            partition: Context::new(&scope, now())?.key,
            scope,
            db: db.into(),
            stores: stores.iter().map(|s| s.to_string()).collect(),
            mode,
            connection,
        };
        let id = self.counter.fetch_add(1, Ordering::Relaxed);
        let (tx, ready) = oneshot::channel();
        let (b, blocked) = oneshot::channel();
        let (c, change) = oneshot::channel();
        self.tx
            .send(Msg::Start(Waiting {
                id,
                spec,
                ready: tx,
                blocked: Some(b),
                change: connection.then_some(c),
            }))
            .map_err(|_| Error::State)?;
        Ok(Ticket {
            lease: Lease {
                tx: self.tx.clone(),
                id,
                live: true,
            },
            ready,
            blocked,
            change,
        })
    }
    /// Route other profile operations through the same worker while JS holds leases.
    pub async fn apply(&self, b: Batch) -> Result<Reply> {
        if b.ops.iter().any(|op| matches!(op, Op::Db { .. })) {
            return Err(Error::State);
        }
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::Apply(b, tx)).map_err(|_| Error::State)?;
        rx.await.map_err(|_| Error::State)?
    }
    pub async fn shutdown(&self) -> Result<Box<Storage>> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(Msg::Stop(tx)).map_err(|_| Error::State)?;
        rx.await.map_err(|_| Error::State)?
    }
}
fn worker(mut s: Storage, rx: mpsc::Receiver<Msg>) {
    let mut active = BTreeMap::<u64, Active>::new();
    let mut pending = VecDeque::<Waiting>::new();
    for msg in rx {
        match msg {
            Msg::Start(w) => {
                if active.len() + pending.len() >= 256 {
                    let _ = w.ready.send(Err(Error::Quota));
                } else {
                    pending.push_back(w)
                }
            }
            Msg::Request(id, a, recover, reply) => {
                let res = active
                    .get_mut(&id)
                    .ok_or(Error::State)
                    .and_then(|tx| tx.execute_checked(a, recover));
                let failed = res.is_err();
                if reply.send(res).is_err() || (failed && !recover) {
                    active.remove(&id);
                }
            }
            Msg::End(id, commit, reply) => {
                pending.retain(|w| w.id != id);
                let res = active
                    .remove(&id)
                    .ok_or(Error::State)
                    .and_then(|tx| if commit { tx.commit(&mut s) } else { Ok(()) });
                if let Some(reply) = reply {
                    let _ = reply.send(res);
                }
            }
            Msg::Apply(b, reply) => {
                let _ = reply.send(s.apply(b));
            }
            Msg::Stop(tx) => {
                if pending.is_empty() && active.is_empty() {
                    let _ = tx.send(Ok(Box::new(s)));
                    return;
                }
                let _ = tx.send(Err(Error::State));
            }
        }
        // Also honor earlier pending scopes so a stream of readers cannot starve a writer.
        let mut deferred = VecDeque::<Waiting>::new();
        while let Some(mut w) = pending.pop_front() {
            if w.ready.is_canceled() {
                continue;
            }
            let mut blocked = deferred.iter().any(|prev| prev.spec.conflicts(&w.spec));
            for a in active.values_mut().filter(|a| a.spec.conflicts(&w.spec)) {
                blocked = true;
                if w.spec.mode == Mode::VersionChange
                    && let Some(tx) = a.change.take()
                {
                    let _ = tx.send(());
                }
            }
            if blocked {
                if let Some(tx) = w.blocked.take() {
                    let _ = tx.send(());
                }
                deferred.push_back(w);
            } else {
                match Active::open(&s, w.spec, w.change) {
                    Ok(a) => {
                        if w.ready.send(Ok(())).is_ok() {
                            active.insert(w.id, a);
                        }
                    }
                    Err(e) => {
                        let _ = w.ready.send(Err(e));
                    }
                }
            }
        }
        pending = deferred;
        s.scheduled(active.values().map(|a| a.spec.partition.clone()));
    }
}
