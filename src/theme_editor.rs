//! The theme editor's model, apart from its page (`ui::theme_editor`): the
//! colours a palette file names, a draft theme and the palette file it
//! becomes, the name it is saved under, the contrast it keeps, and the save
//! or removal of its file on a thread of its own.
//!
//! A draft is a palette file before it is written: a base and the colours
//! given, the rest automatic. What it paints is exactly what the file it
//! becomes paints once read back (`fastframe_theme::parse_palette`).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::Color32;
use fastframe_theme::Base;

use crate::i18n::{Locale, gettext};
use crate::theme::{CustomTheme, Palette, contrast};

/// Where a colour sits in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Surfaces,
    Text,
    Accent,
    Conversation,
    Alerts,
}

impl Group {
    /// The groups in the editor's order.
    pub const ALL: [Group; 5] = [
        Self::Surfaces,
        Self::Text,
        Self::Accent,
        Self::Conversation,
        Self::Alerts,
    ];

    /// The group's heading. Literal calls, so xgettext extracts each.
    pub fn label(self, locale: Locale) -> Cow<'static, str> {
        match self {
            Self::Surfaces => gettext(locale, "Surfaces"),
            Self::Text => gettext(locale, "Text"),
            Self::Accent => gettext(locale, "Accent"),
            Self::Conversation => gettext(locale, "Conversation"),
            Self::Alerts => gettext(locale, "Alerts"),
        }
    }
}

/// One colour a palette file can set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorInfo {
    /// Its name in the file.
    pub name: &'static str,
    pub group: Group,
    /// Whether `Palette::derive` fills it from another colour when the file
    /// leaves it out.
    pub derived: bool,
    /// Whether it may be see-through.
    pub alpha: bool,
}

const fn color(name: &'static str, group: Group, derived: bool, alpha: bool) -> ColorInfo {
    ColorInfo {
        name,
        group,
        derived,
        alpha,
    }
}

/// Every colour a palette file can set, in the editor's order.
pub const COLORS: [ColorInfo; 21] = [
    color("window", Group::Surfaces, false, false),
    color("panel", Group::Surfaces, false, false),
    color("surface", Group::Surfaces, false, false),
    color("surface_hover", Group::Surfaces, true, false),
    color("surface_active", Group::Surfaces, true, false),
    color("outline", Group::Surfaces, true, false),
    color("overlay", Group::Surfaces, true, true),
    color("shadow", Group::Surfaces, false, true),
    color("text", Group::Text, false, false),
    color("secondary", Group::Text, true, false),
    color("dim", Group::Text, true, false),
    color("accent", Group::Accent, false, false),
    color("accent_hover", Group::Accent, true, false),
    color("on_accent", Group::Accent, true, false),
    color("link", Group::Accent, true, false),
    color("read", Group::Accent, true, false),
    color("chat", Group::Conversation, true, false),
    color("bubble_in", Group::Conversation, true, false),
    color("bubble_out", Group::Conversation, true, false),
    color("danger", Group::Alerts, false, false),
    color("warning", Group::Alerts, false, false),
];

/// The colour called `name`, if a palette file can set it.
pub fn info(name: &str) -> Option<&'static ColorInfo> {
    COLORS.iter().find(|color| color.name == name)
}

impl ColorInfo {
    /// The colour's name in the editor. Literal calls, so xgettext extracts
    /// each.
    pub fn label(&self, locale: Locale) -> Cow<'static, str> {
        match self.name {
            "window" => gettext(locale, "Window"),
            "panel" => gettext(locale, "Panels"),
            "surface" => gettext(locale, "Surfaces"),
            "surface_hover" => gettext(locale, "Surface under the pointer"),
            "surface_active" => gettext(locale, "Selected surface"),
            "outline" => gettext(locale, "Outlines"),
            "overlay" => gettext(locale, "Menus and dialogs"),
            "shadow" => gettext(locale, "Shadow"),
            "text" => gettext(locale, "Text"),
            "secondary" => gettext(locale, "Secondary text"),
            "dim" => gettext(locale, "Faint text"),
            "accent" => gettext(locale, "Accent"),
            "accent_hover" => gettext(locale, "Accent under the pointer"),
            "on_accent" => gettext(locale, "On the accent"),
            "link" => gettext(locale, "Links"),
            "read" => gettext(locale, "Read ticks"),
            "chat" => gettext(locale, "Conversation background"),
            "bubble_in" => gettext(locale, "Their messages"),
            "bubble_out" => gettext(locale, "Your messages"),
            "danger" => gettext(locale, "Danger"),
            "warning" => gettext(locale, "Warning"),
            other => Cow::Owned(other.to_owned()),
        }
    }

    /// What the colour paints. Literal calls, so xgettext extracts each.
    pub fn description(&self, locale: Locale) -> Cow<'static, str> {
        match self.name {
            "window" => gettext(locale, "Behind the panels."),
            "panel" => gettext(locale, "The chat list, headers and settings."),
            "surface" => gettext(locale, "Fields, buttons and cards."),
            "surface_hover" => gettext(locale, "A row or button the pointer is over."),
            "surface_active" => gettext(locale, "The open chat's row and pressed buttons."),
            "outline" => gettext(locale, "Lines between areas and around fields."),
            "overlay" => gettext(locale, "Menus, dialogs and popups."),
            "shadow" => gettext(locale, "Under menus, dialogs and messages."),
            "text" => gettext(locale, "Names, messages and labels."),
            "secondary" => gettext(locale, "Previews, times and descriptions."),
            "dim" => gettext(locale, "Hints and placeholders."),
            "accent" => gettext(locale, "Main buttons, switches and highlights."),
            "accent_hover" => gettext(locale, "A main button the pointer is over."),
            "on_accent" => gettext(locale, "Labels and icons on main buttons."),
            "link" => gettext(locale, "Links in messages."),
            "read" => gettext(locale, "The ticks of a message that was read."),
            "chat" => gettext(
                locale,
                "Behind the messages, unless a wallpaper colour is set.",
            ),
            "bubble_in" => gettext(locale, "Messages you receive."),
            "bubble_out" => gettext(locale, "Messages you send."),
            "danger" => gettext(locale, "Errors, and actions that delete."),
            "warning" => gettext(locale, "Cautions and waiting states."),
            _ => Cow::Borrowed(""),
        }
    }
}

