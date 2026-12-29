//! Host-owned storage. Never give script code raw access to the broker.
#![forbid(unsafe_code)]
pub mod cache;
mod cookies;
pub mod external;
pub mod files;
pub mod graph;
pub mod indexed;
mod profile;
pub mod scheduler;
#[cfg(feature="js")]
pub mod structured;
mod vault;
use base64::{Engine, engine::general_purpose::STANDARD};
pub use files::FileAction;
pub use profile::{Inventory, Storage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;
pub const MIB: usize = 1024 * 1024;
type Map<T> = BTreeMap<String, T>;
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("DataCloneError")]
    Clone,
    #[error("InvalidModificationError")]
    InvalidModification,
    #[error("ReadOnlyError")]
    ReadOnly,
    #[error("AbortError")]
    Abort,
    #[error("Could not authenticate encrypted data. Check the passphrase and profile integrity.")]
    Authentication,
    #[error("Use a profile passphrase between 12 and 4096 bytes.")]
    Password,
    #[error("SecurityError")]
    Security,
    #[error("QuotaExceededError")]
    Quota,
    #[error("DataError")]
    Data,
    #[error("ConstraintError")]
    Constraint,
    #[error("NotFoundError")]
    Missing,
    #[error("VersionError")]
    Version,
    #[error("InvalidStateError")]
    State,
    #[error("TypeError")]
    Type,
    #[error("StorageError: {0}")]
    Backend(String),
}
fn backend(e: impl std::fmt::Display) -> Error {
    Error::Backend(e.to_string())
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn encode<T: Serialize + ?Sized>(v: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(v).map_err(backend)
}
fn url(s: &str) -> Result<Url> {
    let mut u = Url::parse(s).map_err(|_| Error::Type)?;
    if !matches!(u.scheme(), "https" | "http")
        || !u.has_host()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.host_str().is_some_and(|h| h.ends_with('.'))
    {
        return Err(Error::Security);
    }
    u.set_fragment(None);
    Ok(u)
}
fn site(u: &Url) -> String {
    let h = u.host_str().unwrap_or_default();
    let d = u.domain().and_then(psl::domain_str).unwrap_or(h);
    format!("{}://{d}", u.scheme())
}
fn trusted(u: &Url) -> bool {
    u.scheme() == "https"
        || match u.host() {
            Some(url::Host::Domain(h)) => h == "localhost" || h.ends_with(".localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        }
}
struct Context {
    page: Url,
    top: String,
    key: String,
    third: bool,
    now: u64,
}
impl Context {
    fn new(b: &Batch, now: u64) -> Result<Self> {
        let page = url(&b.url)?;
        let top = site(&url(b.top.as_deref().unwrap_or(&b.url))?);
        let key = format!("origin {top} {}", page.origin().ascii_serialization());
        let third = site(&page) != top;
        Ok(Self {
            page,
            top,
            key,
            third,
            now,
        })
    }
    fn secure(&self) -> Result<()> {
        if trusted(&self.page) && trusted(&url(&self.top)?) {
            Ok(())
        } else {
            Err(Error::Security)
        }
    }
    fn resolve(&self, path: &str, same_origin: bool) -> Result<Url> {
        let u = url(self.page.join(path).map_err(|_| Error::Type)?.as_str())?;
        if same_origin && self.page.origin() != u.origin() {
            return Err(Error::Security);
        }
        Ok(u)
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub url: String,
    #[serde(default)]
    pub top: Option<String>,
    #[serde(default)]
    pub tab: u64,
    pub ops: Vec<Op>,
}
impl Batch {
    pub fn new(url: impl Into<String>, ops: Vec<Op>) -> Self {
        Self {
            url: url.into(),
            top: None,
            tab: 0,
            ops,
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    Local {
        action: Web,
    },
    Session {
        action: Web,
    },
    CookieSet {
        line: String,
        #[serde(default)]
        script: bool,
    },
    Cookies {
        #[serde(default)]
        script: bool,
        #[serde(default)]
        navigation: bool,
        #[serde(default)]
        cross_site: bool,
    },
    Db {
        name: String,
        action: indexed::Action,
    },
    Databases,
    Cache {
        action: cache::Action,
    },
    Http {
        action: cache::Http,
    },
    File {
        action: FileAction,
    },
    Worker {
        action: WorkerAction,
    },
    Estimate,
    Persist {
        enabled: bool,
    },
    Persisted,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerAction {
    Register { scope: String, script: String },
    Lookup(String),
    Unregister(String),
    List,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Web {
    Get(String),
    Set(String, String),
    Remove(String),
    Clear,
    Key(usize),
    Length,
    Keys,
}
#[derive(Debug, Serialize)]
pub struct Change {
    pub session: bool,
    pub key: Option<String>,
    pub old: Option<String>,
    pub new: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct Reply {
    pub results: Vec<Value>,
    pub changes: Vec<Change>,
    pub evicted: Vec<String>,
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub web: usize,
    pub partition: usize,
    pub profile: usize,
    pub sessions: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            web: 5 * MIB,
            partition: 32 * MIB,
            profile: 256 * MIB,
            sessions: 64 * MIB,
        }
    }
}
type Pairs = Vec<(String, String)>;
fn bytes(p: &Pairs) -> usize {
    p.iter()
        .map(|(k, v)| 2 * (k.encode_utf16().count() + v.encode_utf16().count()))
        .sum()
}
fn web(
    p: &mut Pairs,
    session: bool,
    cmd: Web,
    changes: &mut Vec<Change>,
    limit: usize,
) -> Result<Value> {
    use Web::*;
    let pos = |s: &str| p.iter().position(|(k, _)| k == s);
    let mut emit = |key, old, new| {
        changes.push(Change {
            session,
            key,
            old,
            new,
        })
    };
    match cmd {
        Length => return Ok(json!(p.len())),
        Keys => return Ok(json!(p.iter().map(|e| &e.0).collect::<Vec<_>>())),
        Key(i) => return Ok(json!(p.get(i).map(|e| &e.0))),
        Get(k) => return Ok(json!(pos(&k).map(|i| &p[i].1))),
        Clear => {
            if !p.is_empty() {
                p.clear();
                emit(None, None, None)
            }
        }
        Remove(k) => {
            if let Some(i) = pos(&k) {
                emit(Some(k), Some(p.remove(i).1), None)
            }
        }
        Set(k, v) => {
            let old = match pos(&k) {
                Some(i) if p[i].1 == v => return Ok(Value::Null),
                Some(i) => Some(std::mem::replace(&mut p[i].1, v.clone())),
                None => {
                    p.push((k.clone(), v.clone()));
                    None
                }
            };
            if bytes(p) > limit || p.len() > 50_000 {
                return Err(Error::Quota);
            }
            emit(Some(k), old, Some(v))
        }
    }
    Ok(Value::Null)
}
#[derive(Default, Serialize, Deserialize)]
struct Bucket {
    local: Pairs,
    databases: Map<indexed::Db>,
    caches: cache::Caches,
    http: cache::Entries,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    permissions: Map<external::Saved>,
    files: Map<String>,
    #[serde(default)]
    dirs: std::collections::BTreeSet<String>,
    workers: Map<String>,
}
impl Bucket {
    fn empty(&self) -> bool {
        self.local.is_empty()
            && self.databases.is_empty()
            && self.caches.is_empty()
            && self.http.is_empty()
            && self.permissions.is_empty()
            && self.files.is_empty()
            && self.dirs.is_empty()
            && self.workers.is_empty()
    }
    fn worker(&mut self, c: &Context, a: WorkerAction) -> Result<Value> {
        use WorkerAction::*;
        let resolve = |path: &str| -> Result<Url> {
            let u = c.resolve(path, true)?;
            let p = u.path().to_ascii_lowercase();
            if p.contains("%2f") || p.contains("%5c") {
                return Err(Error::Security);
            }
            Ok(u)
        };
        match a {
            List => Ok(json!(self.workers)),
            Unregister(scope) => Ok(json!(
                self.workers.remove(resolve(&scope)?.as_str()).is_some()
            )),
            Register { scope, script } => {
                let scope = resolve(&scope)?;
                let script = resolve(&script)?;
                if !scope
                    .path()
                    .starts_with(script.join(".").map_err(|_| Error::Type)?.path())
                {
                    return Err(Error::Security);
                }
                self.workers.insert(scope.to_string(), script.to_string());
                Ok(json!(scope.as_str()))
            }
            Lookup(path) => {
                let u = resolve(&path)?;
                Ok(self
                    .workers
                    .iter()
                    .filter(|(s, _)| u.as_str().starts_with(s.as_str()))
                    .max_by_key(|(s, _)| s.len())
                    .map_or(Value::Null, |(s, w)| json!({"scope":s,"script":w})))
            }
        }
    }
}
