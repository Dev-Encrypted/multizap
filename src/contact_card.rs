//! The contacts a person shares in a chat, and the vCard each goes out as.
//!
//! WhatsApp sends a contact as a vCard whose telephone line names the
//! account in `waid`: that parameter, not the number as written, is what the
//! receiving apps open a chat with. Reading one back is the conversation
//! view's (`ui::conversation::shared_contacts`).

use crate::model::{ChatId, phone_of};

/// Someone whose contact is being shared: their number and the name it goes
/// out under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactCard {
    /// The account's number, digits only.
    phone: String,
    name: String,
    /// The first name saved with the contact, which splits `name` in two.
    first_name: Option<String>,
}

impl ContactCard {
    /// The card for `id`, or `None` for one that carries no number.
    pub fn new(id: &str, name: &str, first_name: Option<&str>) -> Option<Self> {
        let phone = phone_of(id).filter(|phone| !phone.is_empty())?.to_owned();
        let name = one_line(name);
        Some(Self {
            name: if name.is_empty() {
                crate::util::phone(&phone)
            } else {
                name
            },
            phone,
            first_name: first_name.map(one_line).filter(|first| !first.is_empty()),
        })
    }

    pub fn id(&self) -> ChatId {
        format!("{}@s.whatsapp.net", self.phone)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The card as text, for a refused one that has nowhere else to wait.
    pub fn line(&self) -> String {
        format!("{}: {}", self.name, crate::util::phone(&self.phone))
    }

    /// The card as WhatsApp's own apps write it. The whole name goes in the
    /// given name unless the contact's first name says where it ends.
    pub fn vcard(&self) -> String {
        let (given, family) = crate::util::editor_names(&self.name, self.first_name.as_deref());
        format!(
            "BEGIN:VCARD\nVERSION:3.0\nN:{family};{given};;;\nFN:{name}\n\
             TEL;type=CELL;waid={phone}:{number}\nEND:VCARD",
            family = escaped(&family),
            given = escaped(&given),
            name = escaped(&self.name),
            phone = self.phone,
            number = crate::util::phone(&self.phone),
        )
    }
}

/// `text` on one line: a line break in a name would start a property of its
/// own in the card.
fn one_line(text: &str) -> String {
    text.split(|character: char| character.is_control() || character.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `text` as a vCard value: the characters that separate values, escaped.
fn escaped(text: &str) -> String {
    let mut value = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '\\' | ';' | ',') {
            value.push('\\');
        }
        value.push(character);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "15550101234@s.whatsapp.net";

    #[test]
    fn a_card_names_the_whatsapp_account_and_splits_the_name_where_it_was_saved() {
        let card = ContactCard::new(ID, "Mary Ann Evans", Some("Mary Ann")).unwrap();
        let vcard = card.vcard();
        assert!(vcard.starts_with("BEGIN:VCARD\nVERSION:3.0\n"), "{vcard}");
        assert!(vcard.ends_with("\nEND:VCARD"), "{vcard}");
        assert!(vcard.contains("\nN:Evans;Mary Ann;;;\n"), "{vcard}");
        assert!(vcard.contains("\nFN:Mary Ann Evans\n"), "{vcard}");
        assert!(
            vcard.contains("\nTEL;type=CELL;waid=15550101234:+1"),
            "{vcard}"
        );
        assert_eq!(card.id(), ID);

        // Without a saved first name the name is not cut at a guess.
        let whole = ContactCard::new(ID, "Mary Ann Evans", None).unwrap();
        assert!(whole.vcard().contains("\nN:;Mary Ann Evans;;;\n"));
    }

    #[test]
    fn a_name_cannot_add_a_line_or_a_field_to_its_card() {
        let card = ContactCard::new(
            ID,
            "Ada; Lovelace, \\ \r\nTEL;waid=15550109999:+1 555",
            None,
        )
        .unwrap();
        let vcard = card.vcard();
        assert_eq!(vcard.lines().count(), 6, "{vcard}");
        assert_eq!(
            vcard.lines().filter(|line| line.starts_with("TEL")).count(),
            1
        );
        assert!(vcard.contains("FN:Ada\\; Lovelace\\, \\\\ TEL\\;waid=15550109999:+1 555"));
    }

    #[test]
    fn only_an_id_with_a_number_makes_a_card() {
        assert_eq!(ContactCard::new("1234@lid", "Someone", None), None);
        assert_eq!(
            ContactCard::new("120363000000001@g.us", "Group", None),
            None
        );
        assert_eq!(ContactCard::new("@s.whatsapp.net", "Nobody", None), None);
        let unnamed = ContactCard::new(ID, "  ", None).unwrap();
        assert_eq!(unnamed.name(), crate::util::phone("15550101234"));
    }
}