/// A theme being made: the palette file it becomes, before it is written.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    /// The name it is shown and saved under, as typed.
    pub name: String,
    /// The palette it starts from.
    pub base: Base,
    /// The colours it sets; every other one is automatic, the base's own or
    /// derived from those given.
    pub given: BTreeMap<&'static str, Color32>,
    /// The file in the themes folder it was opened from, if any.
    pub origin: Option<String>,
}

impl Draft {
    /// What the draft paints: its base, each colour given, then the colours
    /// derived from those, exactly as `fastframe_theme::parse_palette` reads
    /// the file it becomes.
    pub fn palette(&self) -> Palette {
        use fastframe_theme::Palette as _;
        let mut palette = Palette::base(self.base);
        for (name, color) in &self.given {
            palette.set(name, *color);
        }
        let given: BTreeSet<&str> = self.given.keys().copied().collect();
        palette.derive(&given);
        palette
    }

    /// The smallest draft that paints `palette`'s colours: its base by the
    /// palette's darkness, the colours that differ from the base, then those
    /// still different once derived, until it paints them all. The bubbles'
    /// shape is not a colour, so a draft of Messages has rounded ones.
    pub fn from_palette(palette: &Palette, name: String, origin: Option<String>) -> Self {
        use fastframe_theme::Palette as _;
        let base = Base::from_dark(palette.dark);
        let start = Palette::base(base);
        let mut draft = Self {
            name,
            base,
            given: BTreeMap::new(),
            origin,
        };
        for color in &COLORS {
            if let Some(value) = palette.get(color.name)
                && start.get(color.name) != Some(value)
            {
                draft.given.insert(color.name, value);
            }
        }
        let paints = |draft: &Self| {
            let painted = draft.palette();
            COLORS
                .iter()
                .all(|color| painted.get(color.name) == palette.get(color.name))
        };
        loop {
            let painted = draft.palette();
            let missing: Vec<&'static str> = COLORS
                .iter()
                .map(|color| color.name)
                .filter(|name| painted.get(name) != palette.get(name))
                .collect();
            if missing.is_empty() {
                break;
            }
            for name in missing {
                if let Some(color) = palette.get(name) {
                    draft.given.insert(name, color);
                }
            }
        }
        // A colour that differs from the base may still be what the others
        // derive (a shared palette's link is its accent): leave it out. The
        // colours that follow others come last in `COLORS`, so they go first.
        loop {
            let mut fewer = false;
            for color in COLORS.iter().rev() {
                let Some(value) = draft.given.remove(color.name) else {
                    continue;
                };
                if paints(&draft) {
                    fewer = true;
                } else {
                    draft.given.insert(color.name, value);
                }
            }
            if !fewer {
                return draft;
            }
        }
    }

    /// The palette file: its base and the colours given, in [`COLORS`]'
    /// order, each `#RRGGBB`, or `#RRGGBBAA` (not premultiplied) while it is
    /// see-through.
    pub fn to_json(&self) -> String {
        let base = match self.base {
            Base::Dark => "dark",
            Base::Light => "light",
        };
        let colors: Vec<String> = COLORS
            .iter()
            .filter_map(|color| {
                let value = self.given.get(color.name)?;
                Some(format!("    \"{}\": \"{}\"", color.name, hex(*value)))
            })
            .collect();
        let colors = if colors.is_empty() {
            "{}".to_owned()
        } else {
            format!("{{\n{}\n  }}", colors.join(",\n"))
        };
        format!("{{\n  \"base\": \"{base}\",\n  \"colors\": {colors}\n}}\n")
    }

