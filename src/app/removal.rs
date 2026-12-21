//! Deleting a removed account's files off the window's thread.
//!
//! Once its worker has unlinked (`Event::AccountRemoved`), the account leaves
//! the list at once. Stopping its worker, deleting its folders (the media
//! cache can hold gigabytes) and its archive key (a keyring that may ask)
//! take seconds, which the window must not wait through, so a thread of its
//! own does them. The roster names the removal before anything is deleted
//! (`AccountRoster::removing`), so a deletion that fails, or that quitting
//! cuts short, runs again at the next start instead of leaving the account's
//! session, archive and key behind.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use crate::backend::{Backend, Waker};
use crate::model::AccountId;
use crate::paths::AccountDirs;
use crate::settings::AccountRoster;

use super::App;

/// One removal's outcome: the account and why its files are not all gone.
type Outcome = (AccountId, Result<(), String>);

/// The removals whose files a thread is deleting.
pub(crate) struct Removals {
    done: mpsc::Sender<Outcome>,
    finished: mpsc::Receiver<Outcome>,
}

impl Default for Removals {
    fn default() -> Self {
        let (done, finished) = mpsc::channel();
        Self { done, finished }
    }
}

impl Removals {
    /// Stops `backend`, when the account still has one, and deletes the
    /// account's files and archive key, on a thread of its own. Nothing is
    /// deleted before `files` has written what it holds and the roster at
    /// `roster` names this removal on the disk.
    pub(crate) fn start(
        &self,
        backend: Option<Backend>,
        dirs: AccountDirs,
        key: Option<String>,
        files: Arc<fastframe_file::Writer>,
        roster: PathBuf,
        waker: Waker,
    ) {
        let done = self.done.clone();
        let id = dirs.id.clone();
        let started = std::thread::Builder::new()
            .name("multizap-account-removal".into())
            .spawn(move || {
                if let Some(mut backend) = backend {
                    backend.shutdown();
                }
                // The writer's flush says only that nothing waits any more,
                // not that the write went through: one that failed leaves the
                // older file. So the file itself is read back.
                let result = if files.flush(fastframe_file::FLUSH_TIMEOUT)
                    && written_down(&roster, &dirs.id)
                {
                    crate::account::delete_files(&dirs, key.as_deref())
                        .map_err(|error| error.to_string())
                } else {
                    // Deleting now could leave the account listed with its
                    // files gone, or lose the record a deletion cut short
                    // resumes from. The removal stays pending for next time.
                    Err("the list of accounts could not be saved".to_owned())
                };
                let _ = done.send((dirs.id, result));
                waker.wake();
            });
        if let Err(error) = started {
            log::warn!("could not start removing an account's files: {error}");
            let _ = self.done.send((id, Err(error.to_string())));
        }
    }
}

/// Whether the roster file at `path` takes `id` off the list of accounts and
/// names its removal, so the account cannot come back listed with its files
/// gone, and a deletion cut short is found again at the next start.
fn written_down(path: &Path, id: &AccountId) -> bool {
    AccountRoster::load(path).is_ok_and(|roster| {
        !roster.order.contains(&id.0) && roster.removing.iter().any(|removal| removal.id == id.0)
    })
}

impl App {
    /// Deletes the files of every account a removal left behind, as the app
    /// starts. Such an account has no worker: it is not listed.
    pub(super) fn resume_removals(&mut self) {
        for removal in self.roster.removing.clone() {
            let Some(id) = AccountId::parse(&removal.id) else {
                continue;
            };
            self.removals.start(
                None,
                self.dirs.account(&id),
                removal.key,
                self.files.clone(),
                self.dirs.accounts_file(),
                self.waker.clone(),
            );
        }
    }

