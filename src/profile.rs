use super::*;
use std::path::Path;
use vault::{COOKIES, Vault};
type Sessions = BTreeMap<(u64, String), Pairs>;
fn session_size(s: &Sessions) -> usize {
    s.iter()
        .map(|((_, k), v)| k.len() + bytes(v) + 48 * v.len() + 32)
        .sum()
}
#[derive(Debug, Serialize)]
pub struct Inventory {
    pub private: bool,
    pub bytes: usize,
    pub partitions: Map<usize>,
    pub cookies: usize,
    pub session_bytes: usize,
}
/// One owner per profile. Serialize calls through a trusted host broker.
pub struct Storage {
    vault: Vault,
    handles: files::Handles,
    limits: Limits,
    sessions: Sessions,
    jar: cookies::Jar,
}
impl Storage {
    /// Persistent files always require a secret. Use a fresh password for each profile.
    pub fn open(path: impl AsRef<Path>, password: &[u8]) -> Result<Self> {
        Self::start(Vault::open(path.as_ref(), password, false)?)
    }
    pub fn migrate_v1(
        source: impl AsRef<Path>,
        target: impl AsRef<Path>,
        password: &[u8],
    ) -> Result<()> {
        Vault::migrate(source.as_ref(), target.as_ref(), password)
    }
    pub fn private() -> Result<Self> {
        Self::start(Vault::private()?)
    }
    fn start(vault: Vault) -> Result<Self> {
        let raw = vault.read(COOKIES)?;
        let jar = if raw.is_empty() {
            vec![]
        } else {
            serde_json::from_slice(&raw).map_err(backend)?
        };
        Ok(Self {
            vault,
            limits: Limits::default(),
            handles: files::Handles::default(),
            sessions: Sessions::new(),
            jar,
        })
    }
    pub(super) fn scheduled(&mut self, active: impl Iterator<Item = String>) {
        self.handles.scheduled = active.collect();
    }
    pub(super) fn snapshot(&self, key: &str, name: &str) -> Result<Map<indexed::Db>> {
        let raw = self.vault.read(key)?;
        if raw.is_empty() {
            return Ok(Map::new());
        }
        let mut b: Bucket = serde_json::from_slice(&raw).map_err(backend)?;
        b.databases.retain(|n, _| n == name);
        Ok(b.databases)
    }
    // Only the trusted permission broker can read or change this map.
    pub(super) fn permission(
        &mut self,
        k: &str,
        id: &str,
        edit: Option<Option<external::Saved>>,
    ) -> Result<Option<external::Saved>> {
        if self.vault.private {
            return Err(Error::Security);
        }
        let raw = self.vault.read(k)?;
        let mut bucket: Bucket = if raw.is_empty() {
            Bucket::default()
        } else {
            serde_json::from_slice(&raw).map_err(backend)?
        };
        let old = bucket.permissions.get(id).cloned();
        if let Some(value) = edit {
            match value {
                Some(x) => {
                    if bucket.permissions.len() >= 256 {
                        return Err(Error::Quota);
                    }
                    bucket.permissions.insert(id.into(), x);
                }
                None => {
                    bucket.permissions.remove(id);
                }
            }
            let bytes = if bucket.empty() && !self.vault.pinned(k) {
                vec![]
            } else {
                encode(&bucket)?
            };
            if bytes.len() > self.limits.partition && bytes.len() > raw.len() {
                return Err(Error::Quota);
            }
            self.save(vec![(k.into(), bytes)], &self.jar.clone(), Some(k), None)?;
        }
        Ok(old)
    }
    pub fn saved_permissions(&self, scope: &Batch) -> Result<Vec<external::Summary>> {
        let k = external::identity(scope, true)?;
        if self.vault.private {
            return Err(Error::Security);
        }
        let raw = self.vault.read(&k)?;
        if raw.is_empty() {
            return Ok(vec![]);
        }
        let bucket: Bucket = serde_json::from_slice(&raw).map_err(backend)?;
        Ok(bucket
            .permissions
            .into_iter()
            .map(|(id, p)| p.summary(id))
            .collect())
    }
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits
    }
    pub fn inventory(&self) -> Inventory {
        let mut partitions = self.vault.sizes();
        let bytes = partitions.values().sum();
        partitions.remove(COOKIES);
        Inventory {
            private: self.vault.private,
            bytes,
            partitions,
            cookies: self.jar.iter().filter(|x| x.live(now())).count(),
            session_bytes: session_size(&self.sessions),
        }
    }
    pub fn close_tab(&mut self, id: u64) {
        self.handles.close_tab(id);
        self.sessions.retain(|(tab, _), _| *tab != id)
    }
    pub fn clone_tab(&mut self, source: u64, target: u64) -> Result<()> {
        if source == target || self.sessions.keys().any(|(t, _)| *t == target) {
            return Err(Error::State);
        }
        let extra: Sessions = self
            .sessions
            .iter()
            .filter(|((tab, _), _)| *tab == source)
            .map(|((_, k), v)| ((target, k.clone()), v.clone()))
            .collect();
        if session_size(&extra) + session_size(&self.sessions) > self.limits.sessions {
            return Err(Error::Quota);
        }
        self.sessions.extend(extra);
        Ok(())
    }
    /// Clear a schemeful top-level site, or the entire profile. Also clear
    /// matching cookie domains, including partitioned cookies for that site.
    pub fn clear(&mut self, top: Option<&str>) -> Result<()> {
        let target = top.map(url).transpose()?.map(|u| site(&u));
        let prefix = target.as_ref().map(|s| format!("origin {s} "));
        let select = |k: &str| prefix.as_ref().is_none_or(|p| k.starts_with(p));
        let mut jar = self.jar.clone();
        jar.retain(|x| target.as_ref().is_some_and(|t| !x.belongs(t)));
        let rows = self
            .vault
            .keys()
            .filter(|k| k.as_str() != COOKIES && select(k))
            .map(|k| (k.clone(), vec![]))
            .collect();
        self.save(rows, &jar, None, None)?;
        self.handles.clear(select);
        self.sessions.retain(|(_, k), _| !select(k));
        self.jar = jar;
        Ok(())
    }
    fn save(
        &mut self,
        mut rows: Vec<(String, Vec<u8>)>,
        jar: &cookies::Jar,
        active: Option<&str>,
        pin: Option<bool>,
    ) -> Result<Vec<String>> {
        let data = cookies::durable(jar)?;
        if data != cookies::durable(&self.jar)? {
            rows.push((COOKIES.into(), data))
        }
        self.vault
            .save(rows, active, pin, self.limits.profile, &self.handles)
    }
    pub fn apply(&mut self, batch: Batch) -> Result<Reply> {
        self.apply_at(batch, now())
    }
    /// Explicit Unix clock for deterministic host tests.
    pub fn apply_at(&mut self, batch: Batch, at: u64) -> Result<Reply> {
        if batch.ops.len() > 512
            || batch.url.len() > 16384
            || batch.top.as_ref().is_some_and(|s| s.len() > 16384)
            || encode(&batch)?.len() > 32 * MIB
        {
            return Err(Error::Quota);
        }
        let c = Context::new(&batch, at)?;
        let orig = self.vault.read(&c.key)?;
        let mut pin = None;
        let mut handles = self.handles.clone();
        let mut b = if orig.is_empty() {
            Bucket::default()
        } else {
            serde_json::from_slice(&orig).map_err(backend)?
        };
        let sk = (batch.tab, c.key.clone());
        let mut session = self.sessions.get(&sk).cloned().unwrap_or_default();
        let mut jar = self.jar.clone();
        jar.retain(|x| x.live(at));
        let mut changes = vec![];
        let mut results = vec![];
        let mut output = 0;
        let mut writes_http = false;
        for op in batch.ops {
            use Op::*;
            let value = match op {
                Local { action } => {
                    web(&mut b.local, false, action, &mut changes, self.limits.web)?
                }
                Session { action } => {
                    web(&mut session, true, action, &mut changes, self.limits.web)?
                }
                CookieSet { line, script } => json!(cookies::set(&mut jar, &c, &line, script)),
                Cookies {
                    script,
                    navigation,
                    cross_site,
                } => json!(cookies::header(&jar, &c, script, navigation, cross_site)),
                Db { name, action } => indexed::run(&mut b.databases, name, action)?,
                Databases => json!(
                    b.databases
                        .iter()
                        .map(|(n, d)| json!({"name":n,"version":d.version}))
                        .collect::<Vec<_>>()
                ),
                Cache { action } => cache::run(&mut b.caches, &c, action)?,
                Http { action } => {
                    writes_http |= matches!(
                        &action,
                        cache::Http::Store { .. }
                            | cache::Http::StoreTimed { .. }
                            | cache::Http::Account { .. }
                            | cache::Http::Revalidate { .. }
                    );
                    cache::http_run(&mut b.http, &c, action)?
                }
                File { action } => {
                    c.secure()?;
                    let v = b.file(&c, batch.tab, &mut handles, action)?;
                    if b.files.values().map(String::len).sum::<usize>() > self.limits.partition {
                        return Err(Error::Quota);
                    }
                    v
                }
                Worker { action } => {
                    c.secure()?;
                    b.worker(&c, action)?
                }
                Persist { enabled } => {
                    c.secure()?;
                    pin = Some(enabled && !self.vault.private);
                    json!(pin)
                }
                Persisted => json!(pin.unwrap_or_else(|| self.vault.pinned(&c.key))),
                Estimate => {
                    json!({"origin":c.page.origin().ascii_serialization(),"site":c.top,"private":self.vault.private,"usage":if b.empty(){0}else{encode(&b)?.len()},"quota":self.limits.partition,"local":bytes(&b.local),"session":bytes(&session)})
                }
            };
            output += encode(&value)?.len();
            if output > 40 * MIB {
                return Err(Error::Quota);
            }
            results.push(value);
        }
        let mut new = if b.empty() && !pin.unwrap_or_else(|| self.vault.pinned(&c.key)) {
            vec![]
        } else {
            encode(&b)?
        };
        if !writes_http && !b.http.is_empty() && new.len() > orig.len() {
            let used = self.vault.sizes().values().sum::<usize>();
            let pressure = (used + new.len() - orig.len())
                .saturating_sub(self.limits.profile)
                .max(new.len().saturating_sub(self.limits.partition));
            if pressure > 0 {
                cache::reclaim(&mut b.http, c.now, pressure)?;
                new = encode(&b)?;
            }
        }
        if new.len() > self.limits.partition && new.len() > orig.len() {
            return Err(Error::Quota);
        }
        if new != *orig && !new.is_empty() {
            serde_json::from_slice::<Bucket>(&new).map_err(|_| Error::Data)?;
        }
        let measure = |v: &Pairs| {
            if v.is_empty() {
                0
            } else {
                sk.1.len() + bytes(v) + 48 * v.len() + 32
            }
        };
        let before = session_size(&self.sessions);
        let after = before - self.sessions.get(&sk).map_or(0, measure) + measure(&session);
        if after > self.limits.sessions && after > before {
            return Err(Error::Quota);
        }
        let rows = if *orig == new {
            vec![]
        } else {
            vec![(c.key.clone(), new)]
        };
        let evicted = self.save(rows, &jar, Some(&c.key), pin)?;
        // Publish volatile state and change events only after the durable commit.
        self.jar = jar;
        self.handles = handles;
        if session.is_empty() {
            self.sessions.remove(&sk);
        } else {
            self.sessions.insert(sk, session);
        }
        Ok(Reply {
            results,
            changes,
            evicted,
        })
    }
}
