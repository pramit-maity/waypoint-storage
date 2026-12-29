//! Opaque database keys, encrypted directory and per-record authenticated payloads.
//! Slot 0 holds a public salt. Slot 1 is the encrypted directory. Replacements
//! receive new slot numbers, committed atomically with the directory.
use super::*;
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use redb::{
    Database, ReadableDatabase, ReadableTable, TableDefinition, TableHandle,
    backends::InMemoryBackend,
};
use std::{fs::OpenOptions, path::Path};
use zeroize::Zeroizing;

const DATA: TableDefinition<u64, &[u8]> = TableDefinition::new("waypoint.encrypted.v2");
const OLD: TableDefinition<&str, &[u8]> = TableDefinition::new("waypoint.browser.storage.v1");
pub(super) const COOKIES: &str = "cookies";
type Secret = Zeroizing<[u8; 32]>;
type Bytes = Zeroizing<Vec<u8>>;

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(backend)?;
    Ok(b)
}
fn derive(password: &[u8], salt: &[u8]) -> Result<Secret> {
    if salt.len() != 16 {
        return Err(Error::Authentication);
    }
    let params = Params::new(19456, 2, 1, Some(32)).map_err(backend)?;
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password, salt, &mut *key)
        .map_err(backend)?;
    Ok(key)
}
fn seal(secret: &Secret, id: u64, plain: &[u8]) -> Result<Vec<u8>> {
    let nonce = random::<24>()?;
    let cipher = XChaCha20Poly1305::new((&**secret).into());
    let data = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plain,
                aad: &id.to_le_bytes(),
            },
        )
        .map_err(|_| Error::Authentication)?;
    let mut out = nonce.to_vec();
    out.extend(data);
    Ok(out)
}
fn unseal(secret: &Secret, id: u64, raw: &[u8]) -> Result<Bytes> {
    if raw.len() < 40 {
        return Err(Error::Authentication);
    }
    let cipher = XChaCha20Poly1305::new((&**secret).into());
    cipher
        .decrypt(
            XNonce::from_slice(&raw[..24]),
            Payload {
                msg: &raw[24..],
                aad: &id.to_le_bytes(),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| Error::Authentication)
}
#[derive(Serialize, Deserialize, Clone)]
struct Record {
    id: u64,
    size: usize,
    last: u64,
    pin: bool,
}
#[derive(Serialize, Deserialize, Clone)]
struct Catalog {
    next: u64,
    tick: u64,
    items: Map<Record>,
}
impl Catalog {
    fn empty() -> Self {
        Self {
            next: 2,
            tick: 0,
            items: Map::new(),
        }
    }
    fn size(&self) -> usize {
        self.items.values().map(|v| v.size).sum()
    }
}
pub(super) struct Vault {
    db: Database,
    key: Secret,
    cat: Catalog,
    pub private: bool,
}
impl Vault {
    pub fn private() -> Result<Self> {
        let db = Database::builder()
            .set_cache_size(8 * MIB)
            .create_with_backend(InMemoryBackend::new())
            .map_err(backend)?;
        let mut tx = db.begin_write().map_err(backend)?;
        tx.set_durability(redb::Durability::None).map_err(backend)?;
        tx.open_table(DATA).map_err(backend)?;
        tx.commit().map_err(backend)?;
        Ok(Self {
            db,
            key: Zeroizing::new(random()?),
            cat: Catalog::empty(),
            private: true,
        })
    }
    pub fn open(path: &Path, password: &[u8], exclusive: bool) -> Result<Self> {
        if !(12..=4096).contains(&password.len()) {
            return Err(Error::Password);
        }
        let mut opts = OpenOptions::new();
        opts.read(true)
            .write(true)
            .truncate(false)
            .create(true)
            .create_new(exclusive);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(path).map_err(backend)?;
        let new = file.metadata().map_err(backend)?.len() == 0;
        let db = Database::builder()
            .set_cache_size(8 * MIB)
            .create_file(file)
            .map_err(backend)?;
        let tx = db.begin_write().map_err(backend)?;
        let tables: Vec<_> = tx
            .list_tables()
            .map_err(backend)?
            .map(|h| h.name().to_owned())
            .collect();
        if tx.list_multimap_tables().map_err(backend)?.next().is_some()
            || (!new && tables != ["waypoint.encrypted.v2"])
            || (new && !tables.is_empty())
        {
            return Err(Error::Version);
        }
        let (key, cat) = {
            let mut table = tx.open_table(DATA).map_err(backend)?;
            if new {
                let salt = random::<16>()?;
                let key = derive(password, &salt)?;
                let cat = Catalog::empty();
                let encrypted = seal(&key, 1, &encode(&cat)?)?;
                table.insert(0, salt.as_slice()).map_err(backend)?;
                table.insert(1, encrypted.as_slice()).map_err(backend)?;
                (key, cat)
            } else {
                let salt = table
                    .get(0)
                    .map_err(backend)?
                    .ok_or(Error::Authentication)?;
                let key = derive(password, salt.value())?;
                let encoded = table
                    .get(1)
                    .map_err(backend)?
                    .ok_or(Error::Authentication)?;
                let plain = unseal(&key, 1, encoded.value())?;
                let cat: Catalog = serde_json::from_slice(&plain).map_err(backend)?;
                (key, cat)
            }
        };
        if new {
            tx.commit().map_err(backend)?;
        } else {
            tx.abort().map_err(backend)?;
        }
        Ok(Self {
            db,
            key,
            cat,
            private: false,
        })
    }
    pub fn read(&self, name: &str) -> Result<Bytes> {
        let Some(meta) = self.cat.items.get(name) else {
            return Ok(Zeroizing::new(vec![]));
        };
        let r = self.db.begin_read().map_err(backend)?;
        let table = r.open_table(DATA).map_err(backend)?;
        let v = table
            .get(meta.id)
            .map_err(backend)?
            .ok_or(Error::Authentication)?;
        unseal(&self.key, meta.id, v.value())
    }
    pub fn sizes(&self) -> Map<usize> {
        self.cat
            .items
            .iter()
            .map(|(k, m)| (k.clone(), m.size))
            .collect()
    }
    pub fn pinned(&self, k: &str) -> bool {
        self.cat.items.get(k).is_some_and(|r| r.pin)
    }
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.cat.items.keys()
    }
    pub fn save(
        &mut self,
        rows: Vec<(String, Vec<u8>)>,
        active: Option<&str>,
        pin: Option<bool>,
        quota: usize,
        handles: &files::Handles,
    ) -> Result<Vec<String>> {
        let mut cat = self.cat.clone();
        let old_total = cat.size();
        let mut remove = vec![];
        let mut put = vec![];
        cat.tick = cat.tick.checked_add(1).ok_or(Error::Quota)?;
        for (k, v) in rows {
            let old = cat.items.remove(&k);
            if let Some(m) = &old {
                remove.push(m.id)
            }
            if v.is_empty() {
                continue;
            }
            let id = cat.next;
            cat.next = id.checked_add(1).ok_or(Error::Quota)?;
            let record = Record {
                id,
                size: k.len() + v.len(),
                last: cat.tick,
                pin: k == COOKIES || old.is_some_and(|m| m.pin),
            };
            cat.items.insert(k, record);
            put.push((id, v));
        }
        let mut touched = false;
        if let Some(active) = active
            && let Some(m) = cat.items.get_mut(active)
        {
            m.last = cat.tick;
            touched = true;
            if let Some(p) = pin {
                m.pin = p;
            }
        }
        if !touched && put.is_empty() && remove.is_empty() {
            return Ok(vec![]);
        }
        let mut size = cat.size();
        let mut evicted = vec![];
        if size > quota && size > old_total {
            // Never evict the current bucket, pinned sites, the shared cookie jar
            // or rows being imported. Plan the complete eviction before any I/O.
            let mut choices: Vec<_> = cat
                .items
                .iter()
                .filter(|(k, m)| {
                    !m.pin && Some(k.as_str()) != active && m.last < cat.tick && !handles.busy(k)
                })
                .map(|(k, m)| (m.last, k.clone()))
                .collect();
            choices.sort();
            for (_, k) in choices {
                if size <= quota {
                    break;
                }
                let m = cat.items.remove(&k).ok_or(Error::State)?;
                size -= m.size;
                remove.push(m.id);
                evicted.push(k);
            }
            if size > quota {
                return Err(Error::Quota);
            }
        }
        let mut tx = self.db.begin_write().map_err(backend)?;
        if self.private {
            tx.set_durability(redb::Durability::None).map_err(backend)?;
        }
        {
            let mut table = tx.open_table(DATA).map_err(backend)?;
            for id in remove {
                table.remove(id).map_err(backend)?;
            }
            for (id, v) in put {
                let ciphertext = seal(&self.key, id, &v)?;
                table.insert(id, ciphertext.as_slice()).map_err(backend)?;
            }
            let directory = Zeroizing::new(encode(&cat)?);
            let ciphertext = seal(&self.key, 1, &directory)?;
            table.insert(1, ciphertext.as_slice()).map_err(backend)?;
        }
        tx.commit().map_err(backend)?;
        self.cat = cat;
        Ok(evicted)
    }
    pub fn migrate(src: &Path, dest: &Path, password: &[u8]) -> Result<()> {
        let db = redb::ReadOnlyDatabase::open(src).map_err(backend)?;
        let tx = db.begin_read().map_err(backend)?;
        let table = tx.open_table(OLD).map_err(|_| Error::Version)?;
        let mut rows = vec![];
        for pair in table.iter().map_err(backend)? {
            let (k, v) = pair.map_err(backend)?;
            let k = k.value();
            let v = v.value();
            if k == COOKIES {
                serde_json::from_slice::<cookies::Jar>(v).map_err(backend)?;
            } else if k.starts_with("origin ") {
                if !serde_json::from_slice::<Bucket>(v)
                    .map_err(backend)?
                    .permissions
                    .is_empty()
                {
                    return Err(Error::Security);
                }
            } else {
                return Err(Error::Version);
            }
            rows.push((k.to_owned(), v.to_vec()));
        }
        let mut dst = Self::open(dest, password, true)?;
        dst.save(rows, None, None, usize::MAX, &files::Handles::default())?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authenticated_roundtrip_and_wrong_slot_rejection() {
        let key = Zeroizing::new(random().unwrap());
        let v = seal(&key, 8, b"hello").unwrap();
        assert_eq!(&**unseal(&key, 8, &v).unwrap(), b"hello");
        assert!(unseal(&key, 9, &v).is_err());
        let mut damaged = v;
        damaged[25] ^= 1;
        assert!(unseal(&key, 8, &damaged).is_err());
    }
}