    /// Takes in what the removal threads finished: a removal whose files are
    /// all gone leaves the roster, and one that failed says so and stays,
    /// to be tried again at the next start.
    pub(crate) fn poll_removals(&mut self) {
        while let Ok((id, result)) = self.removals.finished.try_recv() {
            match result {
                Ok(()) => {
                    self.roster.removing.retain(|removal| removal.id != id.0);
                    self.save_roster();
                }
                Err(error) => {
                    log::warn!("could not delete a removed account's files: {error}");
                    let message = crate::i18n::gettext(
                        self.locale,
                        "Could not delete the removed account's files",
                    );
                    self.toast_error(format!("{message}: {error}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::PendingRemoval;
    use std::time::{Duration, Instant};

    /// Waits for the removal threads to report, as the window's frames would.
    fn settle(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !app.roster.removing.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            app.poll_removals();
        }
    }

    /// The account leaves the list at once and its files go on a thread of
    /// their own; until they are gone the roster says so, and they are
    /// deleted from it, not from any listed account.
    #[test]
    fn a_removed_account_leaves_now_and_its_files_follow() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _) = super::super::tests::two_accounts(directory.path());
        let second = app.accounts[1].dirs.clone();
        let first = app.accounts[0].dirs.clone();
        std::fs::write(second.state.join("session.db"), b"session").unwrap();
        std::fs::write(second.cache.join("picture.jpg"), b"picture").unwrap();

        app.finish_removed(&app.accounts[1].id.clone());
        assert_eq!(app.accounts.len(), 1);
        let pending: Vec<&str> = app.roster.removing.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            pending,
            [second.id.0.as_str()],
            "pending until its files are gone"
        );
        assert!(
            app.roster.removing[0].key.is_some(),
            "the key's identity is kept while the folder still exists"
        );
        settle(&mut app);
        assert!(app.roster.removing.is_empty());
        assert!(!second.state.exists() && !second.cache.exists());
        assert!(first.state.exists() && first.cache.exists());
    }

    /// Nothing is deleted before the roster naming the removal is on the
    /// disk: a removal cut short there is found again at the next start.
    #[test]
    fn nothing_is_deleted_before_the_roster_names_the_removal() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _) = super::super::tests::two_accounts(directory.path());
        let second = app.accounts[1].dirs.clone();
        let (release, gate) = mpsc::channel::<()>();
        let gate = std::sync::Mutex::new(gate);
        let (written, writes) = mpsc::channel();
        app.files = Arc::new(fastframe_file::Writer::with_write(
            move |path, contents, _| {
                // Once the test lets go of the gate, writes pass freely.
                let _ = gate.lock().unwrap().recv();
                let _ = written.send((path.to_owned(), contents.to_vec()));
                // On the disk, where the removal thread reads it back.
                fastframe_file::write(path, contents)
            },
        ));

        app.finish_removed(&app.accounts[1].id.clone());
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            second.state.exists() && second.cache.exists(),
            "deleted before the roster was written"
        );
        let accounts = app.dirs.accounts_file();
        loop {
            release.send(()).unwrap();
            let (path, contents) = writes.recv_timeout(Duration::from_secs(10)).unwrap();
            if path == accounts {
                let roster: serde_json::Value = serde_json::from_slice(&contents).unwrap();
                assert_eq!(roster["removing"][0]["id"], second.id.0.as_str());
                assert!(
                    !roster["order"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|id| id == second.id.0.as_str())
                );
                break;
            }
        }
        drop(release);
        settle(&mut app);
        assert!(app.roster.removing.is_empty());
        assert!(!second.state.exists() && !second.cache.exists());
    }

    /// A removal the process did not finish is finished at the next start.
    #[test]
    fn a_pending_removal_is_finished_at_the_next_start() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _) = super::super::tests::two_accounts(directory.path());
        let left = app.dirs.account(&AccountId::parse("9").unwrap());
        left.ensure().unwrap();
        std::fs::write(left.state.join("archive.db"), b"archive").unwrap();
        app.roster.removing.push(PendingRemoval {
            id: "9".into(),
            key: None,
        });
        // As the roster a start reads it from.
        app.save_roster();
        app.resume_removals();
        settle(&mut app);
        assert!(app.roster.removing.is_empty());
        assert!(!left.state.exists() && !left.cache.exists());
        for account in &app.accounts {
            assert!(
                account.dirs.state.exists(),
                "a listed account keeps its files"
            );
        }
    }

    /// A writer whose flush finds nothing waiting has not necessarily
    /// written: a roster write that failed leaves the file without the
    /// removal, so nothing is deleted, the removal stays pending and the
    /// person is told.
    #[test]
    fn nothing_is_deleted_when_the_roster_could_not_be_written() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _) = super::super::tests::two_accounts(directory.path());
        let second = app.accounts[1].dirs.clone();
        app.files = Arc::new(fastframe_file::Writer::with_write(|_, _, _| {
            Err(std::io::Error::other("disk full"))
        }));

        app.finish_removed(&second.id);
        let deadline = Instant::now() + Duration::from_secs(30);
        while app.toasts.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            app.poll_removals();
        }
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.kind == crate::model::ToastKind::Error),
            "the person is told"
        );
        assert!(
            second.state.exists() && second.cache.exists(),
            "deleted while the roster on the disk still listed the account"
        );
        let pending: Vec<&str> = app.roster.removing.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(pending, [second.id.0.as_str()], "tried again next time");
    }

    /// A removal confirmed twice is answered twice, both in one poll: only
    /// that account leaves, and the one that moves into its place keeps its
    /// place and its files. With two accounts the second answer has nothing
    /// left to take.
    #[test]
    fn a_removal_answered_twice_takes_only_its_own_account() {
        for others in [0, 1] {
            let directory = tempfile::tempdir().unwrap();
            let (mut app, _) = super::super::tests::two_accounts(directory.path());
            let mut kept = Vec::new();
            for id in 0..others {
                let (account, events) = crate::account::Account::detached(
                    &app.dirs,
                    AccountId::parse(&(3 + id).to_string()).unwrap(),
                    crate::settings::AccountSettings::default(),
                )
                .unwrap();
                kept.push(events);
                app.accounts.push(account);
            }
            let (backend, events) = Backend::detached();
            app.accounts[1].backend = backend;
            let removed = app.accounts[1].dirs.clone();
            let staying: Vec<AccountDirs> = app
                .accounts
                .iter()
                .filter(|account| account.id != removed.id)
                .map(|account| account.dirs.clone())
                .collect();

            events.send(crate::backend::Event::AccountRemoved).unwrap();
            events.send(crate::backend::Event::AccountRemoved).unwrap();
            app.handle_events();
            let listed: Vec<&AccountId> = app.accounts.iter().map(|account| &account.id).collect();
            let expected: Vec<&AccountId> = staying.iter().map(|dirs| &dirs.id).collect();
            assert_eq!(listed, expected, "{others}: only the removed account left");
            let pending: Vec<&str> = app.roster.removing.iter().map(|r| r.id.as_str()).collect();
            assert_eq!(pending, [removed.id.0.as_str()], "{others}: one removal");
            settle(&mut app);
            assert!(!removed.state.exists() && !removed.cache.exists());
            for dirs in &staying {
                assert!(
                    dirs.state.exists() && dirs.cache.exists(),
                    "{others}: a listed account keeps its files"
                );
            }
        }
    }
}
