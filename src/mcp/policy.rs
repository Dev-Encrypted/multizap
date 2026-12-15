//! What the person shares with AI assistants, and the secrets behind it.
//!
//! Each account keeps its own [`McpAccess`] in its settings: off until the
//! person turns it on, which chats, which capabilities. The app keeps one
//! access token for every account, stored only as its SHA-256
//! ([`verifier`]), and a key that turns chat ids into opaque references
//! ([`ChatRefs`]), so the provider behind a client never learns the phone
//! number a chat id carries.

use std::collections::HashSet;

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model::{Chat, ChatId};
use crate::settings::{hex, unhex};

use super::protocol::{Capabilities, Scope};

/// One account's sharing with AI assistants. Off by default; once on, only
/// the chats the person picked, with every capability, as the maintainer
/// chose (docs/specs/mcp.md, section 13).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpAccess {
    /// Assistants may see this account at all.
    pub enabled: bool,
    /// Every chat, rather than only `chats`.
    pub all_chats: bool,
    /// The chats picked, by canonical id.
    pub chats: Vec<ChatId>,
    /// Reading messages, a chat's description, members and draft.
    pub read: bool,
    /// Searching the archive. A search hands back the messages it finds,
    /// so it counts only while reading is allowed too.
    pub search: bool,
    /// Writing drafts.
    pub draft: bool,
}

impl Default for McpAccess {
    fn default() -> Self {
        Self {
            enabled: false,
            all_chats: false,
            chats: Vec::new(),
            read: true,
            search: true,
            draft: true,
        }
    }
}

/// What a tool needs the person to have allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    Read,
    Search,
    Draft,
}

impl McpAccess {
    pub fn allows(&self, capability: Capability) -> bool {
        match capability {
            Capability::Read => self.read,
            Capability::Search => self.read && self.search,
            Capability::Draft => self.draft,
        }
    }

    /// Whether assistants may see `chat`. A locked chat never: WhatsApp's
    /// chat lock hides it from anyone at the computer, and an assistant
    /// running there is no exception. Nor a community's parent, which is a
    /// shell and no chat of its own.
    pub fn covers(&self, chat: &Chat) -> bool {
        shareable(chat) && (self.all_chats || self.chats.iter().any(|id| id == &chat.id))
    }

    /// [`Self::covers`] for one pass over many chats: it looks a chat up in
    /// a set of the chosen ids rather than through the list. It borrows this
    /// access, so the list stays the only record of what was chosen and no
    /// change to it can happen while the set is in use.
    pub fn coverage(&self) -> Coverage<'_> {
        Coverage {
            all_chats: self.all_chats,
            chosen: if self.all_chats {
                HashSet::new()
            } else {
                self.chats.iter().map(String::as_str).collect()
            },
        }
    }

    /// Allows `capability`, or takes it back.
    pub fn allow(&mut self, capability: Capability, allowed: bool) {
        match capability {
            Capability::Read => self.read = allowed,
            Capability::Search => self.search = allowed,
            Capability::Draft => self.draft = allowed,
        }
    }

    pub fn capabilities(&self) -> Capabilities {
        Capabilities {
            read: self.read,
            search: self.allows(Capability::Search),
            draft: self.draft,
        }
    }

    pub fn scope(&self) -> Scope {
        if self.all_chats {
            Scope::All
        } else {
            Scope::Chosen
        }
    }

    /// Adds `chat` to the chosen chats, or takes it out.
    pub fn choose(&mut self, chat: &str, chosen: bool) {
        self.chats.retain(|id| id != chat);
        if chosen {
            self.chats.push(chat.to_owned());
        }
    }
}

/// Whether a chat may be shared at all, whatever was chosen: a locked chat
/// never, nor a community's parent (see [`McpAccess::covers`]).
pub fn shareable(chat: &Chat) -> bool {
    !chat.locked && !chat.is_parent_group
}

/// What [`McpAccess::coverage`] made: the same answer as
/// [`McpAccess::covers`], one lookup a chat.
pub struct Coverage<'a> {
    all_chats: bool,
    chosen: HashSet<&'a str>,
}

impl Coverage<'_> {
    pub fn covers(&self, chat: &Chat) -> bool {
        shareable(chat) && (self.all_chats || self.chosen.contains(chat.id.as_str()))
    }
}

