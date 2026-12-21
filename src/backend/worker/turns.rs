//! How many attachment downloads and profile-picture lookups one account
//! runs at once.
//!
//! Each of these is a task of its own, and nothing held them back: a first
//! sync or a long scroll asks for hundreds of pictures and attachments at
//! once, each a lookup on the link and a transfer (a picture's on a blocking
//! thread of its own), all competing with the one the person is waiting for.
//! Downloads the person asked for (a click, a status video the viewer
//! reached) take turns of their own, so they never queue behind automatic
//! ones; an automatic download still waiting when the person asks for it
//! moves to those turns.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

use crate::model::ChatId;

/// Downloads the person asked for, running at once.
pub(super) const CLICKED_DOWNLOADS: usize = 3;
/// Downloads made without the person asking (pictures as they arrive, status
/// pictures), running at once. With the clicked ones this stays at the six
/// connections a browser opens to one host.
pub(super) const AUTOMATIC_DOWNLOADS: usize = 3;
/// Profile-picture lookups and their downloads running at once.
pub(super) const AVATAR_LOOKUPS: usize = 4;

/// What a download is for, so a click finds the automatic one it hurries.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Wanted {
    /// A message's attachment, or one carousel card's picture.
    Message(ChatId, String, Option<usize>),
    /// A status post's picture or video, by the post's id.
    Status(String),
}

pub(super) struct Turns {
    clicked: Arc<Semaphore>,
    automatic: Arc<Semaphore>,
    avatars: Arc<Semaphore>,
    /// Automatic downloads that have not had a turn yet, with the signal that
    /// moves one to the clicked turns.
    waiting: HashMap<Wanted, Arc<Notify>>,
}

impl Default for Turns {
    fn default() -> Self {
        Self {
            clicked: Arc::new(Semaphore::new(CLICKED_DOWNLOADS)),
            automatic: Arc::new(Semaphore::new(AUTOMATIC_DOWNLOADS)),
            avatars: Arc::new(Semaphore::new(AVATAR_LOOKUPS)),
            waiting: HashMap::new(),
        }
    }
}

impl Turns {
    /// Waits for a turn for the download of `wanted`, which the download
    /// holds until it ends. Started before the download's own deadline, so
    /// the wait does not count against it. [`Turns::settled`] forgets it.
    pub(super) fn download(
        &mut self,
        wanted: Wanted,
        clicked: bool,
    ) -> impl std::future::Future<Output = Option<OwnedSemaphorePermit>> + Send + 'static {
        let clicked_turns = self.clicked.clone();
        let automatic = (!clicked).then(|| {
            let hurry = Arc::new(Notify::new());
            self.waiting.insert(wanted, hurry.clone());
            (self.automatic.clone(), hurry)
        });
        async move {
            match automatic {
                None => clicked_turns.acquire_owned().await.ok(),
                Some((automatic, hurry)) => {
                    tokio::select! {
                        permit = automatic.acquire_owned() => permit.ok(),
                        permit = async {
                            hurry.notified().await;
                            clicked_turns.acquire_owned().await
                        } => permit.ok(),
                    }
                }
            }
        }
    }

    /// The person asked for `wanted` while its automatic download waits:
    /// it takes the next clicked turn instead. Nothing happens to one that
    /// already runs, or to one that is not known.
    pub(super) fn hurry(&self, wanted: &Wanted) {
        if let Some(hurry) = self.waiting.get(wanted) {
            // Kept until the waiting download reads it, even if it has not
            // started waiting yet.
            hurry.notify_one();
        }
    }

    /// The download of `wanted` ended, one way or another.
    pub(super) fn settled(&mut self, wanted: &Wanted) {
        self.waiting.remove(wanted);
    }

    /// Forgets the downloads of an account that went away. Their tasks keep
    /// the turns they hold until they end.
    pub(super) fn forget_waiting(&mut self) {
        self.waiting.clear();
    }

    /// Waits for a turn for one profile-picture lookup and its download.
    pub(super) fn avatar(
        &self,
    ) -> impl std::future::Future<Output = Option<OwnedSemaphorePermit>> + Send + 'static {
        let avatars = self.avatars.clone();
        async move { avatars.acquire_owned().await.ok() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn message(id: &str) -> Wanted {
        Wanted::Message("chat".into(), id.into(), None)
    }

    /// Ends a future that has not finished within a moment, or returns what
    /// it finished with.
    async fn soon<T>(future: impl std::future::Future<Output = T>) -> Option<T> {
        tokio::time::timeout(Duration::from_millis(50), future)
            .await
            .ok()
    }

    /// Automatic downloads wait for each other beyond their turns, and a
    /// click never waits behind them.
    #[tokio::test]
    async fn clicked_downloads_do_not_wait_behind_automatic_ones() {
        let mut turns = Turns::default();
        let mut running = Vec::new();
        for n in 0..AUTOMATIC_DOWNLOADS {
            let turn = turns.download(message(&n.to_string()), false);
            running.push(soon(turn).await.flatten().expect("a free turn"));
        }
        let waiting = turns.download(message("late"), false);
        tokio::pin!(waiting);
        assert!(soon(&mut waiting).await.is_none(), "every turn is taken");
        let clicked = turns.download(message("clicked"), true);
        assert!(
            soon(clicked).await.flatten().is_some(),
            "a click goes ahead"
        );
        running.pop();
        assert!(soon(&mut waiting).await.flatten().is_some());
    }

    /// An automatic download the person asks for while it waits moves to the
    /// clicked turns.
    #[tokio::test]
    async fn a_click_hurries_a_waiting_automatic_download() {
        let mut turns = Turns::default();
        let mut running = Vec::new();
        for n in 0..AUTOMATIC_DOWNLOADS {
            let turn = turns.download(message(&n.to_string()), false);
            running.push(soon(turn).await.flatten().expect("a free turn"));
        }
        let waiting = turns.download(message("late"), false);
        tokio::pin!(waiting);
        assert!(soon(&mut waiting).await.is_none());
        turns.hurry(&message("late"));
        assert!(soon(&mut waiting).await.flatten().is_some());
        turns.settled(&message("late"));
        assert_eq!(turns.waiting.len(), AUTOMATIC_DOWNLOADS);
    }

    /// Profile pictures are looked up a few at a time.
    #[tokio::test]
    async fn avatar_lookups_take_turns() {
        let turns = Turns::default();
        let mut running = Vec::new();
        for _ in 0..AVATAR_LOOKUPS {
            running.push(soon(turns.avatar()).await.flatten().expect("a free turn"));
        }
        assert!(soon(turns.avatar()).await.is_none());
        running.pop();
        assert!(soon(turns.avatar()).await.flatten().is_some());
    }
}
