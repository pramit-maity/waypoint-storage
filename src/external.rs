//! Grants belong to trusted browser UI. No path-taking command is available to scripts.
use super::*;
mod persistent;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
pub(super) use persistent::Saved;
pub use persistent::Summary;
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    path::Path,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Access {
    Read,
    ReadWrite,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Permission {
    Granted,
    Prompt,
    Denied,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Handle([u8; 16]);
enum Target {
    File(File),
    Folder(Dir),
}
struct Grant {
    partition: String,
    tab: u64,
    access: Access,
    target: Target,
    path: std::path::PathBuf,
    saved: Option<String>,
}
#[derive(Default)]
pub struct Broker {
    grants: BTreeMap<Handle, Grant>,
}
pub(super) fn identity(scope: &Batch, activation: bool) -> Result<String> {
    let c = Context::new(scope, now())?;
    c.secure()?;
    if !activation
        || !scope.ops.is_empty()
        || c.third
        || scope
            .top
            .as_ref()
            .is_some_and(|t| url(t).is_ok_and(|u| u.origin() != c.page.origin()))
    {
        return Err(Error::Security);
    }
    Ok(c.key)
}
fn component(n: &str) -> Result<()> {
    let base = n
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if n.is_empty()
        || n.len() > 255
        || n.ends_with(['.', ' '])
        || n.chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || matches!(
            base.as_str(),
            "AUX" | "CON" | "PRN" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
        )
        || ["COM", "LPT"].iter().any(|p| {
            base.strip_prefix(p).is_some_and(|d| {
                matches!(
                    d,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    {
        return Err(Error::Security);
    }
    Ok(())
}
fn check_path(path: &Path, folder: bool) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(backend)?;
    if !path.is_absolute() || (folder && !m.is_dir()) || (!folder && !m.is_file()) || m.is_symlink()
    {
        return Err(Error::Security);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(Error::Security);
        }
    }
    Ok(())
}
fn parent(dir: &Dir, path: &[&str]) -> Result<(Dir, String)> {
    if path.len() > 32 {
        return Err(Error::Quota);
    }
    let (file, dirs) = path.split_last().ok_or(Error::Type)?;
    for n in path {
        component(n)?
    }
    let mut current = dir.try_clone().map_err(backend)?;
    for part in dirs {
        current = current
            .open_dir_nofollow(part)
            .map_err(|_| Error::Security)?
    }
    Ok((current, file.to_string()))
}
fn data(file: impl Read) -> Result<Vec<u8>> {
    let mut out = vec![];
    file.take((32 * MIB + 1) as u64)
        .read_to_end(&mut out)
        .map_err(backend)?;
    if out.len() > 32 * MIB {
        return Err(Error::Quota);
    }
    Ok(out)
}
impl Broker {
    fn insert(
        &mut self,
        scope: &Batch,
        partition: String,
        access: Access,
        target: Target,
        path: &Path,
    ) -> Result<Handle> {
        if self.grants.len() >= 256 {
            return Err(Error::Quota);
        }
        let mut h = Handle([0; 16]);
        getrandom::fill(&mut h.0).map_err(backend)?;
        if self.grants.contains_key(&h) {
            return Err(Error::State);
        }
        self.grants.insert(
            h,
            Grant {
                partition,
                tab: scope.tab,
                access,
                target,
                path: path.to_owned(),
                saved: None,
            },
        );
        Ok(h)
    }
    /// Trusted host supplies an absolute path only after an explicit selection.
    pub fn grant_file(
        &mut self,
        scope: &Batch,
        path: &Path,
        access: Access,
        activated: bool,
    ) -> Result<Handle> {
        let k = identity(scope, activated)?;
        check_path(path, false)?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(access == Access::ReadWrite)
            .open(path)
            .map_err(backend)?;
        if !file.metadata().map_err(backend)?.is_file() {
            return Err(Error::Security);
        }
        self.insert(scope, k, access, Target::File(file), path)
    }
    pub fn grant_folder(
        &mut self,
        scope: &Batch,
        path: &Path,
        access: Access,
        activated: bool,
    ) -> Result<Handle> {
        let k = identity(scope, activated)?;
        check_path(path, true)?;
        if path.canonicalize().map_err(backend)?.parent().is_none() {
            return Err(Error::Security);
        }
        let dir = Dir::open_ambient_dir(path, cap_std::ambient_authority()).map_err(backend)?;
        self.insert(scope, k, access, Target::Folder(dir), path)
    }
    #[cfg(windows)]
    pub fn pick(
        &mut self,
        scope: &Batch,
        folder: bool,
        access: Access,
        activated: bool,
    ) -> Result<Handle> {
        identity(scope, activated)?;
        let origin = url(&scope.url)?.origin().ascii_serialization();
        let what = if access == Access::ReadWrite {
            "read and write"
        } else {
            "read"
        };
        let dialog =
            rfd::FileDialog::new().set_title(format!("Allow {origin} to {what} the selection"));
        let path = if folder {
            dialog.pick_folder()
        } else {
            dialog.pick_file()
        }
        .ok_or(Error::Abort)?;
        if access == Access::ReadWrite
            && rfd::MessageDialog::new()
                .set_title("Allow write access?")
                .set_description(format!(
                    "Allow {origin} to write to {} for this tab?",
                    path.display()
                ))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                != rfd::MessageDialogResult::Yes
        {
            return Err(Error::Security);
        }
        if folder {
            self.grant_folder(scope, &path, access, true)
        } else {
            self.grant_file(scope, &path, access, true)
        }
    }
    pub fn query(&self, scope: &Batch, h: Handle, access: Access) -> Permission {
        let Ok(k) = identity(scope, true) else {
            return Permission::Denied;
        };
        let Some(g) = self.grants.get(&h) else {
            return Permission::Denied;
        };
        if g.tab != scope.tab || g.partition != k {
            return Permission::Denied;
        }
        if access == Access::ReadWrite && g.access == Access::Read {
            Permission::Prompt
        } else {
            Permission::Granted
        }
    }
    fn target(&mut self, scope: &Batch, h: Handle, access: Access) -> Result<&mut Target> {
        if self.query(scope, h, access) != Permission::Granted {
            return Err(Error::Security);
        }
        Ok(&mut self.grants.get_mut(&h).ok_or(Error::Security)?.target)
    }
    pub fn read(&mut self, scope: &Batch, h: Handle, path: &[&str]) -> Result<Vec<u8>> {
        match self.target(scope, h, Access::Read)? {
            Target::File(f) if path.is_empty() => {
                f.rewind().map_err(backend)?;
                data(f)
            }
            Target::Folder(dir) => {
                let (dir, name) = parent(dir, path)?;
                if !dir.symlink_metadata(&name).map_err(backend)?.is_file() {
                    return Err(Error::Security);
                }
                let mut options = OpenOptions::new();
                options.read(true).follow(FollowSymlinks::No);
                let file = dir
                    .open_with(&name, &options)
                    .map_err(|_| Error::Security)?;
                let metadata = file.metadata().map_err(backend)?;
                if !metadata.is_file() {
                    return Err(Error::Security);
                }
                {
                    use cap_fs_ext::MetadataExt;
                    if metadata.nlink() != 1 {
                        return Err(Error::Security);
                    }
                }
                data(file)
            }
            _ => Err(Error::Type),
        }
    }
    /// Existing files require direct selection. Folder writes only create new children.
    pub fn write(&mut self, scope: &Batch, h: Handle, path: &[&str], bytes: &[u8]) -> Result<()> {
        if bytes.len() > 32 * MIB {
            return Err(Error::Quota);
        }
        match self.target(scope, h, Access::ReadWrite)? {
            Target::File(f) if path.is_empty() => {
                f.rewind().map_err(backend)?;
                f.write_all(bytes).map_err(backend)?;
                f.set_len(bytes.len() as u64).map_err(backend)?;
                f.sync_data().map_err(backend)
            }
            Target::Folder(dir) => {
                let (dir, name) = parent(dir, path)?;
                let mut options = OpenOptions::new();
                options
                    .write(true)
                    .create_new(true)
                    .follow(FollowSymlinks::No);
                let mut f = dir.open_with(&name, &options).map_err(backend)?;
                f.write_all(bytes).map_err(backend)?;
                f.sync_data().map_err(backend)
            }
            _ => Err(Error::Type),
        }
    }
    pub fn revoke(&mut self, h: Handle) -> bool {
        self.grants.remove(&h).is_some()
    }
    pub fn close_tab(&mut self, tab: u64) {
        self.grants.retain(|_, g| g.tab != tab)
    }
    pub fn clear(&mut self) {
        self.grants.clear()
    }
}
