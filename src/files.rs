//! Origin-private virtual directories with transactional, tab-bound file handles.
use super::*;
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum FileAction {
    Write {
        path: String,
        base64: String,
    },
    Read(String),
    Delete(String),
    List,
    Mkdir {
        path: String,
        #[serde(default)]
        parents: bool,
    },
    Entries(String),
    Stat(String),
    Remove {
        path: String,
        #[serde(default)]
        recursive: bool,
    },
    Move {
        from: String,
        to: String,
    },
    Copy {
        from: String,
        to: String,
    },
    Open {
        path: String,
        #[serde(default)]
        create: bool,
        #[serde(default)]
        read_only: bool,
    },
    Access {
        handle: u64,
        action: Access,
    },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Access {
    Read {
        #[serde(default)]
        at: Option<usize>,
        length: usize,
    },
    Write {
        #[serde(default)]
        at: Option<usize>,
        base64: String,
    },
    Truncate(usize),
    Size,
    Flush,
    Close,
}
#[derive(Clone)]
struct OpenFile {
    partition: String,
    tab: u64,
    path: String,
    read_only: bool,
    pos: usize,
}
#[derive(Clone, Default)]
pub(super) struct Handles {
    next: u64,
    live: BTreeMap<u64, OpenFile>,
    pub scheduled: std::collections::BTreeSet<String>,
}
impl Handles {
    pub fn close_tab(&mut self, tab: u64) {
        self.live.retain(|_, f| f.tab != tab)
    }
    pub fn clear(&mut self, test: impl Fn(&str) -> bool) {
        self.live.retain(|_, f| !test(&f.partition))
    }
    pub fn busy(&self, key: &str) -> bool {
        self.scheduled.contains(key) || self.live.values().any(|f| f.partition == key)
    }
}
fn valid(p: &str) -> Result<()> {
    if p.len() > 1024
        || p.contains(['\0', '\\'])
        || p.split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return Err(Error::Type);
    }
    Ok(())
}
fn parent(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |v| v.0)
}
fn child(p: &str, dir: &str) -> bool {
    p == dir
        || p.strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}
