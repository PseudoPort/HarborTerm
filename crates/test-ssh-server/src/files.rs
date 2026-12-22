//! SFTP for one folder. It behaves like OpenSSH where the app can notice it.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use russh_sftp::extensions::{POSIX_RENAME, PosixRenameExtension};
use russh_sftp::protocol::{
    Attrs, Data, File as Item, FileAttributes, Handle, Name, OpenFlags, Packet, SftpHandle, Status,
    StatusCode, Version,
};
use sha2::{Digest, Sha256};

pub struct Files {
    folder: PathBuf,
    last: u32,
    open: HashMap<SftpHandle, Open>,
}

enum Open {
    File(File),
    Folder(VecDeque<Item>),
}

type Answer<T> = Result<T, StatusCode>;

/// `/srv/a` on the host is `srv/a` in our folder, and nothing leads out of it.
fn inside(folder: &Path, path: &str) -> PathBuf {
    let mut place = PathBuf::new();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(name) => place.push(name),
            Component::ParentDir => {
                place.pop();
            }
            _ => {}
        }
    }
    folder.join(place)
}

/// The path comes in the quotes of a shell.
pub fn checksum(folder: &Path, quoted: &str) -> Option<String> {
    let path = quoted
        .strip_prefix('\'')?
        .strip_suffix('\'')?
        .replace(r"'\''", "'");
    let mut hash = Sha256::new();
    if path != "/dev/null" {
        let mut file = File::open(inside(folder, &path)).ok()?;
        let mut block = vec![0; 1 << 20];
        loop {
            match file.read(&mut block).ok()? {
                0 => break,
                count => hash.update(&block[..count]),
            }
        }
    }
    Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn code(error: io::Error) -> StatusCode {
    match error.kind() {
        io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

fn done(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en-US".into(),
    }
}

impl Files {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            last: 0,
            open: HashMap::new(),
        }
    }

    fn at(&self, path: &str) -> PathBuf {
        inside(&self.folder, path)
    }

    fn keep(&mut self, id: u32, open: Open) -> Handle {
        self.last += 1;
        let handle = SftpHandle::from(self.last.to_string());
        self.open.insert(handle.clone(), open);
        Handle { id, handle }
    }

    fn file(&mut self, handle: &SftpHandle) -> Answer<&mut File> {
        match self.open.get_mut(handle) {
            Some(Open::File(file)) => Ok(file),
            _ => Err(StatusCode::Failure),
        }
    }

    fn set(path: &Path, attrs: &FileAttributes) -> Answer<()> {
        #[cfg(unix)]
        if let Some(rights) = attrs.permissions {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(rights & 0o7777)).map_err(code)?;
        }
        let _ = (path, attrs);
        Ok(())
    }
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Answer<Version> {
        let mut version = Version::new();
        version.extensions.insert(POSIX_RENAME.into(), "1".into());
        Ok(version)
    }

    async fn open(
        &mut self,
        id: u32,
        path: String,
        flags: OpenFlags,
        attrs: FileAttributes,
    ) -> Answer<Handle> {
        let path = self.at(&path);
        let is_new = !path.exists();
        let file = OpenOptions::from(flags).open(&path).map_err(code)?;
        if is_new {
            Self::set(&path, &attrs)?;
        }
        Ok(self.keep(id, Open::File(file)))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Answer<Status> {
        self.open.remove(&handle).ok_or(StatusCode::Failure)?;
        Ok(done(id))
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Answer<Data> {
        let file = self.file(&handle)?;
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        let mut data = Vec::new();
        file.take(len.into()).read_to_end(&mut data).map_err(code)?;
        if data.is_empty() {
            return Err(StatusCode::Eof);
        }
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Answer<Status> {
        let file = self.file(&handle)?;
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        file.write_all(&data).map_err(code)?;
        Ok(done(id))
    }

    async fn stat(&mut self, id: u32, path: String) -> Answer<Attrs> {
        let metadata = fs::metadata(self.at(&path)).map_err(code)?;
        Ok(Attrs {
            id,
            attrs: (&metadata).into(),
        })
    }

    async fn lstat(&mut self, id: u32, path: String) -> Answer<Attrs> {
        let metadata = fs::symlink_metadata(self.at(&path)).map_err(code)?;
        Ok(Attrs {
            id,
            attrs: (&metadata).into(),
        })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Answer<Attrs> {
        let metadata = self.file(&handle)?.metadata().map_err(code)?;
        Ok(Attrs {
            id,
            attrs: (&metadata).into(),
        })
    }

    async fn setstat(&mut self, id: u32, path: String, attrs: FileAttributes) -> Answer<Status> {
        Self::set(&self.at(&path), &attrs)?;
        Ok(done(id))
    }

    async fn opendir(&mut self, id: u32, path: String) -> Answer<Handle> {
        let mut items = VecDeque::from([Item::dummy("."), Item::dummy("..")]);
        for item in fs::read_dir(self.at(&path)).map_err(code)? {
            let item = item.map_err(code)?;
            let metadata = item.metadata().map_err(code)?;
            let name = item.file_name().to_string_lossy().into_owned();
            items.push_back(Item::new(name, (&metadata).into()));
        }
        Ok(self.keep(id, Open::Folder(items)))
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Answer<Name> {
        let Some(Open::Folder(items)) = self.open.get_mut(&handle) else {
            return Err(StatusCode::Failure);
        };
        if items.is_empty() {
            return Err(StatusCode::Eof);
        }
        let count = items.len().min(100);
        Ok(Name {
            id,
            files: items.drain(..count).collect(),
        })
    }

    async fn realpath(&mut self, id: u32, path: String) -> Answer<Name> {
        let place = self.at(&path);
        let inside = place.strip_prefix(&self.folder).unwrap_or(Path::new(""));
        let names: Vec<_> = inside.iter().map(|name| name.to_string_lossy()).collect();
        Ok(Name {
            id,
            files: vec![Item::dummy(format!("/{}", names.join("/")))],
        })
    }

    async fn mkdir(&mut self, id: u32, path: String, _: FileAttributes) -> Answer<Status> {
        fs::create_dir(self.at(&path)).map_err(code)?;
        Ok(done(id))
    }

    async fn remove(&mut self, id: u32, path: String) -> Answer<Status> {
        fs::remove_file(self.at(&path)).map_err(code)?;
        Ok(done(id))
    }

    async fn rename(&mut self, id: u32, from: String, to: String) -> Answer<Status> {
        let to = self.at(&to);
        if to.exists() {
            return Err(StatusCode::Failure);
        }
        fs::rename(self.at(&from), to).map_err(code)?;
        Ok(done(id))
    }

    async fn extended(&mut self, id: u32, request: String, data: Vec<u8>) -> Answer<Packet> {
        if request != POSIX_RENAME {
            return Err(StatusCode::OpUnsupported);
        }
        let mut data = data.into();
        let names: PosixRenameExtension =
            russh_sftp::de::from_bytes(&mut data).map_err(|_| StatusCode::BadMessage)?;
        fs::rename(self.at(&names.oldpath), self.at(&names.newpath)).map_err(code)?;
        Ok(done(id).into())
    }
}
