//! Where the Save as dialogs open: the folder the last one ended in, which the
//! window remembers (`Settings::last_save_folder`) and hands each command, and
//! the downloads folder when that folder is gone or nothing was saved yet.

use std::path::{Path, PathBuf};

use crate::backend::Event;

/// The folder a Save as dialog opens in. Asked inside the blocking task that
/// shows the dialog, since a folder on an unplugged or network drive can take
/// a while to answer.
pub(super) fn start_folder(remembered: Option<&Path>) -> Option<PathBuf> {
    remembered
        .filter(|folder| folder.is_dir())
        .map(Path::to_path_buf)
        .or_else(|| {
            directories::UserDirs::new().and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
        })
}

/// The folder to remember for a file the person chose to save as.
pub(super) fn folder_of(target: &Path) -> Option<PathBuf> {
    target
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

/// Tells the window where a Save as dialog ended, so the next one opens there.
pub(super) fn remember(
    events: &std::sync::mpsc::Sender<Event>,
    waker: &crate::backend::Waker,
    folder: PathBuf,
) {
    let _ = events.send(Event::SaveFolderUsed(folder));
    waker.wake();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_opens_in_the_remembered_folder_while_it_exists() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            start_folder(Some(root.path())).as_deref(),
            Some(root.path())
        );
    }

    #[test]
    fn a_folder_that_is_gone_or_a_file_gives_way_to_the_downloads_folder() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("file.txt");
        std::fs::write(&file, b"x").unwrap();
        let downloads = start_folder(None);
        assert_eq!(start_folder(Some(&root.path().join("gone"))), downloads);
        assert_eq!(start_folder(Some(&file)), downloads);
    }

    #[test]
    fn the_folder_to_remember_is_where_the_file_was_saved() {
        let target = Path::new("D:/PDFs/report.pdf");
        assert_eq!(folder_of(target), Some(PathBuf::from("D:/PDFs")));
        assert_eq!(folder_of(Path::new("report.pdf")), None);
    }
}
