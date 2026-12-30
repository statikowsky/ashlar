//! The files of blocks for other apps: the user saves one, or drags it out of
//! the window.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::api::FileError;
use crate::engine::{Engine, Event, Shared};
use crate::originals::{Original, mark_as_download};
use crate::view::BlockJob;

impl Engine {
    /// Asks for the original of a block, and for its name: the answer is
    /// [`Event::Original`].
    pub fn find_original(&self, job: BlockJob) {
        self.in_background(move |shared| {
            let file = shared.full_block(&job);
            let file = file.and_then(|block| block.file.ok_or(FileError::Gone));
            let file = file.map_err(reason);
            (shared.sink)(Event::Original {
                block: job.id,
                file,
            });
        });
    }

    /// Puts the file at a place that the user selected: the answer is
    /// [`Event::Saved`]. A file that is there goes away.
    pub fn save_file(&self, file: Original, to: PathBuf) {
        self.shared.open_changes.fetch_add(1, Ordering::AcqRel);
        self.in_background(move |shared| {
            let result = shared.save_file(&file, &to).map_err(reason);
            shared.open_changes.fetch_sub(1, Ordering::AcqRel);
            (shared.sink)(Event::Saved(result.map(|()| to)));
        });
    }

    /// Makes a file with its real name, which another app can take: the
    /// answer is [`Event::Lent`]. Without `downloads`, it only looks on this
    /// computer. A new call stops the download before it.
    pub fn lend_file(&self, job: BlockJob, downloads: bool) {
        let number = self.shared.lent.fetch_add(1, Ordering::Relaxed) + 1;
        self.in_background(move |shared| {
            let goes_on = || shared.lent.load(Ordering::Relaxed) == number;
            let file = shared.lend_file(&job, downloads, goes_on);
            if goes_on() {
                let file = file.map_err(reason);
                (shared.sink)(Event::Lent {
                    block: job.id,
                    file,
                });
            }
        });
    }
}

fn reason(error: FileError) -> String {
    match error {
        FileError::Gone => "This file is not on Are.na now".into(),
        FileError::Network(error) => format!("The file did not arrive: {error}"),
        FileError::Disk(error) => format!("The file is not saved: {error}"),
        FileError::Stopped => "The file is not saved".into(),
    }
}

impl Shared {
    fn save_file(&self, file: &Original, to: &Path) -> Result<(), FileError> {
        let session = self.store.session();
        let goes_on = || self.store.session() == session;
        let from = self.fetch_file(file, goes_on, |_| ())?;
        // After a sign-out, a private file must not go to another place.
        if !goes_on() {
            return Err(FileError::Stopped);
        }
        // A copy to itself would empty the file.
        if is_same(&from, to) {
            return Ok(());
        }
        if let Err(error) = copy(&from, to) {
            let _ = fs::remove_file(to);
            return Err(error.into());
        }
        Ok(())
    }

    fn lend_file(
        &self,
        job: &BlockJob,
        downloads: bool,
        goes_on: impl Fn() -> bool,
    ) -> Result<Option<PathBuf>, FileError> {
        let block = match (self.local_block(job), downloads) {
            (Some(block), _) => block,
            (None, true) => self.full_block(job)?,
            (None, false) => return Ok(None),
        };
        let file = block.file.ok_or(FileError::Gone)?;
        // This file belongs to the user, and it has its name.
        if let Some(path) = self.local_original(&file.url) {
            return Ok(Some(path));
        }
        if !downloads && !self.has_file(&file) {
            return Ok(None);
        }
        let from = self.fetch_file(&file, goes_on, |_| ())?;
        // The file that Ashlar opens is read-only, and a copy of it is too.
        // Thus another app gets a normal one.
        let dir = from.parent().ok_or(FileError::Gone)?.with_extension("copy");
        let to = dir.join(file.file_name());
        let size = |path: &Path| fs::metadata(path).map(|data| data.len()).ok();
        if size(&to) != size(&from) {
            let session = self.store.session();
            fs::create_dir_all(&dir)?;
            copy(&from, &to)?;
            if self.store.session() != session {
                let _ = fs::remove_dir_all(&dir);
                return Err(FileError::Stopped);
            }
        }
        Ok(Some(to))
    }
}

/// A normal file with the mark of a download, as from a browser.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    // The user agreed to replace it. An old one can be read-only.
    match fs::remove_file(to) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    fs::copy(from, to)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(to, fs::Permissions::from_mode(0o644))?;
    }
    mark_as_download(to);
    Ok(())
}

fn is_same(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |path| fs::metadata(path).map(|data| (data.dev(), data.ino()));
        matches!((id(a), id(b)), (Ok(a), Ok(b)) if a == b)
    }
    #[cfg(not(unix))]
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}