    /// The file the draft is saved as, from its name.
    pub fn filename(&self) -> Result<String, NameError> {
        filename_for(&self.name)
    }
}

/// `color` as a palette file writes it: `#rrggbb`, or `#rrggbbaa` with the
/// opacity apart from the colour while it is see-through.
pub fn hex(color: Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    if a == u8::MAX {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// What a hex field holds, read as the colour `color` takes: `#RRGGBB`, or
/// `#RRGGBBAA` for a colour that may be see-through (an opaque `AA` is
/// accepted for any). `None` when it is neither.
pub fn parse_hex(color: &ColorInfo, text: &str) -> Option<Color32> {
    let value = fastframe_theme::parse_color(text.trim())?;
    (color.alpha || value.a() == u8::MAX).then_some(value)
}

/// The longest name a theme may have, in characters.
pub const NAME_MAX: usize = 64;

/// Why a name cannot be a theme's file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    Character,
    Dot,
    Reserved,
}

impl NameError {
    /// What to tell the person. Literal calls, so xgettext extracts each.
    pub fn message(self, locale: Locale) -> Cow<'static, str> {
        match self {
            Self::Empty => gettext(locale, "Give the theme a name."),
            Self::TooLong => gettext(locale, "Use 64 characters at most."),
            Self::Character => gettext(
                locale,
                "A name cannot hold / \\ : * ? \" < > | or control characters.",
            ),
            Self::Dot => gettext(locale, "A name cannot start or end with a dot."),
            Self::Reserved => gettext(locale, "That name is taken by the system. Choose another."),
        }
    }
}

/// Names Windows keeps for devices, with or without an extension.
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The file a theme called `name` is saved as, `<name>.json` with the spaces
/// around the name left out, which `fastframe_theme::display_name` shows as
/// the name again. Refuses a name that is empty, longer than [`NAME_MAX`],
/// holds a character no file name on Windows, macOS or Linux may hold,
/// starts with a dot (a hidden file) or ends with one, is a name Windows
/// keeps for a device, or is the live Omarchy palette's.
pub fn filename_for(name: &str) -> Result<String, NameError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > NAME_MAX {
        return Err(NameError::TooLong);
    }
    if name.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err(NameError::Character);
    }
    if name.starts_with('.') || name.ends_with('.') {
        return Err(NameError::Dot);
    }
    let device = name.split('.').next().unwrap_or(name).trim_end();
    let omarchy = fastframe_theme::display_name(fastframe_theme::omarchy::FILENAME);
    if RESERVED
        .iter()
        .any(|reserved| device.eq_ignore_ascii_case(reserved))
        || name.eq_ignore_ascii_case(omarchy)
    {
        return Err(NameError::Reserved);
    }
    Ok(format!("{name}.json"))
}

/// Whether `filename` is a theme file the editor may write or delete: the
/// file [`filename_for`] makes of its own name, so never a path, a hidden
/// file or the live Omarchy palette.
pub fn is_theme_file(filename: &str) -> bool {
    filename_for(fastframe_theme::display_name(filename)).as_deref() == Ok(filename)
}

/// Two colours a theme must keep apart for one to read on the other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Check {
    /// The colour read.
    pub color: &'static str,
    /// The colour it is read on.
    pub on: &'static str,
    /// The least contrast WCAG asks of the pair: 4.5 for text, 3 for
    /// controls and large marks.
    pub minimum: f32,
    /// The contrast it has.
    pub ratio: f32,
}

impl Check {
    pub fn passes(&self) -> bool {
        self.ratio >= self.minimum
    }

    /// Whether the pair involves the colour called `name`.
    pub fn involves(&self, name: &str) -> bool {
        self.color == name || self.on == name
    }
}

/// The pairs the editor checks, with WCAG's least contrast for each.
const CHECKS: [(&str, &str, f32); 12] = [
    ("text", "window", 4.5),
    ("text", "panel", 4.5),
    ("text", "surface", 4.5),
    ("text", "overlay", 4.5),
    ("text", "bubble_in", 4.5),
    ("text", "bubble_out", 4.5),
    ("secondary", "panel", 4.5),
    ("dim", "panel", 4.5),
    ("on_accent", "accent", 4.5),
    ("link", "bubble_in", 4.5),
    ("accent", "panel", 3.0),
    ("danger", "panel", 3.0),
];

/// Every pair `palette` must keep readable, with the contrast it has. A
/// see-through colour is read as it shows: over the window, and a colour
/// read on it over that.
pub fn checks(palette: &Palette) -> Vec<Check> {
    let window = over(palette.window, Color32::BLACK);
    CHECKS
        .iter()
        .map(|&(color, on, minimum)| {
            let background = over(palette.get(on).unwrap_or(window), window);
            let foreground = over(palette.get(color).unwrap_or(background), background);
            Check {
                color,
                on,
                minimum,
                ratio: contrast(foreground, background),
            }
        })
        .collect()
}