/// The prefix of every access token, so a secret scanner can recognise one
/// that leaked.
pub const TOKEN_PREFIX: &str = "mzp_";

/// A new access token: 256 random bits after [`TOKEN_PREFIX`].
pub fn new_token() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system's random source");
    format!(
        "{TOKEN_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

/// What the app keeps of a token: its SHA-256, in hex. A token is random and
/// long, not a chosen password, so a plain hash is enough to keep it out of
/// the settings file.
pub fn verifier(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// Whether `presented` is the token `verifier` was made from, compared
/// without stopping at the first difference.
pub fn token_matches(verifier_hex: &str, presented: &str) -> bool {
    unhex(verifier_hex)
        .is_some_and(|expected| same(&expected, &Sha256::digest(presented.as_bytes())))
}

/// Compares two secrets in a time that does not depend on where they differ.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .fold(0u8, |difference, (x, y)| difference | (x ^ y))
            == 0
}

/// A new random secret, in hex: the key of [`ChatRefs`], and each run's
/// proof on the channel.
pub fn new_secret() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system's random source");
    hex(&bytes)
}

/// Turns chat ids into the references assistants see: `c_` and twenty
/// base32 characters of an HMAC-SHA256 of the account and the chat. They
/// stay the same across runs, differ between accounts, and say nothing of
/// the phone number in the id.
#[derive(Clone, PartialEq, Eq)]
pub struct ChatRefs {
    key: Vec<u8>,
}

impl std::fmt::Debug for ChatRefs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChatRefs(..)")
    }
}

/// Characters of a reference after `c_`.
const REF_LENGTH: usize = 20;
/// Characters of a message reference after `m_`.
const MESSAGE_LENGTH: usize = 26;
/// Characters of the label that tells unnamed people apart: 40 bits, so
/// that among ten thousand people of one account two share a label about
/// once in twenty-two thousand accounts, where 30 bits made it one in
/// twenty-two.
const PERSON_LENGTH: usize = 8;

impl ChatRefs {
    /// The references made with the key the settings keep in hex.
    pub fn new(key_hex: &str) -> Option<Self> {
        let key = unhex(key_hex)?;
        (key.len() >= 16).then_some(Self { key })
    }

    /// The reference to `chat` of `account`.
    pub fn of(&self, account: &str, chat: &str) -> String {
        let mut mac =
            <Hmac<Sha256> as KeyInit>::new_from_slice(&self.key).expect("HMAC takes any key");
        // The account's length first, so "1" + "2x" and "12" + "x" differ.
        mac.update(&(account.len() as u64).to_be_bytes());
        mac.update(account.as_bytes());
        mac.update(chat.as_bytes());
        let digest = mac.finalize().into_bytes();
        let mut text = String::with_capacity(2 + REF_LENGTH);
        text.push_str("c_");
        text.push_str(&base32(&digest)[..REF_LENGTH]);
        text
    }

    /// The reference to message `id` of `chat` in `account`: what an
    /// assistant knows a message by, since an id the app makes up can carry
    /// a phone number. Stable across runs, like a chat's.
    pub fn message(&self, account: &str, chat: &str, id: &str) -> String {
        let digest = self.mac(b"message", &[account, chat, id]);
        let mut text = String::with_capacity(2 + MESSAGE_LENGTH);
        text.push_str("m_");
        text.push_str(&base32(&digest)[..MESSAGE_LENGTH]);
        text
    }

    /// A short label for the person `id` of `account`, the same on every
    /// call, which tells two people with no name apart without saying who
    /// either is.
    pub fn person(&self, account: &str, id: &str) -> String {
        base32(&self.mac(b"person", &[account, id]))[..PERSON_LENGTH].to_owned()
    }

    /// HMAC over `parts`, each after its length, under a `label` that keeps
    /// these apart from each other and from chat references, which start
    /// with an account's length, never with [`u64::MAX`].
    fn mac(&self, label: &[u8], parts: &[&str]) -> Vec<u8> {
        let mut mac =
            <Hmac<Sha256> as KeyInit>::new_from_slice(&self.key).expect("HMAC takes any key");
        mac.update(&u64::MAX.to_be_bytes());
        mac.update(&(label.len() as u64).to_be_bytes());
        mac.update(label);
        for part in parts {
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part.as_bytes());
        }
        mac.finalize().into_bytes().to_vec()
    }

    /// The chat among `chats` whose reference is `reference`.
    pub fn find<'a>(
        &self,
        account: &str,
        reference: &str,
        chats: impl IntoIterator<Item = &'a Chat>,
    ) -> Option<&'a Chat> {
        if !reference.starts_with("c_") || reference.len() != 2 + REF_LENGTH {
            return None;
        }
        chats
            .into_iter()
            .find(|chat| same(self.of(account, &chat.id).as_bytes(), reference.as_bytes()))
    }
}

