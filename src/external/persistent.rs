//! Opt-in grants. Only the encrypted storage profile holds durable references.
//! Tab handles and OS handles are never serialized.
use super::*;
use cap_fs_ext::MetadataExt;
use std::{io::SeekFrom, path::PathBuf};
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    created: Option<u128>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Saved {
    path: PathBuf,
    folder: bool,
    access: Access,
    file: Identity,
}
#[derive(Debug)]
pub struct Summary {
    pub id: String,
    pub label: String,
    pub folder: bool,
    pub access: Access,
}
impl Saved {
    pub(crate) fn summary(&self, id: String) -> Summary {
        Summary {
            id,
            label: self
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            folder: self.folder,
            access: self.access,
        }
    }
}
fn fingerprint(target: &Target) -> Result<Identity> {
    let m = match target {
        Target::File(f) => cap_std::fs::File::from_std(f.try_clone().map_err(backend)?).metadata(),
        Target::Folder(d) => d.dir_metadata(),
    }
    .map_err(backend)?;
    if m.ino() == 0 || (m.is_file() && m.nlink() != 1) {
        return Err(Error::Security);
    }
    let created = m
        .created()
        .ok()
        .and_then(|t| t.into_std().duration_since(UNIX_EPOCH).ok())
        .map(|t| t.as_nanos());
    Ok(Identity {
        device: m.dev(),
        inode: m.ino(),
        created,
    })
}
impl Broker {
    /// Call only after a separate "allow on future visits" decision in trusted UI.
    pub fn remember(
        &mut self,
        storage: &mut Storage,
        scope: &Batch,
        h: Handle,
        consent: bool,
    ) -> Result<String> {
        let k = identity(scope, consent)?;
        if self.query(scope, h, Access::Read) != Permission::Granted {
            return Err(Error::Security);
        }
        let g = self.grants.get_mut(&h).ok_or(Error::Security)?;
        if g.saved.is_some() {
            return Err(Error::State);
        }
        let folder = matches!(&g.target, Target::Folder(_));
        check_path(&g.path, folder)?;
        let saved = Saved {
            path: g.path.canonicalize().map_err(backend)?,
            access: g.access,
            folder,
            file: fingerprint(&g.target)?,
        };
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(backend)?;
        let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        storage.permission(&k, &id, Some(Some(saved)))?;
        g.saved = Some(id.clone());
        Ok(id)
    }
    /// The user previously authorized this exact object for this origin.
    /// Reopen with the approved mode, then check identity on the retained handle.
    pub fn restore(&mut self, storage: &mut Storage, scope: &Batch, id: &str) -> Result<Handle> {
        let k = identity(scope, true)?;
        let saved = storage.permission(&k, id, None)?.ok_or(Error::Security)?;
        let h = if saved.folder {
            self.grant_folder(scope, &saved.path, saved.access, true)?
        } else {
            self.grant_file(scope, &saved.path, saved.access, true)?
        };
        let g = self.grants.get_mut(&h).ok_or(Error::Security)?;
        if !fingerprint(&g.target).is_ok_and(|f| f == saved.file) {
            self.revoke(h);
            return Err(Error::Security);
        }
        g.saved = Some(id.into());
        Ok(h)
    }
    pub fn forget(&mut self, storage: &mut Storage, scope: &Batch, id: &str) -> Result<bool> {
        let k = identity(scope, true)?;
        let old = storage.permission(&k, id, Some(None))?;
        self.grants
            .retain(|_, g| g.partition != k || g.saved.as_deref() != Some(id));
        Ok(old.is_some())
    }
    pub fn clear_site(&mut self, storage: &mut Storage, top: Option<&str>) -> Result<()> {
        let prefix = top
            .map(url)
            .transpose()?
            .map(|v| format!("origin {} ", site(&v)));
        storage.clear(top)?;
        self.grants
            .retain(|_, g| prefix.as_ref().is_some_and(|s| !g.partition.starts_with(s)));
        Ok(())
    }
    /// Recheck permissions on each chunk. Large selected files need not fit in memory.
    pub fn read_at(
        &mut self,
        scope: &Batch,
        h: Handle,
        offset: u64,
        limit: usize,
    ) -> Result<Vec<u8>> {
        if limit > 8 * MIB {
            return Err(Error::Quota);
        }
        let Target::File(f) = self.target(scope, h, Access::Read)? else {
            return Err(Error::Type);
        };
        f.seek(SeekFrom::Start(offset)).map_err(backend)?;
        let mut out = vec![];
        f.take(limit as u64)
            .read_to_end(&mut out)
            .map_err(backend)?;
        Ok(out)
    }
    pub fn write_at(&mut self, scope: &Batch, h: Handle, offset: u64, data: &[u8]) -> Result<()> {
        if data.len() > 8 * MIB {
            return Err(Error::Quota);
        }
        let Target::File(f) = self.target(scope, h, Access::ReadWrite)? else {
            return Err(Error::Type);
        };
        if offset > f.metadata().map_err(backend)?.len() {
            return Err(Error::Data);
        }
        f.seek(SeekFrom::Start(offset)).map_err(backend)?;
        f.write_all(data).map_err(backend)?;
        f.sync_data().map_err(backend)
    }
    pub fn entries(
        &mut self,
        scope: &Batch,
        h: Handle,
        path: &[&str],
    ) -> Result<Vec<(String, bool)>> {
        let Target::Folder(root) = self.target(scope, h, Access::Read)? else {
            return Err(Error::Type);
        };
        let mut dir = root.try_clone().map_err(backend)?;
        if path.len() > 32 {
            return Err(Error::Quota);
        }
        for part in path {
            component(part)?;
            dir = dir.open_dir_nofollow(part).map_err(|_| Error::Security)?
        }
        let mut out = vec![];
        for e in dir.entries().map_err(backend)? {
            let e = e.map_err(backend)?;
            let Ok(name) = e.file_name().into_string() else {
                continue;
            };
            if component(&name).is_err() {
                continue;
            }
            let t = e.file_type().map_err(backend)?;
            if t.is_dir() || t.is_file() {
                out.push((name, t.is_dir()))
            }
            if out.len() > 100_000 {
                return Err(Error::Quota);
            }
        }
        out.sort();
        Ok(out)
    }
}
