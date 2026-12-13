//! What an assistant's search matches: the text the assistant reads.
//!
//! The archive keeps a mention as `@` and the person's number, a contact
//! card under the name it came with, which may be a number, and its search
//! (`SEARCHED_TEXT`) matches that stored text. An assistant never reads
//! those numbers: its copy names the person instead (`@Name`, or an unnamed
//! contact's label) and calls such a card "Contact". A hit that matched only
//! such a number would tell the assistant whose number a label stands for,
//! or that a card with it is there, so a hit counts, towards the limit and
//! `truncated` too, only where the query matches the text handed over.
//!
//! The worker knows no names, so the archive's query also matches the text
//! [`read_text`] makes, the assistant's copy with every mentioned person
//! masked; its `LIMIT` then counts only such rows. The app checks what is
//! left against the very text it hands over ([`shows`]).

use crate::mcp::policy::card_name;
use crate::mcp::protocol::MessageOut;
use crate::model::Content;

/// The fewest digits after an `@` that make a mention, as the markup reads
/// them.
const MENTION_DIGITS: usize = 5;

/// What stands for a mentioned person while the worker matches, as it
/// knows no names: one character no query types, so no match reaches into
/// it or runs across it.
const MASK: &str = "\u{FFFC}";

/// `text` with every `@` and number, the way a mention reaches a preview or
/// a message with no mention behind it, replaced by `@` and what `name`
/// gives for the number.
pub fn mention_tokens(text: &str, mut name: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        out.push('@');
        let after = &rest[at + 1..];
        let digits = after
            .char_indices()
            .find(|(_, c)| !c.is_ascii_digit())
            .map_or(after.len(), |(index, _)| index);
        if digits >= MENTION_DIGITS {
            out.push_str(&name(&after[..digits]));
            rest = &after[digits..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The query as a search compares it: folded as the archive folds what it
/// searches, or as typed when folding leaves nothing (a lone accent), as
/// the archive's own pattern does.
pub fn key(query: &str) -> String {
    let query = query.trim();
    let key = crate::util::search_key(query);
    if key.is_empty() {
        query.to_owned()
    } else {
        key
    }
}

/// The fields of `content` an assistant reads that stand for those the
/// archive searches, one per line and folded as the archive folds them, as
/// the assistant reads them but with every mentioned person masked: text
/// and captions with mentions as `mcp_message` names them, the file name, a
/// sticker pack's name (its caption is not handed over), the poll's
/// question, a card's name as `card_name` gives it, and the place.
pub fn read_text(content: &Content) -> String {
    let masked = |text: &str| mention_tokens(text, |_| MASK.to_owned());
    let fields: Vec<String> = match content {
        Content::Text { text, .. } | Content::Interactive { text, .. } => vec![masked(text)],
        Content::Image { caption, .. } | Content::Video { caption, .. } => {
            caption.as_deref().map(masked).into_iter().collect()
        }
        Content::Document {
            file_name, caption, ..
        } => std::iter::once(file_name.clone())
            .chain(caption.as_deref().map(masked))
            .collect(),
        Content::StickerPack { name, .. } => vec![name.clone()],
        Content::Poll { question, .. } => vec![question.clone()],
        Content::Contact { display_name, .. } => vec![card_name(display_name)],
        Content::Location { name, .. } => name.iter().cloned().collect(),
        _ => Vec::new(),
    };
    crate::util::search_key(&fields.join("\n"))
}

fn matches(text: &str, key: &str) -> bool {
    !key.is_empty() && crate::util::search_key(text).contains(key)
}

/// Whether `key` matches the fields of `message`, as an assistant reads it,
/// that stand for those the archive searches: its text or caption, file
/// name, poll question and place.
pub fn shows(message: &MessageOut, key: &str) -> bool {
    [
        &message.text,
        &message.file_name,
        &message.question,
        &message.place,
    ]
    .into_iter()
    .flatten()
    .any(|field| matches(field, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(content: &Content, query: &str) -> bool {
        read_text(content).contains(&key(query))
    }

    #[test]
    fn a_mention_is_named_and_short_runs_of_digits_stay() {
        let named = mention_tokens("oi @5511988887777, e @1234 e @", |digits| {
            format!("<{digits}>")
        });
        assert_eq!(named, "oi @<5511988887777>, e @1234 e @");
    }

    /// The digits of a mention never match; the rest of the text does, as
    /// does a number someone typed without an `@`.
    #[test]
    fn a_mention_s_digits_never_match() {
        let mention = Content::text("falei com @5511988887777 ontem");
        assert!(!found(&mention, "88887777"));
        assert!(!found(&mention, "@55119"));
        assert!(found(&mention, "ONTEM"));
        assert!(found(&mention, "falei com @"));
        assert!(found(&Content::text("liga 5511988887777"), "88887777"));
    }

    /// A card named by a number, or by a person's id, reads as "Contact",
    /// so its digits match nothing; a card with a name matches by it.
    #[test]
    fn a_card_named_by_a_number_matches_as_contact() {
        let card = |name: &str| Content::Contact {
            display_name: name.into(),
            vcard: String::new(),
        };
        assert!(!found(&card("+55 11 98888-7777"), "98888"));
        assert!(!found(&card("5511988887777@s.whatsapp.net"), "98888"));
        assert!(found(&card("Ana 2"), "ana"));
    }
}
