//! The `folder:<name>` uploader (Folder Copy): copies the file into a
//! directory on this machine, typically a VM shared folder, as
//! `<path>/<order slug>/<file name>`. The copy is verified by sha256, an
//! existing file is never overwritten, and the result is the copy's
//! absolute path: no expiry, no extraction code, no short link.

use crate::config::Folder;
use crate::delivery::{UploadOpts, UploadResult, Uploader};
use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The prefix of an uploader name (`folder:vm`).
pub const PREFIX: &str = "folder:";

/// Bytes between progress reports.
const REPORT_EVERY: u64 = 8 * 1024 * 1024;

pub struct FolderUploader {
    name: String,
    root: PathBuf,
}

/// The shared folder must be there: an unmounted share is a config error.
pub fn check_root(name: &str, folder: &Folder) -> Result<()> {
    if folder.path.as_os_str().is_empty() {
        return Err(Error::Config(format!(
            "delivery.folder.{name}.path is empty"
        )));
    }
    if !folder.path.is_dir() {
        return Err(Error::Config(format!(
            "delivery.folder.{name}.path {} is not a directory (is the share mounted?)",
            folder.path.display()
        )));
    }
    Ok(())
}

impl FolderUploader {
    /// The uploader for `[delivery.folder.<name>]`; a path that is not an
    /// existing directory is a config error.
    pub fn new(name: &str, folder: &Folder) -> Result<Self> {
        check_root(name, folder)?;
        Ok(Self {
            name: format!("{PREFIX}{name}"),
            root: folder.path.clone(),
        })
    }

    /// The directory a copy goes into: `<path>/<first component of the
    /// object key>` (the order slug); the root itself without a key.
    fn target_dir(&self, opts: &UploadOpts) -> Result<PathBuf> {
        let Some(key) = opts.object_key.as_deref() else {
            return Ok(self.root.clone());
        };
        match key.split_once('/') {
            Some((slug, _)) if !slug.is_empty() && slug != "." && slug != ".." => {
                Ok(self.root.join(slug))
            }
            Some(_) => Err(Error::Upload(format!(
                "object key {key:?} has no usable slug"
            ))),
            None => Ok(self.root.clone()),
        }
    }
}

impl Uploader for FolderUploader {
    fn name(&self) -> &str {
        &self.name
    }

    fn upload(&self, local: &Path, opts: &UploadOpts) -> Result<UploadResult> {
        let file_name = local
            .file_name()
            .ok_or_else(|| Error::Upload(format!("{} has no file name", local.display())))?;
        let dir = self.target_dir(opts)?;
        fs::create_dir_all(&dir)
            .map_err(|e| Error::Upload(format!("cannot create {}: {e}", dir.display())))?;
        let dest = dir.join(file_name);
        let size = fs::metadata(local)
            .map_err(|e| Error::PathUnavailable(local.to_path_buf(), e))?
            .len();
        // create_new: never overwrite.
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    Error::Upload(format!(
                        "{} already exists; not overwritten",
                        dest.display()
                    ))
                } else {
                    Error::Upload(format!("cannot create {}: {e}", dest.display()))
                }
            })?;
        let copied = copy_verified(local, &mut out, &dest, size, opts);
        drop(out);
        if let Err(e) = copied {
            let _ = fs::remove_file(&dest);
            return Err(e);
        }
        opts.report(size, size);
        let url = fs::canonicalize(&dest)
            .unwrap_or(dest)
            .to_string_lossy()
            .into_owned();
        Ok(UploadResult {
            url,
            short_url: None,
            expires_at: None,
            provider: self.name.clone(),
            file_size: size,
            pwd: None,
        })
    }
}

