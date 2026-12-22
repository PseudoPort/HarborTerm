//! Files on this computer, in the same form as the ones on a host. The calls
//! can block.

use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::files::check_name;
use crate::{Entry, Error, Folder, Kind};

/// An empty path is the home folder.
pub fn list(path: &str) -> Result<Folder, Error> {
    let path = match path {
        "" => std::env::home_dir().unwrap_or_else(|| PathBuf::from("/")),
        path => PathBuf::from(path),
    };
    let path = explain(&path, std::path::absolute(&path))?;
    let mut entries = Vec::new();
    for item in explain(&path, fs::read_dir(&path))? {
        let item = explain(&path, item)?;
        // Without a name that can be written down, we could not find it again.
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        // This follows a link.
        entries.push(entry(name, fs::metadata(item.path()).ok().as_ref()));
    }
    let parent = path.parent().map(text);
    Ok(Folder::new(text(&path), parent, entries))
}

pub fn create_folder(folder: &str, name: &str) -> Result<(), Error> {
    check_name(name)?;
    let path = Path::new(folder).join(name);
    explain(&path, fs::create_dir(&path))
}

fn entry(name: String, metadata: Option<&Metadata>) -> Entry {
    Entry {
        name,
        kind: match metadata {
            Some(metadata) if metadata.is_dir() => Kind::Folder,
            Some(metadata) if metadata.is_file() => Kind::File,
            _ => Kind::Other,
        },
        size: metadata.map_or(0, Metadata::len),
        changed: metadata.and_then(changed),
        rights: None,
    }
}

/// Seconds since 1970.
pub(crate) fn changed(metadata: &Metadata) -> Option<u64> {
    let time = metadata.modified().ok()?;
    Some(time.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

pub(crate) fn explain<T>(path: &Path, result: io::Result<T>) -> Result<T, Error> {
    result.map_err(|error| Error::Path {
        path: text(path),
        reason: match error.kind() {
            io::ErrorKind::NotFound => "There is no such file or folder.".into(),
            io::ErrorKind::PermissionDenied => "This computer does not allow it.".into(),
            io::ErrorKind::AlreadyExists => "This name is already taken.".into(),
            io::ErrorKind::StorageFull => "The disk is full.".into(),
            _ => error.to_string(),
        },
    })
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