fn decode(s: &str) -> Result<Vec<u8>> {
    STANDARD.decode(s).map_err(|_| Error::Data)
}
impl Bucket {
    fn make_parents(&mut self, p: &str, create: bool) -> Result<()> {
        for (i, _) in p.match_indices('/') {
            let base = &p[..i];
            if self.files.contains_key(base) {
                return Err(Error::State);
            }
            if !create && !self.dirs.contains(base) {
                return Err(Error::Missing);
            }
            self.dirs.insert(base.into());
        }
        Ok(())
    }
    pub(super) fn file(
        &mut self,
        c: &Context,
        tab: u64,
        handles: &mut Handles,
        cmd: FileAction,
    ) -> Result<Value> {
        use FileAction::*;
        // v1 had only file paths. Materialize their implicit parent directories.
        if self.dirs.is_empty() && self.files.keys().any(|p| p.contains('/')) {
            for path in self.files.keys().cloned().collect::<Vec<_>>() {
                self.make_parents(&path, true)?;
            }
        }
        let locked = |p: &str, read_only: bool| {
            handles
                .live
                .values()
                .any(|f| f.partition == c.key && child(&f.path, p) && !(read_only && f.read_only))
        };
        match cmd {
            List => Ok(json!(self.files.keys().collect::<Vec<_>>())),
            Read(p) => {
                valid(&p)?;
                self.files.get(&p).map(|v| json!(v)).ok_or(Error::Missing)
            }
            Write { path, base64 } => {
                valid(&path)?;
                if self.dirs.contains(&path) || locked(&path, false) {
                    return Err(Error::State);
                }
                self.make_parents(&path, true)?;
                decode(&base64)?;
                self.files.insert(path, base64);
                Ok(Value::Null)
            }
            Delete(path) => {
                valid(&path)?;
                if locked(&path, false) {
                    return Err(Error::State);
                }
                Ok(json!(self.files.remove(&path).is_some()))
            }
            Mkdir { path, parents } => {
                valid(&path)?;
                self.make_parents(&path, parents)?;
                if self.files.contains_key(&path) {
                    return Err(Error::State);
                }
                self.dirs.insert(path);
                Ok(Value::Null)
            }
            Entries(dir) => {
                if !dir.is_empty() {
                    valid(&dir)?;
                    if !self.dirs.contains(&dir) {
                        return Err(Error::Missing);
                    }
                }
                let list: Map<&str> = self
                    .dirs
                    .iter()
                    .map(|p| (p, "directory"))
                    .chain(self.files.keys().map(|p| (p, "file")))
                    .filter(|(p, _)| parent(p) == dir)
                    .map(|(p, kind)| (p.rsplit('/').next().unwrap_or_default().into(), kind))
                    .collect();
                Ok(json!(list))
            }
            Stat(p) => {
                valid(&p)?;
                if self.dirs.contains(&p) {
                    return Ok(json!({"kind":"directory"}));
                }
                let data = decode(self.files.get(&p).ok_or(Error::Missing)?)?;
                Ok(json!({"kind":"file","size":data.len()}))
            }
            Remove { path, recursive } => {
                valid(&path)?;
                if locked(&path, false) {
                    return Err(Error::State);
                }
                if self.files.remove(&path).is_some() {
                    return Ok(Value::Null);
                }
                if !self.dirs.contains(&path) {
                    return Err(Error::Missing);
                }
                if !recursive
                    && self
                        .dirs
                        .iter()
                        .chain(self.files.keys())
                        .any(|p| parent(p) == path)
                {
                    return Err(Error::InvalidModification);
                }
                self.dirs.retain(|p| !child(p, &path));
                self.files.retain(|p, _| !child(p, &path));
                Ok(Value::Null)
            }
            Move { .. } | Copy { .. } => {
                let move_it = matches!(cmd, Move { .. });
                let (Move { from, to } | Copy { from, to }) = cmd else {
                    unreachable!()
                };
                valid(&from)?;
                valid(&to)?;
                self.make_parents(&to, false)?;
                if locked(&from, false)
                    || locked(&to, false)
                    || child(&to, &from)
                    || self.files.contains_key(&to)
                    || self.dirs.contains(&to)
                {
                    return Err(Error::State);
                }
                if !self.files.contains_key(&from) && !self.dirs.contains(&from) {
                    return Err(Error::Missing);
                }
                let rename = |p: &str| format!("{to}{}", &p[from.len()..]);
                let dirs: Vec<_> = self
                    .dirs
                    .iter()
                    .filter(|p| child(p, &from))
                    .cloned()
                    .collect();
                let files: Vec<_> = self
                    .files
                    .keys()
                    .filter(|p| child(p, &from))
                    .cloned()
                    .collect();
                let mut size = 0;
                for p in dirs {
                    let dst = rename(&p);
                    valid(&dst)?;
                    self.dirs.insert(dst);
                    if move_it {
                        self.dirs.remove(&p);
                    }
                }
                for p in files {
                    let dst = rename(&p);
                    valid(&dst)?;
                    let body = if move_it {
                        self.files.remove(&p)
                    } else {
                        self.files.get(&p).cloned()
                    }
                    .ok_or(Error::Missing)?;
                    size += body.len();
                    if size > 32 * MIB {
                        return Err(Error::Quota);
                    }
                    self.files.insert(dst, body);
                }
                Ok(Value::Null)
            }
            Open {
                path,
                create,
                read_only,
            } => {
                valid(&path)?;
                self.make_parents(&path, false)?;
                if locked(&path, read_only) || self.dirs.contains(&path) {
                    return Err(Error::State);
                }
                if create {
                    self.files.entry(path.clone()).or_default();
                }
                if !self.files.contains_key(&path) {
                    return Err(Error::Missing);
                }
                if handles.live.len() >= 256 {
                    return Err(Error::Quota);
                }
                handles.next = handles.next.checked_add(1).ok_or(Error::Quota)?;
                handles.live.insert(
                    handles.next,
                    OpenFile {
                        partition: c.key.clone(),
                        tab,
                        path,
                        read_only,
                        pos: 0,
                    },
                );
                Ok(json!(handles.next))
            }
            Access { handle, action } => {
                let f = handles
                    .live
                    .get_mut(&handle)
                    .filter(|f| f.partition == c.key && f.tab == tab)
                    .ok_or(Error::State)?;
                if matches!(action, self::Access::Close) {
                    handles.live.remove(&handle);
                    return Ok(Value::Null);
                }
                if f.read_only
                    && matches!(
                        action,
                        self::Access::Write { .. } | self::Access::Truncate(_)
                    )
                {
                    return Err(Error::ReadOnly);
                }
                let body = self.files.get_mut(&f.path).ok_or(Error::Missing)?;
                let mut data = decode(body)?;
                match action {
                    self::Access::Read { at, length } => {
                        let start = at.unwrap_or(f.pos);
                        let end = start.saturating_add(length).min(data.len());
                        let bytes = data.get(start..end).unwrap_or_default();
                        f.pos = start + bytes.len();
                        Ok(json!(STANDARD.encode(bytes)))
                    }
                    self::Access::Write { at, base64 } => {
                        let start = at.unwrap_or(f.pos);
                        let bytes = decode(&base64)?;
                        let end = start
                            .checked_add(bytes.len())
                            .filter(|v| *v <= 24 * MIB)
                            .ok_or(Error::Quota)?;
                        if !bytes.is_empty() {
                            data.resize(data.len().max(end), 0);
                            data[start..end].copy_from_slice(&bytes);
                            *body = STANDARD.encode(data);
                        }
                        f.pos = end;
                        Ok(json!(bytes.len()))
                    }
                    self::Access::Size => Ok(json!(data.len())),
                    self::Access::Truncate(n) => {
                        if n > 24 * MIB {
                            return Err(Error::Quota);
                        }
                        data.resize(n, 0);
                        f.pos = f.pos.min(n);
                        *body = STANDARD.encode(data);
                        Ok(Value::Null)
                    }
                    self::Access::Flush => Ok(Value::Null),
                    self::Access::Close => unreachable!(),
                }
            }
        }
    }
}