/// Copy `local` into `out`, then read the copy back and compare sha256.
fn copy_verified(
    local: &Path,
    out: &mut File,
    dest: &Path,
    size: u64,
    opts: &UploadOpts,
) -> Result<()> {
    let fail =
        |what: &str, e: std::io::Error| Error::Upload(format!("{what} {}: {e}", dest.display()));
    let mut src = File::open(local).map_err(|e| Error::PathUnavailable(local.to_path_buf(), e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let (mut sent, mut reported) = (0u64, 0u64);
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])
            .map_err(|e| fail("cannot write", e))?;
        sent += n as u64;
        if sent - reported >= REPORT_EVERY && sent < size {
            opts.report(sent, size);
            reported = sent;
        }
    }
    out.sync_all().map_err(|e| fail("cannot flush", e))?;
    let want = hasher.finalize();
    let mut copy = File::open(dest).map_err(|e| fail("cannot read back", e))?;
    let mut check = Sha256::new();
    loop {
        let n = copy
            .read(&mut buf)
            .map_err(|e| fail("cannot read back", e))?;
        if n == 0 {
            break;
        }
        check.update(&buf[..n]);
    }
    if check.finalize() != want {
        return Err(Error::Upload(format!(
            "copy {} does not match the source (sha256 differs); removed",
            dest.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn setup() -> (tempfile::TempDir, FolderUploader, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let share = dir.path().join("share");
        fs::create_dir(&share).unwrap();
        let up = FolderUploader::new("vm", &Folder { path: share }).unwrap();
        let local = dir.path().join("p-1.zip");
        fs::write(&local, b"zip bytes").unwrap();
        (dir, up, local)
    }

    fn key(k: &str) -> UploadOpts {
        UploadOpts {
            object_key: Some(k.into()),
            progress: None,
        }
    }

    #[test]
    fn copies_into_the_slug_dir_and_reports_the_copy() {
        let (dir, up, local) = setup();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let opts = UploadOpts {
            object_key: Some("acme/p-1/20261123T000000Z/p-1.zip".into()),
            progress: Some(Arc::new(move |a, b| s.lock().unwrap().push((a, b)))),
        };
        let r = up.upload(&local, &opts).unwrap();
        let dest = fs::canonicalize(dir.path().join("share/acme/p-1.zip")).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"zip bytes");
        assert_eq!(up.name(), "folder:vm");
        assert_eq!(r.url, dest.to_string_lossy());
        assert_eq!(r.provider, "folder:vm");
        assert_eq!((r.short_url, r.expires_at, r.pwd), (None, None, None));
        assert_eq!(r.file_size, 9);
        assert_eq!(*seen.lock().unwrap(), [(9, 9)]);
    }

    #[test]
    fn an_existing_destination_is_refused_and_left_alone() {
        let (dir, up, local) = setup();
        let dest = dir.path().join("share/acme/p-1.zip");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"older").unwrap();
        let err = up.upload(&local, &key("acme/p-1/t/p-1.zip")).unwrap_err();
        assert_eq!(err.code(), "upload");
        assert!(
            err.to_string().contains(&dest.display().to_string()),
            "{err}"
        );
        assert_eq!(fs::read(&dest).unwrap(), b"older");
    }

    #[test]
    fn a_missing_path_is_a_config_error() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder {
            path: dir.path().join("not-mounted"),
        };
        let err = FolderUploader::new("vm", &folder).err().unwrap();
        assert_eq!(err.code(), "config");
        assert!(err.to_string().contains("not-mounted"), "{err}");
        assert_eq!(
            check_root("vm", &Folder::default()).unwrap_err().code(),
            "config"
        );
    }

    #[test]
    fn a_key_with_a_dot_dot_slug_is_refused() {
        let (_dir, up, local) = setup();
        let err = up.upload(&local, &key("../p-1.zip")).unwrap_err();
        assert_eq!(err.code(), "upload");
    }

    #[test]
    fn a_mismatching_copy_is_detected() {
        let (dir, _up, local) = setup();
        let dest = dir.path().join("share/bad.zip");
        // A destination that already holds stray bytes stands in for a bad write.
        fs::write(&dest, b"X").unwrap();
        let mut out = OpenOptions::new().append(true).open(&dest).unwrap();
        let err = copy_verified(&local, &mut out, &dest, 9, &key("a/b")).unwrap_err();
        assert!(err.to_string().contains("sha256"), "{err}");
    }
}
