//! JSON records with ordered keys, secondary indexes and transactional upgrades.
use super::*;
use std::cmp::Ordering;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Upgrade {
        version: u64,
        #[serde(default)]
        stores: Vec<StoreSpec>,
        #[serde(default)]
        drop_stores: Vec<String>,
    },
    DeleteDb,
    Schema,
    Abort,
    Transaction {
        stores: Vec<String>,
        #[serde(default)]
        read_only: bool,
        requests: Vec<Action>,
    },
    Inspect {
        store: String,
        key: Value,
    },
    SaveGraph {
        store: String,
        key: Option<Value>,
        graph: graph::Graph,
        add_only: bool,
    },
    PutClone {
        store: String,
        key: Value,
        graph: graph::Graph,
    },
    Update {
        store: String,
        key: Value,
        value: Value,
    },
    DeleteRange {
        store: String,
        range: Range,
    },
    Query {
        store: String,
        #[serde(default)]
        index: Option<String>,
        #[serde(default)]
        range: Range,
        #[serde(default)]
        reverse: bool,
        #[serde(default)]
        unique: bool,
        #[serde(default)]
        limit: Option<usize>,
        #[serde(default)]
        offset: usize,
        select: Select,
    },
    Put {
        store: String,
        #[serde(default)]
        key: Option<Value>,
        value: Value,
        #[serde(default)]
        add_only: bool,
    },
    Get {
        store: String,
        key: Value,
    },
    Delete {
        store: String,
        key: Value,
    },
    Clear {
        store: String,
    },
    Count {
        store: String,
    },
    Scan {
        store: String,
        #[serde(default)]
        index: Option<String>,
        #[serde(default)]
        range: Range,
        #[serde(default)]
        reverse: bool,
        #[serde(default)]
        unique: bool,
        #[serde(default)]
        limit: Option<usize>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Select {
    Records,
    Keys,
    Values,
    Count,
    First,
    FirstKey,
}
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(untagged)]
pub enum KeyPath {
    Single(String),
    Compound(Vec<String>),
}
impl KeyPath {
    fn get(&self, v: &Value) -> Option<Value> {
        let graph = v
            .get("$clone")
            .and_then(|n| serde_json::from_value::<graph::Graph>(n.clone()).ok());
        let read = |p: &str| match &graph {
            Some(g) => g.project(p),
            None => extract(v, p).cloned(),
        };
        match self {
            Self::Single(p) => read(p),
            Self::Compound(paths) => paths
                .iter()
                .map(|p| read(p))
                .collect::<Option<Vec<_>>>()
                .map(Value::Array),
        }
    }
    fn validate(&self) -> Result<()> {
        let valid = |s: &str| s.is_empty() || s.split('.').all(|t| !t.is_empty());
        match self {
            Self::Single(p) if valid(p) => Ok(()),
            Self::Compound(paths)
                if !paths.is_empty() && paths.len() <= 64 && paths.iter().all(|p| valid(p)) =>
            {
                Ok(())
            }
            _ => Err(Error::Data),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreSpec {
    pub name: String,
    #[serde(default)]
    pub auto: bool,
    #[serde(default)]
    pub key_path: Option<KeyPath>,
    #[serde(default)]
    pub indexes: Vec<Index>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub name: String,
    pub path: KeyPath,
    #[serde(default)]
    pub unique: bool,
    #[serde(default)]
    pub multi: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Range {
    pub lower: Option<Value>,
    pub upper: Option<Value>,
    pub lower_open: bool,
    pub upper_open: bool,
}
#[derive(Serialize, Deserialize)]
pub(super) struct Db {
    pub version: u64,
    stores: Map<Store>,
}
#[derive(Serialize, Deserialize)]
struct Store {
    spec: StoreSpec,
    next: u64,
    rows: Vec<Row>,
}
#[derive(Serialize, Deserialize)]
struct Row {
    key: Value,
    value: Value,
}
const MAX: u64 = 1 << 53;
#[derive(PartialEq)]
struct Finite(f64);
impl Eq for Finite {}
impl PartialOrd for Finite {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}
impl Ord for Finite {
    fn cmp(&self, b: &Self) -> Ordering {
        self.0.partial_cmp(&b.0).expect("JSON numbers are finite")
    }
}
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Number(Finite),
    Date(Finite),
    Text(Vec<u16>),
    Binary(Vec<u8>),
    Array(Vec<Key>),
}
fn key(v: &Value) -> Result<Key> {
    Ok(match v {
        Value::Number(n) => Key::Number(Finite(n.as_f64().ok_or(Error::Data)?)),
        Value::String(s) => Key::Text(s.encode_utf16().collect()),
        Value::Array(a) => Key::Array(a.iter().map(key).collect::<Result<Vec<_>>>()?),
        Value::Object(m) if m.len() == 1 && m.contains_key("$date") => {
            let t = m["$date"].as_f64().ok_or(Error::Data)?;
            if t.abs() > 8.64e15 || t.fract() != 0.0 {
                return Err(Error::Data);
            }
            Key::Date(Finite(t))
        }
        Value::Object(m) if m.len() == 1 && m.contains_key("$binary") => Key::Binary(
            STANDARD
                .decode(m["$binary"].as_str().ok_or(Error::Data)?)
                .map_err(|_| Error::Data)?,
        ),
        _ => return Err(Error::Data),
    })
}
fn extract<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(v);
    }
    path.split('.').try_fold(v, |v, s| v.get(s))
}
fn inject(mut v: &mut Value, path: &str, k: Value) -> Result<()> {
    if path.is_empty() || path.split('.').count() > 60 {
        return Err(Error::Data);
    }
    if let Some(raw) = v.get_mut("$clone")
        && let Ok(mut g) = serde_json::from_value::<graph::Graph>(raw.clone())
    {
        g.inject(path, k.as_f64().ok_or(Error::Data)?)?;
        *raw = json!(g);
        return Ok(());
    }
    for part in path.split('.') {
        v = v
            .as_object_mut()
            .ok_or(Error::Data)?
            .entry(part)
            .or_insert_with(|| json!({}))
    }
    *v = k;
    Ok(())
}
fn entries(idx: &Index, v: &Value) -> BTreeMap<Key, Value> {
    let mut out = BTreeMap::new();
    if let Some(field) = idx.path.get(v) {
        let f = &field;
        let items = if idx.multi {
            f.as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(f))
        } else {
            std::slice::from_ref(f)
        };
        for item in items {
            if let Ok(k) = key(item) {
                out.insert(k, item.clone());
            }
        }
    }
    out
}
impl Store {
    fn position(&self, k: &Key) -> Result<std::result::Result<usize, usize>> {
        let (mut lo, mut hi) = (0, self.rows.len());
        while lo < hi {
            let m = lo + (hi - lo) / 2;
            match key(&self.rows[m].key)?.cmp(k) {
                Ordering::Less => lo = m + 1,
                Ordering::Equal => return Ok(Ok(m)),
                Ordering::Greater => hi = m,
            }
        }
        Ok(Err(lo))
    }
    fn check(&self) -> Result<()> {
        let mut names = std::collections::BTreeSet::new();
        for idx in &self.spec.indexes {
            if !names.insert(&idx.name) {
                return Err(Error::Constraint);
            }
            if idx.unique {
                let mut seen = std::collections::BTreeSet::new();
                for r in &self.rows {
                    for k in entries(idx, &r.value).into_keys() {
                        if !seen.insert(k) {
                            return Err(Error::Constraint);
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn put(&mut self, external: Option<Value>, mut value: Value, add_only: bool) -> Result<Value> {
        let supplied = if let Some(p) = &self.spec.key_path {
            if external.is_some() {
                return Err(Error::Data);
            }
            p.get(&value)
        } else {
            external
        };
        let pk = match supplied {
            Some(v) => v,
            None if self.spec.auto => {
                if self.next > MAX {
                    return Err(Error::Constraint);
                }
                let pk = json!(self.next);
                if let Some(KeyPath::Single(p)) = &self.spec.key_path {
                    inject(&mut value, p, pk.clone())?
                }
                pk
            }
            None => return Err(Error::Data),
        };
        let k = key(&pk)?;
        if self.spec.auto
            && let Key::Number(Finite(n)) = k
            && n >= self.next as f64
        {
            self.next = (n as u64).min(MAX) + 1
        }
        let pos = self.position(&k)?;
        if add_only && pos.is_ok() {
            return Err(Error::Constraint);
        }
        for idx in self.spec.indexes.iter().filter(|i| i.unique) {
            let want = entries(idx, &value);
            if !want.is_empty()
                && self.rows.iter().enumerate().any(|(i, r)| {
                    Some(i) != pos.ok()
                        && entries(idx, &r.value).keys().any(|k| want.contains_key(k))
                })
            {
                return Err(Error::Constraint);
            }
        }
        let row = Row {
            key: pk.clone(),
            value,
        };
        match pos {
            Ok(i) => self.rows[i] = row,
            Err(i) => self.rows.insert(i, row),
        }
        Ok(pk)
    }
    fn scan(
        &self,
        index: Option<String>,
        r: Range,
        reverse: bool,
        unique: bool,
        page: (usize, Option<usize>, Select),
    ) -> Result<Value> {
        let (offset, limit, select) = page;
        let idx = index
            .map(|n| {
                self.spec
                    .indexes
                    .iter()
                    .find(|i| i.name == n)
                    .ok_or(Error::Missing)
            })
            .transpose()?;
        let lo = r.lower.as_ref().map(key).transpose()?;
        let hi = r.upper.as_ref().map(key).transpose()?;
        if let (Some(a), Some(b)) = (&lo, &hi)
            && (a > b || (a == b && (r.lower_open || r.upper_open)))
        {
            return Err(Error::Data);
        }
        let mut all = Vec::new();
        for row in &self.rows {
            let items = if let Some(i) = idx {
                entries(i, &row.value)
            } else {
                BTreeMap::from([(key(&row.key)?, row.key.clone())])
            };
            for (k, v) in items {
                if lo
                    .as_ref()
                    .is_some_and(|l| k < *l || (r.lower_open && k == *l))
                    || hi
                        .as_ref()
                        .is_some_and(|h| k > *h || (r.upper_open && k == *h))
                {
                    continue;
                }
                if all.len() >= 100_000 {
                    return Err(Error::Quota);
                }
                all.push((k, v, row));
            }
        }
        // Sorting is stable, so equal index keys remain in primary key order.
        all.sort_by(|a, b| a.0.cmp(&b.0));
        if unique {
            all.dedup_by(|a, b| a.0 == b.0)
        }
        if reverse {
            all.reverse()
        }
        if matches!(select, Select::Count) {
            return Ok(json!(all.len()));
        }
        let mut out = Vec::new();
        let mut size = 0;
        for (_, v, row) in all
            .into_iter()
            .skip(offset)
            .take(limit.unwrap_or(usize::MAX))
        {
            size += encode(row)?.len() + encode(&v)?.len();
            if size > 32 * MIB {
                return Err(Error::Quota);
            }
            out.push(match select {
                Select::First => return Ok(row.value.clone()),
                Select::FirstKey => return Ok(row.key.clone()),
                Select::Keys => row.key.clone(),
                Select::Values => row.value.clone(),
                _ => json!({"key":v,"primary":row.key,"value":row.value}),
            });
        }
        if matches!(select, Select::First | Select::FirstKey) {
            return Ok(Value::Null);
        }
        Ok(Value::Array(out))
    }
}
impl Action {
    pub(super) fn scope(&self) -> Option<(&str, bool)> {
        use Action::*;
        match self {
            Get { store, .. }
            | Scan { store, .. }
            | Query { store, .. }
            | Count { store }
            | Inspect { store, .. } => Some((store, false)),
            Put { store, .. }
            | Delete { store, .. }
            | Clear { store }
            | SaveGraph { store, .. }
            | PutClone { store, .. }
            | Update { store, .. }
            | DeleteRange { store, .. } => Some((store, true)),
            _ => None,
        }
    }
}
pub(super) fn run(dbs: &mut Map<Db>, name: String, a: Action) -> Result<Value> {
    use Action::*;
    if matches!(a, Abort) {
        return Err(Error::Abort);
    }
    if let Transaction {
        stores,
        read_only,
        requests,
    } = a
    {
        let db = dbs.get(&name).ok_or(Error::Missing)?;
        if stores.is_empty() || requests.len() > 512 {
            return Err(Error::Data);
        }
        if stores.iter().any(|s| !db.stores.contains_key(s)) {
            return Err(Error::Missing);
        }
        let mut results = vec![];
        let mut total = 0;
        for req in requests {
            if matches!(req, Abort) {
                return Err(Error::Abort);
            }
            let (target, write) = req.scope().ok_or(Error::State)?;
            if !stores.iter().any(|s| s == target) {
                return Err(Error::Missing);
            }
            if read_only && write {
                return Err(Error::ReadOnly);
            }
            let value = run(dbs, name.clone(), req)?;
            total += encode(&value)?.len();
            if total > 32 * MIB {
                return Err(Error::Quota);
            }
            results.push(value)
        }
        return Ok(Value::Array(results));
    }
    if let Upgrade {
        version,
        stores,
        drop_stores,
    } = a
    {
        if version == 0 || version >= MAX {
            return Err(Error::Type);
        }
        let db = dbs.entry(name).or_insert_with(|| Db {
            version: 0,
            stores: Map::new(),
        });
        if version < db.version
            || (version == db.version && (!stores.is_empty() || !drop_stores.is_empty()))
        {
            return Err(Error::Version);
        }
        for n in drop_stores {
            db.stores.remove(&n).ok_or(Error::Missing)?;
        }
        let mut names = std::collections::BTreeSet::new();
        for spec in stores {
            if !names.insert(spec.name.clone()) {
                return Err(Error::Constraint);
            }
            if let Some(p) = &spec.key_path {
                p.validate()?;
            }
            for idx in &spec.indexes {
                idx.path.validate()?;
                if idx.multi && matches!(idx.path, KeyPath::Compound(_)) {
                    return Err(Error::Data);
                }
            }
            if spec.auto
                && spec
                    .key_path
                    .as_ref()
                    .is_some_and(|p| !matches!(p,KeyPath::Single(t) if !t.is_empty()))
            {
                return Err(Error::Data);
            }
            if spec.indexes.len() > 64 {
                return Err(Error::Quota);
            }
            let s = db.stores.entry(spec.name.clone()).or_insert_with(|| Store {
                spec: spec.clone(),
                next: 1,
                rows: vec![],
            });
            if (s.spec.auto, &s.spec.key_path) != (spec.auto, &spec.key_path) {
                return Err(Error::State);
            }
            s.spec = spec;
            s.check()?;
        }
        db.version = version;
        return Ok(json!(version));
    }
    if matches!(a, DeleteDb) {
        return Ok(json!(dbs.remove(&name).is_some()));
    }
    let db = dbs.get_mut(&name).ok_or(Error::Missing)?;
    if matches!(a, Schema) {
        return Ok(
            json!({"version":db.version,"stores":db.stores.values().map(|s|&s.spec).collect::<Vec<_>>()}),
        );
    }
    let (n, _) = a.scope().ok_or(Error::State)?;
    let s = db.stores.get_mut(n).ok_or(Error::Missing)?;
    match a {
        Put {
            key,
            value,
            add_only,
            ..
        } => s.put(key, value, add_only),
        Inspect { key: k, .. } => Ok(match s.position(&key(&k)?)? {
            Ok(i) => json!({"found":true,"value":s.rows[i].value}),
            Err(_) => json!({"found":false}),
        }),
        SaveGraph {
            key: k,
            graph,
            add_only,
            ..
        } => {
            graph.validate()?;
            s.put(k, json!({"$clone":graph}), add_only)
        }
        PutClone { key: k, graph, .. } => {
            graph.validate()?;
            s.put(Some(k), json!({"$clone":graph}), false)
        }
        Update { key: k, value, .. } => {
            let pk = key(&k)?;
            if s.position(&pk)?.is_err() {
                return Err(Error::Missing);
            }
            if let Some(p) = &s.spec.key_path {
                if key(&p.get(&value).ok_or(Error::Data)?)? != pk {
                    return Err(Error::Data);
                }
                s.put(None, value, false)
            } else {
                s.put(Some(k), value, false)
            }
        }
        DeleteRange { range, .. } => {
            let keys = s.scan(None, range, false, false, (0, None, Select::Keys))?;
            let remove = keys
                .as_array()
                .ok_or(Error::State)?
                .iter()
                .map(key)
                .collect::<Result<std::collections::BTreeSet<_>>>()?;
            s.rows
                .retain(|r| key(&r.key).is_ok_and(|k| !remove.contains(&k)));
            Ok(Value::Null)
        }
        Query {
            index,
            range,
            reverse,
            unique,
            limit,
            offset,
            select,
            ..
        } => s.scan(index, range, reverse, unique, (offset, limit, select)),
        Get { key: k, .. } => Ok(s
            .position(&key(&k)?)?
            .map_or(Value::Null, |i| s.rows[i].value.clone())),
        Delete { key: k, .. } => {
            if let Ok(i) = s.position(&key(&k)?)? {
                s.rows.remove(i);
            }
            Ok(Value::Null)
        }
        Clear { .. } => {
            s.rows.clear();
            Ok(Value::Null)
        }
        Count { .. } => Ok(json!(s.rows.len())),
        Scan {
            index,
            range,
            reverse,
            unique,
            limit,
            ..
        } => s.scan(index, range, reverse, unique, (0, limit, Select::Records)),
        _ => unreachable!(),
    }
}

#[cfg(feature="js")]
pub(crate) fn compare(a: &Value, b: &Value) -> Result<Ordering> {
    Ok(key(a)?.cmp(&key(b)?))
}