/// RFC 4648 base32, lower case, without padding.
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut text = String::with_capacity(bytes.len() * 8 / 5 + 1);
    let mut buffer = 0u32;
    let mut bits = 0;
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            text.push(char::from(ALPHABET[((buffer >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        text.push(char::from(ALPHABET[((buffer << (5 - bits)) & 31) as usize]));
    }
    text
}

/// What a contact card whose name is a number reads as: what the worker
/// names a card that came with no name at all.
pub const CARD_WITHOUT_NAME: &str = "Contact";

/// A contact card's name as an assistant reads it: the name the card gives,
/// never a number.
pub fn card_name(name: &str) -> String {
    if is_number(name) {
        CARD_WITHOUT_NAME.to_owned()
    } else {
        name.to_owned()
    }
}

/// The servers of the ids that carry a person's number, or a privacy id in
/// place of it: a name that is such an id names nobody either.
const PERSON_SERVERS: [&str; 3] = ["s.whatsapp.net", "lid", "c.us"];

/// Whether `name` is a phone number, however it is written: grouped, with
/// a plus, masked as WhatsApp masks one (`+233∙∙∙∙∙∙42`), a profile name
/// of digits after its tilde, or a person's id (`<number>@s.whatsapp.net`,
/// with or without its device).
pub fn is_number(name: &str) -> bool {
    let name = name.trim().trim_start_matches('~').trim();
    let name = match name.rsplit_once('@') {
        Some((user, server)) if PERSON_SERVERS.contains(&server.to_ascii_lowercase().as_str()) => {
            // `user:device`, and an agent's `user.agent:device`.
            user.split_once(':').map_or(user, |(user, _)| user)
        }
        _ => name,
    };
    let digits = name.chars().filter(char::is_ascii_digit).count();
    digits >= 3
        && name
            .chars()
            .all(|c| c.is_ascii_digit() || " +-().\u{2219}\u{2022}\u{00b7}".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str) -> Chat {
        Chat::new(id.to_owned(), id.to_owned())
    }

    #[test]
    fn sharing_starts_off_and_then_covers_only_the_chosen_chats() {
        let mut access = McpAccess::default();
        assert!(!access.enabled);
        assert!(!access.all_chats);
        assert!(access.read && access.search && access.draft);
        let picked = chat("5511900000001@s.whatsapp.net");
        let other = chat("5511900000002@s.whatsapp.net");
        assert!(!access.covers(&picked));
        access.choose(&picked.id, true);
        access.choose(&picked.id, true);
        assert_eq!(access.chats.len(), 1, "choosing twice keeps one entry");
        assert!(access.covers(&picked));
        assert!(!access.covers(&other));
        access.all_chats = true;
        assert!(access.covers(&other));
        access.choose(&picked.id, false);
        assert!(access.chats.is_empty());
    }

    /// A search hands back messages, so it is allowed only with reading.
    #[test]
    fn searching_needs_reading() {
        let mut access = McpAccess::default();
        assert!(access.allows(Capability::Search));
        access.read = false;
        assert!(access.search, "the choice is kept for when reading returns");
        assert!(!access.allows(Capability::Search));
        assert!(!access.capabilities().search);
        access.read = true;
        assert!(access.allows(Capability::Search));
    }

    #[test]
    fn a_locked_chat_is_never_covered() {
        let mut locked = chat("5511900000003@s.whatsapp.net");
        locked.locked = true;
        let mut access = McpAccess {
            enabled: true,
            all_chats: true,
            ..McpAccess::default()
        };
        assert!(!access.covers(&locked));
        access.all_chats = false;
        access.choose(&locked.id, true);
        assert!(!access.covers(&locked), "not even when picked");
        let mut parent = chat("120363000000000001@g.us");
        parent.is_parent_group = true;
        access.all_chats = true;
        assert!(!access.covers(&parent));
    }

    /// The set made for a pass answers as the list does, for every chat:
    /// chosen or not, locked, a community's parent, and every chat shared.
    #[test]
    fn coverage_answers_as_covers_does() {
        let mut chats: Vec<Chat> = (0..12)
            .map(|n| chat(&format!("55119000000{n:02}@s.whatsapp.net")))
            .collect();
        chats[3].locked = true;
        chats[4].locked = true;
        chats[5].is_parent_group = true;
        for all_chats in [false, true] {
            for picked in [&[][..], &[0, 3, 5, 7][..], &[1, 2, 4, 6, 8, 9, 10, 11][..]] {
                let mut access = McpAccess {
                    enabled: true,
                    all_chats,
                    ..McpAccess::default()
                };
                for &n in picked {
                    access.choose(&chats[n].id, true);
                }
                // An id chosen once that names no chat here changes nothing.
                access.choose("120363000000000009@g.us", true);
                let coverage = access.coverage();
                for chat in &chats {
                    assert_eq!(
                        coverage.covers(chat),
                        access.covers(chat),
                        "{} all={all_chats} picked={picked:?}",
                        chat.id
                    );
                }
            }
        }
    }

    #[test]
    fn old_settings_files_read_as_off() {
        let read: McpAccess = serde_json::from_str("{}").unwrap();
        assert_eq!(read, McpAccess::default());
        let partial: McpAccess = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(partial.enabled && partial.read && !partial.all_chats);
    }

    #[test]
    fn tokens_are_long_random_and_kept_only_as_a_verifier() {
        let token = new_token();
        assert!(token.starts_with(TOKEN_PREFIX));
        assert_eq!(token.len(), TOKEN_PREFIX.len() + 43);
        assert_ne!(token, new_token());
        let kept = verifier(&token);
        assert_eq!(kept.len(), 64);
        assert!(!kept.contains(&token[TOKEN_PREFIX.len()..]));
        assert!(token_matches(&kept, &token));
        assert!(!token_matches(&kept, &new_token()));
        assert!(!token_matches(&kept, ""));
        assert!(!token_matches("not hex", &token));
    }

    #[test]
    fn chat_references_are_stable_opaque_and_per_account() {
        let refs = ChatRefs::new(&new_secret()).unwrap();
        let id = "5511987654321@s.whatsapp.net";
        let reference = refs.of("1", id);
        assert_eq!(reference, refs.of("1", id));
        assert_eq!(reference.len(), 22);
        assert!(reference.starts_with("c_"));
        assert!(!reference.contains("5511") && !reference.contains("987654321"));
        assert_ne!(reference, refs.of("2", id));
        assert_ne!(refs.of("1", "2x"), refs.of("12", "x"));
        let other = ChatRefs::new(&new_secret()).unwrap();
        assert_ne!(reference, other.of("1", id));

        let chats = [chat(id), chat("120363000000000002@g.us")];
        assert_eq!(
            refs.find("1", &reference, &chats)
                .map(|chat| chat.id.as_str()),
            Some(id)
        );
        assert!(refs.find("2", &reference, &chats).is_none());
        assert!(
            refs.find("1", id, &chats).is_none(),
            "a raw id is no reference"
        );
        assert!(refs.find("1", "c_short", &chats).is_none());
        assert!(ChatRefs::new("abcd").is_none(), "a short key is refused");
    }

    #[test]
    fn person_labels_are_eight_base32_characters_stable_and_per_account() {
        let refs = ChatRefs::new(&new_secret()).unwrap();
        let id = "5511987654321@s.whatsapp.net";
        let label = refs.person("1", id);
        assert_eq!(label.len(), 8, "40 bits: {label}");
        assert!(
            label
                .chars()
                .all(|c| c.is_ascii_lowercase() || ('2'..='7').contains(&c))
        );
        assert_eq!(label, refs.person("1", id));
        assert_ne!(label, refs.person("2", id));
        assert_ne!(label, refs.person("1", "5511987654322@s.whatsapp.net"));
    }

    #[test]
    fn base32_follows_rfc_4648() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "my");
        assert_eq!(base32(b"fo"), "mzxq");
        assert_eq!(base32(b"foo"), "mzxw6");
        assert_eq!(base32(b"foob"), "mzxw6yq");
        assert_eq!(base32(b"fooba"), "mzxw6ytb");
        assert_eq!(base32(b"foobar"), "mzxw6ytboi");
    }
}
