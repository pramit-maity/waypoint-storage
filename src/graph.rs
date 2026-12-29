//! Host representation for structured clone payloads with shared references.
//! Node IDs are array indexes, so cycles do not require recursive decoding.
use super::*;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub root: usize,
    pub nodes: Vec<Node>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Node {
    Utf16(Vec<u16>),
    FloatBits(u64),
    InvalidDate,
    Pixels {
        width: u32,
        height: u32,
        space: String,
        data: usize,
    },
    Geometry {
        rect: bool,
        values: [u64; 4],
    },
    Plain(Vec<(Vec<u16>, usize)>),
    Sparse {
        length: u32,
        fields: Vec<(Vec<u16>, usize)>,
    },
    Boxed(usize),
    Exception {
        name: String,
        message: Option<Vec<u16>>,
        cause: Option<usize>,
    },
    DomException {
        name: Vec<u16>,
        message: Vec<u16>,
    },
    Resizable {
        base64: String,
        max: u64,
    },
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    BigInt(String),
    String(String),
    Date(i64),
    Array(Vec<usize>),
    Object(Map<usize>),
    Map(Vec<(usize, usize)>),
    Set(Vec<usize>),
    ArrayBuffer(String),
    Blob {
        mime: String,
        base64: String,
    },
    File {
        name: String,
        modified: i64,
        mime: String,
        base64: String,
    },
    TypedArray {
        buffer: usize,
        offset: usize,
        length: usize,
        kind: String,
    },
    Regexp {
        source: String,
        flags: String,
    },
}
impl Graph {
    pub(super) fn validate(&self) -> Result<()> {
        let good = |i: &usize| *i < self.nodes.len();
        if !good(&self.root) || self.nodes.len() > 100_000 {
            return Err(Error::Clone);
        }
        let mut lengths = std::collections::BTreeMap::new();
        for (id, node) in self.nodes.iter().enumerate() {
            if let Node::Resizable { base64, max } = node {
                let size = STANDARD.decode(base64).map_err(|_| Error::Clone)?.len();
                if (size as u64) > *max || *max > 9_007_199_254_740_991 {
                    return Err(Error::Clone);
                }
                lengths.insert(id, size);
            }
            if let Node::ArrayBuffer(b) = node {
                lengths.insert(id, STANDARD.decode(b).map_err(|_| Error::Clone)?.len());
            }
        }
        for node in &self.nodes {
            use Node::*;
            let valid = match node {
                Pixels {
                    width,
                    height,
                    space,
                    data,
                } => {
                    *width > 0
                        && *height > 0
                        && matches!(space.as_str(), "srgb" | "display-p3")
                        && matches!(self.nodes.get(*data),Some(TypedArray{kind,length,..}) if kind=="Uint8ClampedArray"&&(*width as usize).checked_mul(*height as usize).and_then(|n|n.checked_mul(4))==Some(*length))
                }
                Boxed(i) => matches!(
                    self.nodes.get(*i),
                    Some(Bool(_) | Number(_) | FloatBits(_) | String(_) | Utf16(_) | BigInt(_))
                ),
                Plain(v) | Sparse { fields: v, .. } => v.iter().all(|(_, j)| good(j)),
                Exception { cause, .. } => cause.as_ref().is_none_or(good),
                Object(v) => v.values().all(good),
                Array(v) | Set(v) => v.iter().all(good),
                Map(v) => v.iter().all(|(k, v)| good(k) && good(v)),
                Blob { base64, .. } | File { base64, .. } => STANDARD.decode(base64).is_ok(),
                BigInt(s) => {
                    let n = s.strip_prefix('-').unwrap_or(s);
                    !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())
                }
                Date(t) => t.unsigned_abs() <= 8_640_000_000_000_000,
                Number(n) => n.is_finite(),
                TypedArray {
                    buffer,
                    offset,
                    length,
                    kind,
                } => {
                    let width = match kind.as_str() {
                        "Uint8Array" | "Uint8ClampedArray" | "Int8Array" | "DataView" => 1,
                        "Int16Array" | "Uint16Array" | "Float16Array" => 2,
                        "Int32Array" | "Uint32Array" | "Float32Array" => 4,
                        "BigInt64Array" | "BigUint64Array" | "Float64Array" => 8,
                        _ => return Err(Error::Clone),
                    };
                    offset % width == 0
                        && length
                            .checked_mul(width)
                            .and_then(|n| offset.checked_add(n))
                            .is_some_and(|n| lengths.get(buffer).is_some_and(|len| n <= *len))
                }
                _ => true,
            };
            if !valid {
                return Err(Error::Clone);
            }
        }
        Ok(())
    }
}

// Extract index keys directly from the graph, without invoking page getters.
impl Graph {
    fn field(&self, i: usize, name: &str) -> Option<usize> {
        match self.nodes.get(i)? {
            Node::Plain(v) | Node::Sparse { fields: v, .. } => v
                .iter()
                .find(|(k, _)| k.iter().copied().eq(name.encode_utf16()))
                .map(|p| p.1),
            Node::Object(o) => o.get(name).copied(),
            Node::Array(a) => a.get(name.parse::<usize>().ok()?).copied(),
            _ => None,
        }
    }
    pub(crate) fn project(&self, path: &str) -> Option<Value> {
        let mut i = self.root;
        if !path.is_empty() {
            for p in path.split('.') {
                i = self.field(i, p)?;
            }
        }
        self.key_at(i, 0, &mut 100_000)
    }
    fn key_at(&self, i: usize, d: usize, budget: &mut usize) -> Option<Value> {
        if d > 48 || *budget == 0 {
            return None;
        }
        *budget -= 1;
        match self.nodes.get(i)? {
            Node::Number(n) => Some(json!(n)),
            Node::FloatBits(n) => Some(json!(f64::from_bits(*n))),
            Node::Date(n) => Some(json!({"$date":n})),
            Node::String(s) => Some(json!(s)),
            Node::Utf16(s) => Some(json!(String::from_utf16(s).ok()?)),
            Node::ArrayBuffer(s) | Node::Resizable { base64: s, .. } => Some(json!({"$binary":s})),
            Node::Sparse { length, fields }
                if (*length as usize) <= fields.len() && (*length as usize) <= *budget =>
            {
                let mut slots = vec![None; *length as usize];
                for (name, id) in fields {
                    if let Ok(k) = String::from_utf16(name).ok()?.parse::<usize>()
                        && k < slots.len()
                    {
                        slots[k] = Some(*id)
                    }
                }
                slots
                    .into_iter()
                    .map(|n| self.key_at(n?, d + 1, budget))
                    .collect::<Option<Vec<_>>>()
                    .map(Value::Array)
            }
            _ => None,
        }
    }
    pub(crate) fn inject(&mut self, path: &str, n: f64) -> Result<()> {
        let mut i = self.root;
        let mut parts = path.split('.').peekable();
        while let Some(p) = parts.next() {
            if let Some(next) = self.field(i, p) {
                if parts.peek().is_none() {
                    return Err(Error::Data);
                }
                i = next;
                continue;
            }
            let next = self.nodes.len();
            let Some(Node::Plain(fields)) = self.nodes.get_mut(i) else {
                return Err(Error::Data);
            };
            fields.push((p.encode_utf16().collect(), next));
            self.nodes.push(if parts.peek().is_none() {
                Node::Number(n)
            } else {
                Node::Plain(vec![])
            });
            i = next;
        }
        self.validate()
    }
}
