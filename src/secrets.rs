//! Secrets the person gives MultiZap, kept in the OS keyring under the same
//! service as the archive's key (`io.github.dev_encrypted.MultiZap`), each
//! by a name of its own: the built-in AI's provider keys
//! (`docs/specs/ia-integrada.md`), `ai-anthropic`, `ai-openai` and
//! `ai-gemini`. Never in the settings file, never in a log.
//!
//! Every call waits for the keyring, which may ask the desktop to unlock
//! it, so none runs on the thread that draws the window.

use anyhow::{Context, Result};
use keyring_core::api::CredentialStoreApi;
use zeroize::Zeroizing;

use crate::archive::{keyring_error, platform_store};

/// The keyring service MultiZap files its secrets under.
const SERVICE: &str = "io.github.dev_encrypted.MultiZap";

/// Stores `secret` under `name`, replacing what was there, and reads it
/// back, so a keyring that kept nothing is not taken for one that did.
pub fn save(name: &str, secret: &str) -> Result<()> {
    save_in(&*platform_store()?, name, secret)
}

/// The secret stored under `name`, or `None` when there is none.
pub fn read(name: &str) -> Result<Option<Zeroizing<String>>> {
    read_in(&*platform_store()?, name)
}

/// Deletes the secret stored under `name`; one that is not there is fine.
pub fn forget(name: &str) -> Result<()> {
    forget_in(&*platform_store()?, name)
}

fn entry(store: &dyn CredentialStoreApi, name: &str) -> Result<keyring_core::Entry> {
    store
        .build(SERVICE, name, None)
        .map_err(keyring_error)
        .context("The OS keyring could not be opened")
}

fn save_in(store: &dyn CredentialStoreApi, name: &str, secret: &str) -> Result<()> {
    let entry = entry(store, name)?;
    entry
        .set_password(secret)
        .map_err(keyring_error)
        .context("Could not save the key in the OS keyring")?;
    let saved = Zeroizing::new(
        entry
            .get_password()
            .map_err(keyring_error)
            .context("Could not read the saved key back")?,
    );
    anyhow::ensure!(
        saved.as_str() == secret,
        "The OS keyring did not keep the key"
    );
    Ok(())
}

fn read_in(store: &dyn CredentialStoreApi, name: &str) -> Result<Option<Zeroizing<String>>> {
    match entry(store, name)?.get_password() {
        Ok(secret) => Ok(Some(Zeroizing::new(secret))),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(error) => Err(keyring_error(error)).context("Unlock your OS keyring and try again"),
    }
}

fn forget_in(store: &dyn CredentialStoreApi, name: &str) -> Result<()> {
    match entry(store, name)?.delete_credential() {
        Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(error) => Err(keyring_error(error)).context("Could not delete the key"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_saved_read_and_forgotten_by_its_name() {
        let store = keyring_core::mock::Store::new().unwrap();
        assert!(read_in(&*store, "ai-anthropic").unwrap().is_none());
        save_in(&*store, "ai-anthropic", "sk-test-one").unwrap();
        save_in(&*store, "ai-gemini", "g-test-two").unwrap();
        assert_eq!(
            read_in(&*store, "ai-anthropic")
                .unwrap()
                .as_deref()
                .map(String::as_str),
            Some("sk-test-one")
        );
        // Saving again replaces the secret.
        save_in(&*store, "ai-anthropic", "sk-test-three").unwrap();
        assert_eq!(
            read_in(&*store, "ai-anthropic")
                .unwrap()
                .as_deref()
                .map(String::as_str),
            Some("sk-test-three")
        );
        forget_in(&*store, "ai-anthropic").unwrap();
        assert!(read_in(&*store, "ai-anthropic").unwrap().is_none());
        // Forgetting what is not there is fine, and the other name stays.
        forget_in(&*store, "ai-anthropic").unwrap();
        assert_eq!(
            read_in(&*store, "ai-gemini")
                .unwrap()
                .as_deref()
                .map(String::as_str),
            Some("g-test-two")
        );
    }

    #[test]
    fn a_keyring_failure_says_so_without_the_secret() {
        let store = keyring_core::mock::Store::new().unwrap();
        let entry = entry(&*store, "ai-openai").unwrap();
        entry.set_password("sk-hidden-value").unwrap();
        let mock: &keyring_core::mock::Cred = entry.as_any().downcast_ref().unwrap();
        mock.set_error(keyring_core::Error::NoStorageAccess(
            "locked".to_owned().into(),
        ));
        let error = read_in(&*store, "ai-openai").unwrap_err();
        let said = format!("{error:#}");
        assert!(said.contains("Unlock your OS keyring"), "{said}");
        assert!(!said.contains("sk-hidden-value"), "{said}");
    }
}