/// `color` laid over the opaque `under`, as it shows.
fn over(color: Color32, under: Color32) -> Color32 {
    let keep = f32::from(u8::MAX - color.a()) / f32::from(u8::MAX);
    let channel = |top: u8, bottom: u8| {
        (f32::from(top) + f32::from(bottom) * keep)
            .round()
            .min(255.0) as u8
    };
    Color32::from_rgb(
        channel(color.r(), under.r()),
        channel(color.g(), under.g()),
        channel(color.b(), under.b()),
    )
}

/// Where a draft can start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// MultiZap's own dark palette.
    Dark,
    /// MultiZap's own light palette.
    Light,
    /// A theme in the catalogue, by its file name.
    Theme(String),
}

/// A change the page asks of the draft.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Starts from the other base, keeping the colours given.
    Base(Base),
    /// Replaces the draft with one that paints another theme.
    StartFrom(Start),
    /// Gives a colour.
    Color(&'static str, Color32),
    /// Takes a given colour back, so it is automatic again.
    Automatic(&'static str),
}

/// The editor as the window holds it: the draft, and what the page needs
/// to keep about it across frames.
#[derive(Clone, Debug)]
pub struct Editor {
    pub draft: Draft,
    /// The draft as the editor opened it, to tell unsaved changes.
    opened: Draft,
    /// Hex fields as typed, by colour, while they do not show the colour's
    /// own value: a value being typed, or one that does not read as a
    /// colour, which the field marks and the draft ignores.
    pub fields: BTreeMap<&'static str, String>,
}

impl Editor {
    pub fn new(draft: Draft) -> Self {
        Self {
            opened: draft.clone(),
            draft,
            fields: BTreeMap::new(),
        }
    }

    /// Whether the draft holds changes the themes folder does not.
    pub fn changed(&self) -> bool {
        self.draft != self.opened
    }

    /// Applies `edit`, with `catalogue` for a theme to start from and
    /// `untitled` the name a draft from MultiZap's own palettes gets.
    pub fn apply(&mut self, edit: Edit, catalogue: &[CustomTheme], untitled: &str) {
        match edit {
            Edit::Base(base) => self.draft.base = base,
            Edit::StartFrom(start) => {
                let draft = match start {
                    Start::Dark => Draft::from_palette(&Palette::dark(), untitled.to_owned(), None),
                    Start::Light => {
                        Draft::from_palette(&Palette::light(), untitled.to_owned(), None)
                    }
                    Start::Theme(filename) => {
                        let Some(theme) = catalogue
                            .iter()
                            .find(|theme| theme.filename == filename && startable(theme))
                        else {
                            return;
                        };
                        Draft::from_palette(
                            &theme.palette,
                            fastframe_theme::display_name(&theme.filename).to_owned(),
                            Some(theme.filename.clone()),
                        )
                    }
                };
                self.draft = draft;
                self.fields.clear();
            }
            Edit::Color(name, value) => {
                let Some(color) = info(name) else {
                    return;
                };
                let value = if color.alpha {
                    value
                } else {
                    let [r, g, b, _] = value.to_srgba_unmultiplied();
                    Color32::from_rgb(r, g, b)
                };
                self.draft.given.insert(color.name, value);
                // A field that reads as this colour keeps what was typed.
                if self
                    .fields
                    .get(color.name)
                    .and_then(|text| parse_hex(color, text))
                    != Some(value)
                {
                    self.fields.remove(color.name);
                }
            }
            Edit::Automatic(name) => {
                self.draft.given.remove(name);
                self.fields.remove(name);
            }
        }
    }
}

/// Whether a draft can start from `theme`: any theme in the catalogue but
/// the live Omarchy palette, which changes with the desktop.
pub fn startable(theme: &CustomTheme) -> bool {
    theme.filename != fastframe_theme::omarchy::FILENAME
}

/// What a save or a removal came to.
#[derive(Debug)]
pub enum Outcome {
    /// The file was written; `palette` is what it paints.
    Saved { filename: String, palette: Palette },
    /// Another file has that name, and nothing was written.
    Exists { filename: String },
    /// The file was deleted.
    Deleted { filename: String },
    /// Writing (`saving`) or deleting failed, for `error`.
    Failed { saving: bool, error: String },
}

/// Writes and deletes theme files on a thread of their own, one at a time,
/// since the interface thread never waits for the disk.
#[derive(Debug, Default)]
pub struct Files {
    job: Option<Receiver<Outcome>>,
}

/// A save the editor asks for.
#[derive(Debug)]
pub struct Save {
    /// The themes folder.
    pub directory: PathBuf,
    /// The file to write, already checked with [`is_theme_file`].
    pub filename: String,
    pub json: String,
    pub palette: Palette,
    /// The file the draft came from, which it may always replace.
    pub origin: Option<String>,
    /// Another file of this name the person agreed to replace.
    pub replace: Option<String>,
}

impl Files {
    /// Whether a save or removal is running.
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Writes `save`'s file, creating the folder, unless another file has its
    /// name and the person has not agreed to replace it.
    pub fn save(&mut self, save: Save, wake: impl Fn() + Send + 'static) {
        self.spawn(
            true,
            move || {
                let path = save.directory.join(&save.filename);
                let ours = save.origin.as_deref() == Some(save.filename.as_str())
                    || save.replace.as_deref() == Some(save.filename.as_str());
                if !ours && std::fs::symlink_metadata(&path).is_ok() {
                    return Outcome::Exists {
                        filename: save.filename,
                    };
                }
                match fastframe_file::write(&path, save.json) {
                    Ok(()) => Outcome::Saved {
                        filename: save.filename,
                        palette: save.palette,
                    },
                    Err(error) => Outcome::Failed {
                        saving: true,
                        error: error.to_string(),
                    },
                }
            },
            wake,
        );
    }

    /// Deletes `filename` from `directory`.
    pub fn delete(
        &mut self,
        directory: PathBuf,
        filename: String,
        wake: impl Fn() + Send + 'static,
    ) {
        self.spawn(
            false,
            move || match std::fs::remove_file(directory.join(&filename)) {
                Ok(()) => Outcome::Deleted { filename },
                Err(error) => Outcome::Failed {
                    saving: false,
                    error: error.to_string(),
                },
            },
            wake,
        );
    }

    fn spawn(
        &mut self,
        saving: bool,
        work: impl FnOnce() -> Outcome + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) {
        let (sender, receiver) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("theme-file".into())
            .spawn(move || {
                let _ = sender.send(work());
                wake();
            });
        match spawned {
            Ok(_) => self.job = Some(receiver),
            Err(error) => {
                log::warn!("could not start the theme file thread: {error}");
                let (sender, receiver) = std::sync::mpsc::channel();
                let _ = sender.send(Outcome::Failed {
                    saving,
                    error: error.to_string(),
                });
                self.job = Some(receiver);
            }
        }
    }

    /// The finished save or removal, if there is one.
    pub fn poll(&mut self) -> Option<Outcome> {
        match self.job.as_ref()?.try_recv() {
            Ok(outcome) => {
                self.job = None;
                Some(outcome)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.job = None;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prisma opens in the editor as it ships: the draft paints its colours,
    /// every pair the editor checks reads, and a copy saved under another
    /// name reads back as the same palette, with nothing in it the importer
    /// does not know.
    #[test]
    fn prisma_round_trips_through_the_editor() {
        let prisma = crate::theme::presets()
            .find(|theme| theme.filename == crate::theme::PRISMA)
            .expect("Prisma ships");
        let mut draft = Draft::from_palette(
            &prisma.palette,
            "Prisma".into(),
            Some(prisma.filename.clone()),
        );
        assert_eq!(draft.palette(), prisma.palette);
        for check in checks(&draft.palette()) {
            assert!(check.passes(), "{check:?}");
        }
        draft.name = "Prisma copy".into();
        assert_eq!(draft.filename().ok().as_deref(), Some("Prisma copy.json"));
        let copied: Palette = fastframe_theme::parse_palette(&draft.to_json()).unwrap();
        assert_eq!(copied, prisma.palette);
    }
    use fastframe_theme::Palette as _;

    /// Every palette the editor can start from, built in or shared.
    fn every_palette() -> Vec<(String, Palette)> {
        [
            ("dark", Palette::dark()),
            ("light", Palette::light()),
            ("messages", Palette::messages()),
            ("messages light", Palette::messages_light()),
        ]
        .into_iter()
        .map(|(name, palette)| (name.to_owned(), palette))
        .chain(crate::theme::presets().map(|theme| (theme.filename, theme.palette)))
        .collect()
    }

    /// The colours alone: the bubbles' shape is not in a palette file.
    fn colours(palette: &Palette) -> Palette {
        Palette {
            bubbles: crate::theme::BubbleStyle::Rounded,
            ..*palette
        }
    }

    #[test]
    fn get_set_and_the_editor_name_the_same_colours() {
        let names: BTreeSet<&str> = COLORS.iter().map(|color| color.name).collect();
        assert_eq!(names.len(), COLORS.len());
        assert_eq!(names.len(), 21);
        for (index, name) in names.iter().enumerate() {
            let mut palette = Palette::dark();
            let colour = Color32::from_rgb(index as u8, 1, 2);
            assert!(palette.set(name, colour), "{name}");
            assert_eq!(palette.get(name), Some(colour), "{name}");
        }
        assert_eq!(Palette::dark().get("typo"), None);
        assert!(!Palette::dark().set("typo", Color32::RED));
        // Every one of the palette's colours is in the editor: setting all
        // of them reaches every field.
        let mut palette = Palette::dark();
        for name in &names {
            palette.set(name, Color32::from_rgb(9, 9, 9));
        }
        let shadow = Color32::from_rgb(9, 9, 9);
        assert_eq!(
            palette,
            Palette {
                dark: true,
                window: shadow,
                panel: shadow,
                surface: shadow,
                surface_hover: shadow,
                surface_active: shadow,
                outline: shadow,
                text: shadow,
                secondary: shadow,
                dim: shadow,
                accent: shadow,
                accent_hover: shadow,
                on_accent: shadow,
                danger: shadow,
                warning: shadow,
                overlay: shadow,
                shadow,
                chat: shadow,
                bubble_in: shadow,
                bubble_out: shadow,
                link: shadow,
                read: shadow,
                bubbles: crate::theme::BubbleStyle::Rounded,
                chosen_bubbles: crate::theme::ChosenBubbles::default(),
                signature: crate::theme::Signature::Plain,
            }
        );
        // Grouped in the editor's order, each with words to show.
        let mut groups: Vec<Group> = COLORS.iter().map(|color| color.group).collect();
        groups.dedup();
        assert_eq!(groups, Group::ALL);
        for color in &COLORS {
            assert_ne!(color.label(Locale::English), color.name, "{}", color.name);
            assert!(!color.description(Locale::English).is_empty());
        }
    }

    /// A draft paints exactly what its file paints once read back.
    #[test]
    fn a_draft_paints_what_its_file_reads_as() {
        let mut drafts = vec![
            Draft::from_palette(&Palette::dark(), "Plain".into(), None),
            Draft::from_palette(&Palette::light(), "Plain".into(), None),
        ];
        let mut accent = drafts[0].clone();
        accent
            .given
            .insert("accent", Color32::from_rgb(0xff, 0xd1, 0x66));
        drafts.push(accent);
        let mut glass = drafts[1].clone();
        glass
            .given
            .insert("shadow", Color32::from_rgba_unmultiplied(0, 0, 0, 0x80));
        glass.given.insert(
            "overlay",
            Color32::from_rgba_unmultiplied(250, 250, 255, 0xe0),
        );
        drafts.push(glass);
        for (name, palette) in every_palette() {
            drafts.push(Draft::from_palette(&palette, name, None));
        }
        for draft in drafts {
            let json = draft.to_json();
            let read: Palette = fastframe_theme::parse_palette(&json).unwrap();
            assert_eq!(draft.palette(), read, "{json}");
        }
    }

    /// A draft of any palette paints its colours with as few given as it
    /// takes: none of them can go.
    #[test]
    fn a_draft_of_a_palette_gives_only_the_colours_it_needs() {
        for (name, palette) in every_palette() {
            let draft = Draft::from_palette(&palette, name.clone(), None);
            assert_eq!(draft.base, Base::from_dark(palette.dark), "{name}");
            assert_eq!(draft.palette(), colours(&palette), "{name}");
            for given in draft.given.keys() {
                let mut fewer = draft.clone();
                fewer.given.remove(given);
                assert_ne!(fewer.palette(), draft.palette(), "{name}: {given}");
            }
        }
        // MultiZap's own palettes are their bases, with nothing given.
        assert!(
            Draft::from_palette(&Palette::dark(), String::new(), None)
                .given
                .is_empty()
        );
        // Messages keeps its colours and loses its shape.
        let messages = Draft::from_palette(&Palette::messages(), String::new(), None);
        assert_eq!(
            messages.palette().bubbles,
            crate::theme::BubbleStyle::Rounded
        );
        assert_eq!(
            messages.palette().bubble_out,
            Palette::messages().bubble_out
        );
    }

    #[test]
    fn files_list_the_colours_given_in_the_editors_order() {
        let mut draft = Draft::from_palette(&Palette::light(), "Mine".into(), None);
        assert_eq!(
            draft.to_json(),
            "{\n  \"base\": \"light\",\n  \"colors\": {}\n}\n"
        );
        draft
            .given
            .insert("warning", Color32::from_rgb(0xaa, 0x55, 0x00));
        draft
            .given
            .insert("accent", Color32::from_rgb(0x12, 0x34, 0x56));
        draft.given.insert(
            "shadow",
            Color32::from_rgba_unmultiplied(0x10, 0x20, 0x30, 0x40),
        );
        assert_eq!(
            draft.to_json(),
            "{\n  \"base\": \"light\",\n  \"colors\": {\n    \"shadow\": \"#10203040\",\n    \
             \"accent\": \"#123456\",\n    \"warning\": \"#aa5500\"\n  }\n}\n"
        );
    }

    /// A see-through colour survives the trip through its file at every
    /// opacity.
    #[test]
    fn see_through_colours_keep_their_value_through_the_file() {
        for alpha in 0..=u8::MAX {
            for channel in [0, 1, 17, 128, 200, 254, 255] {
                let colour = Color32::from_rgba_unmultiplied(channel, 255 - channel, 40, alpha);
                let read = fastframe_theme::parse_color(&hex(colour)).unwrap();
                assert_eq!(read, colour, "{}", hex(colour));
            }
        }
        let shadow = info("shadow").unwrap();
        let window = info("window").unwrap();
        assert_eq!(
            parse_hex(shadow, "#00000080"),
            Some(Color32::from_black_alpha(0x80))
        );
        assert_eq!(parse_hex(window, "#00000080"), None);
        assert_eq!(
            parse_hex(window, " #102030ff "),
            Some(Color32::from_rgb(0x10, 0x20, 0x30))
        );
        assert_eq!(parse_hex(window, "102030"), None);
        assert_eq!(parse_hex(window, "#10203"), None);
        assert_eq!(parse_hex(window, "#1020zz"), None);
    }

    #[test]
    fn names_become_file_names_the_catalogue_shows_as_the_name() {
        for name in [
            "Mine",
            "  Night shift  ",
            "Café ☕",
            "a.b",
            "Nord.json",
            "CONSOLE",
            "COM10",
            "Omarchy light",
            &"x".repeat(NAME_MAX),
        ] {
            let filename = filename_for(name).unwrap_or_else(|error| panic!("{name}: {error:?}"));
            assert_eq!(filename, format!("{}.json", name.trim()));
            assert_eq!(fastframe_theme::display_name(&filename), name.trim());
            assert!(is_theme_file(&filename), "{name}");
        }
        for (name, error) in [
            ("", NameError::Empty),
            ("   ", NameError::Empty),
            (&*"x".repeat(NAME_MAX + 1), NameError::TooLong),
            ("a/b", NameError::Character),
            ("a\\b", NameError::Character),
            ("a:b", NameError::Character),
            ("a*b", NameError::Character),
            ("a?b", NameError::Character),
            ("a\"b", NameError::Character),
            ("a<b", NameError::Character),
            ("a>b", NameError::Character),
            ("a|b", NameError::Character),
            ("a\tb", NameError::Character),
            ("a\u{7}b", NameError::Character),
            (".hidden", NameError::Dot),
            ("..", NameError::Dot),
            ("ends.", NameError::Dot),
            ("ends. ", NameError::Dot),
            ("con", NameError::Reserved),
            ("CON.txt", NameError::Reserved),
            ("Nul", NameError::Reserved),
            ("aux .x", NameError::Reserved),
            ("com1", NameError::Reserved),
            ("LPT9", NameError::Reserved),
            ("prn", NameError::Reserved),
            ("omarchy", NameError::Reserved),
            ("OMARCHY", NameError::Reserved),
        ] {
            assert_eq!(filename_for(name), Err(error), "{name:?}");
        }
        assert!(!is_theme_file(fastframe_theme::omarchy::FILENAME));
        assert!(!is_theme_file("../Nord.json"));
        assert!(!is_theme_file(".installed-palettes"));
        assert!(!is_theme_file("Nord.JSON"));
    }

    #[test]
    fn contrast_checks_find_the_pairs_that_do_not_read() {
        for (name, palette) in [("dark", Palette::dark()), ("light", Palette::light())] {
            let checks = checks(&palette);
            assert_eq!(checks.len(), 12);
            assert!(checks.iter().all(Check::passes), "{name}: {checks:?}");
        }
        let mut draft = Draft::from_palette(&Palette::dark(), String::new(), None);
        draft
            .given
            .insert("panel", Color32::from_rgb(0x9a, 0x9e, 0xb0));
        let failing: Vec<(&str, &str)> = checks(&draft.palette())
            .into_iter()
            .filter(|check| !check.passes())
            .map(|check| (check.color, check.on))
            .collect();
        assert!(failing.contains(&("text", "panel")), "{failing:?}");
        assert!(
            failing
                .iter()
                .all(|(_, on)| *on == "panel" || *on == "overlay")
        );
        let check = checks(&draft.palette())
            .into_iter()
            .find(|check| check.color == "text" && check.on == "panel")
            .unwrap();
        assert!(check.involves("text") && check.involves("panel"));
        assert!(!check.involves("window"));
        assert!((check.ratio - contrast(Palette::dark().text, draft.palette().panel)).abs() < 1e-4);
        // A see-through menu is read over the window behind it.
        let mut glass = Draft::from_palette(&Palette::dark(), String::new(), None);
        glass
            .given
            .insert("overlay", Color32::from_rgba_unmultiplied(255, 255, 255, 8));
        let menu = checks(&glass.palette())
            .into_iter()
            .find(|check| check.on == "overlay")
            .unwrap();
        assert!(menu.passes(), "{menu:?}");
    }

    #[test]
    fn edits_change_the_draft_and_mark_it_changed() {
        let catalogue: Vec<CustomTheme> = crate::theme::presets()
            .chain([CustomTheme {
                filename: fastframe_theme::omarchy::FILENAME.into(),
                palette: Palette::light(),
            }])
            .collect();
        let mut editor = Editor::new(Draft::from_palette(&Palette::dark(), "Mine".into(), None));
        assert!(!editor.changed());
        let red = Color32::from_rgb(200, 10, 10);
        editor.fields.insert("accent", "#c80a0a".into());
        editor.apply(Edit::Color("accent", red), &catalogue, "Untitled");
        assert!(editor.changed());
        assert_eq!(editor.draft.palette().accent, red);
        assert_eq!(editor.draft.palette().link, red, "the link follows it");
        assert_eq!(
            editor.fields.get("accent").map(String::as_str),
            Some("#c80a0a")
        );
        // An opaque colour stays opaque; a picker's change drops the typing.
        let see_through = Color32::from_rgba_unmultiplied(100, 150, 200, 200);
        editor.apply(Edit::Color("accent", see_through), &catalogue, "Untitled");
        let [r, g, b, _] = see_through.to_srgba_unmultiplied();
        assert_eq!(editor.draft.given["accent"], Color32::from_rgb(r, g, b));
        assert!(!editor.fields.contains_key("accent"));
        editor.apply(Edit::Automatic("accent"), &catalogue, "Untitled");
        assert!(!editor.changed());
        editor.apply(Edit::Base(Base::Light), &catalogue, "Untitled");
        assert!(!editor.draft.palette().dark);
        editor.apply(
            Edit::StartFrom(Start::Theme("Nord.json".into())),
            &catalogue,
            "Untitled",
        );
        assert_eq!(editor.draft.origin.as_deref(), Some("Nord.json"));
        assert_eq!(editor.draft.name, "Nord");
        let nord = catalogue
            .iter()
            .find(|t| t.filename == "Nord.json")
            .unwrap();
        assert_eq!(editor.draft.palette(), nord.palette);
        // The live Omarchy palette is not a start; nothing changes.
        let before = editor.draft.clone();
        editor.apply(
            Edit::StartFrom(Start::Theme(fastframe_theme::omarchy::FILENAME.into())),
            &catalogue,
            "Untitled",
        );
        assert_eq!(editor.draft, before);
        editor.apply(Edit::StartFrom(Start::Light), &catalogue, "Untitled");
        assert_eq!(editor.draft.name, "Untitled");
        assert_eq!(editor.draft.origin, None);
        assert_eq!(editor.draft.palette(), Palette::light());
    }

    fn wait(files: &mut Files) -> Outcome {
        let start = std::time::Instant::now();
        loop {
            if let Some(outcome) = files.poll() {
                return outcome;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn files_are_written_only_over_their_own_name_and_deleted() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("themes");
        let mut files = Files::default();
        let save = |filename: &str, origin: Option<&str>, replace: Option<&str>| Save {
            directory: directory.clone(),
            filename: filename.into(),
            json: "{}".into(),
            palette: Palette::dark(),
            origin: origin.map(str::to_owned),
            replace: replace.map(str::to_owned),
        };
        // The folder is made on the first save.
        files.save(save("Mine.json", None, None), || {});
        assert!(files.busy());
        assert!(
            matches!(wait(&mut files), Outcome::Saved { filename, .. } if filename == "Mine.json")
        );
        assert!(!files.busy());
        assert_eq!(
            std::fs::read_to_string(directory.join("Mine.json")).unwrap(),
            "{}"
        );
        // Another draft of that name asks first, and writes nothing.
        let mut other = save("Mine.json", Some("Other.json"), None);
        other.json = "{\"base\":\"light\"}".into();
        files.save(other, || {});
        assert!(
            matches!(wait(&mut files), Outcome::Exists { filename } if filename == "Mine.json")
        );
        assert_eq!(
            std::fs::read_to_string(directory.join("Mine.json")).unwrap(),
            "{}"
        );
        // Its own file, or one the person agreed to replace, is written.
        for (origin, replace) in [(Some("Mine.json"), None), (None, Some("Mine.json"))] {
            files.save(save("Mine.json", origin, replace), || {});
            assert!(matches!(wait(&mut files), Outcome::Saved { .. }));
        }
        // Agreeing to replace another file does not cover this one.
        files.save(save("Mine.json", None, Some("Else.json")), || {});
        assert!(matches!(wait(&mut files), Outcome::Exists { .. }));
        files.delete(directory.clone(), "Mine.json".into(), || {});
        assert!(
            matches!(wait(&mut files), Outcome::Deleted { filename } if filename == "Mine.json")
        );
        assert!(!directory.join("Mine.json").exists());
        files.delete(directory.clone(), "Mine.json".into(), || {});
        assert!(matches!(
            wait(&mut files),
            Outcome::Failed { saving: false, .. }
        ));
    }
}
