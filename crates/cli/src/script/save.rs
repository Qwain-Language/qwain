//! One user-selected destination in a trusted directory. Writers of the same
//! name reserve the same sibling before comparing the bytes they read. This
//! coordinates Qwain writers. Other programs need to leave the directory alone.
use super::{is_original_output_dir, open_output_dir, reserved_name};
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, &'static str>;
type PublishResult = std::result::Result<(), String>;

// Keep the stable diagnostic first. A platform code helps distinguish a
// failed open from a failed replacement without exposing a path or file data.
fn publication_error(code: &str, error: std::io::Error) -> String {
    let Some(number) = error.raw_os_error() else {
        return code.to_owned();
    };
    let detail = format!("{code} os_error={number} kind={:?}", error.kind());
    #[cfg(windows)]
    if matches!(number, 5 | 32 | 33) {
        let hint = if code == "save.replace" {
            "Check permissions and close open readers. FileShare.Delete may help on NTFS."
        } else {
            "Check write permissions and whether other open handles allow writes."
        };
        return format!("{detail}  {hint}");
    }
    detail
}

pub(super) struct Target<'a> {
    pub(super) path: &'a str,
    dir: &'a Path,
    held: File,
    temp: PathBuf,
    original: Original,
}

enum Original {
    Missing,
    Unread,
    Read(Vec<u8>),
    Changed,
}

fn regular(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.is_file() && !meta.is_symlink()
}

fn exists(path: &str) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !regular(&meta) => Err("save.not_file"),
        Ok(meta) if meta.permissions().readonly() => Err("save.read_only"),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err("save.inspect"),
    }
}

impl<'a> Target<'a> {
    pub(super) fn grant(path: &'a str) -> Result<Self> {
        let target = Path::new(path);
        // Windows treats "C:name" as relative to the per-drive current
        // directory. Never resolve a grant against that hidden state.
        #[cfg(windows)]
        if matches!(
            target.components().next(),
            Some(std::path::Component::Prefix(_))
        ) && !target.is_absolute()
        {
            return Err("save.name");
        }
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("save.name")?;
        // Reserve dot-prefixed staging names for the host. Also reject
        // device names, alternate streams and trailing Windows aliases.
        if !path.ends_with(name)
            || name.len() > 200
            || !name.starts_with(char::is_alphanumeric)
            || name.ends_with(['.', ' '])
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || " ._-".contains(c))
            || reserved_name(name)
        {
            return Err("save.name");
        }
        let dir = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let held = open_output_dir(dir).map_err(|_| "save.directory")?;
        let temp = dir.join(format!(".qwain-{name}.pending"));
        let mut grant = Self {
            path,
            dir,
            held,
            temp,
            original: Original::Missing,
        };
        grant.directory()?;
        if exists(path)? {
            grant.original = Original::Unread;
        }
        Ok(grant)
    }

    fn directory(&self) -> Result<()> {
        if is_original_output_dir(self.dir, &self.held).unwrap_or(false) {
            Ok(())
        } else {
            Err("save.directory")
        }
    }

    pub(super) fn check_input(&self) -> Result<()> {
        self.directory()?;
        let expected = !matches!(self.original, Original::Missing);
        if exists(self.path)? == expected {
            Ok(())
        } else {
            Err("save.changed")
        }
    }

    pub(super) fn observe(&mut self, data: impl AsRef<[u8]>) {
        let bytes = data.as_ref();
        match &self.original {
            Original::Unread => self.original = Original::Read(bytes.to_owned()),
            Original::Read(before) if before == bytes => {}
            _ => self.original = Original::Changed,
        }
    }

    pub(super) fn check(&self, requested: &str) -> Result<()> {
        if requested != self.path {
            return Err("effect.save_denied");
        }
        match self.original {
            Original::Missing | Original::Read(_) => Ok(()),
            Original::Unread => Err("save.read_required"),
            Original::Changed => Err("save.changed"),
        }
    }

    fn compare(&self, before: &[u8]) -> PublishResult {
        // Reopening with write permission also checks the destination's
        // access rules. Never truncate or write through its existing inode.
        let current = File::options()
            .read(true)
            .write(true)
            .open(self.path)
            .map_err(|e| publication_error("save.access", e))?;
        if !regular(&current.metadata().map_err(|_| "save.inspect")?) {
            return Err("save.not_file".into());
        }
        let mut bytes = Vec::new();
        current
            .take(before.len() as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "save.read")?;
        if bytes != before {
            return Err("save.changed".into());
        }
        Ok(())
    }

    pub(super) fn publish(&self, requested: &str, data: impl AsRef<[u8]>) -> PublishResult {
        self.stage(requested, data.as_ref(), |_| Err("save.publish"))
    }

    pub(super) fn publish_package(&self, text: &str) -> PublishResult {
        if !matches!(self.original, Original::Missing) {
            return Err("save.exists".into());
        }
        self.stage(self.path, text.as_bytes(), |_error| {
            // Windows exFAT cannot link the staged file. Keep the reservation
            // while writing a new, exclusively opened name. Program saves
            // still require atomic publication and never take this path.
            #[cfg(windows)]
            {
                self.package_link_error(_error, text)
            }
            #[cfg(not(windows))]
            Err("save.publish")
        })
    }

    #[cfg(windows)]
    fn package_link_error(&self, error: std::io::Error, text: &str) -> Result<()> {
        const ERROR_INVALID_FUNCTION: i32 = 1;
        const ERROR_NOT_SUPPORTED: i32 = 50;
        if !matches!(
            error.raw_os_error(),
            Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED)
        ) {
            return Err("save.publish");
        }
        self.check_input()?;
        let mut file = exclusive_new(self.path)?;
        file.write_all(text.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| "deps.incomplete_write")
    }

    fn stage(
        &self,
        requested: &str,
        data: &[u8],
        link_error: impl FnOnce(std::io::Error) -> Result<()>,
    ) -> PublishResult {
        self.check(requested)?;
        self.directory()?;
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&self.temp).map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => "save.busy",
            _ => "save.stage",
        })?;
        let mut pending = Pending {
            owner: self,
            moved: false,
        };
        let written = output.write_all(data).and_then(|_| output.sync_all());
        drop(output);
        written.map_err(|_| "save.write")?;

        self.check_input()?;
        if let Original::Read(before) = &self.original {
            self.compare(before)?;
            fs::rename(&self.temp, self.path).map_err(|e| publication_error("save.replace", e))?;
            // Another writer may already own the staging name.
            pending.moved = true;
        } else {
            // A new name never overwrites a file that arrived meanwhile.
            if let Err(e) = fs::hard_link(&self.temp, self.path) {
                if e.kind() == ErrorKind::AlreadyExists {
                    return Err("save.changed".into());
                }
                return link_error(e).map_err(str::to_owned);
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn exclusive_new(path: &str) -> Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path)
        .map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => "save.changed",
            _ => "save.publish",
        })
}

struct Pending<'a> {
    owner: &'a Target<'a>,
    moved: bool,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if !self.moved && self.owner.directory().is_ok() {
            // Once the link exists the save succeeded, even if cleanup fails.
            // A leftover staging file blocks the next writer.
            let _ = fs::remove_file(&self.owner.temp);
        }
    }
}
