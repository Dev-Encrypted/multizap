//! User preferences stored in JSON.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Verifying the locked-chat code costs about 20 ms, paid once per distinct
/// typed string. ponytail: fixed cost, revisit if it lags the search field.
const CHAT_LOCK_ROUNDS: std::num::NonZeroU32 = std::num::NonZeroU32::new(200_000).unwrap();

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn unhex(value: &str) -> Option<Vec<u8>> {
    value
        .len()
        .is_multiple_of(2)
        .then(|| {
            (0..value.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&value[at..at + 2], 16).ok())
                .collect()
        })
        .flatten()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    Dark,
    Light,
    #[default]
    System,
    /// macOS's greys, light or dark as the system is, with bubbles shaped as
    /// Messages draws them.
    Messages,
}

impl ThemeChoice {
    /// The choices Settings offers, on every platform. Messages shows the
    /// desktop through its window where the platform can, and is opaque in
    /// its own colours elsewhere (see [`crate::backdrop`]).
    pub const ALL: &[ThemeChoice] = &[Self::System, Self::Light, Self::Dark, Self::Messages];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::System => "Follow system",
            Self::Messages => "Messages",
        }
    }

    /// The choice's name in the interface's language. "Messages" is the
    /// theme's own name, and stays.
    pub fn said(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Dark => crate::i18n::gettext(locale, "Dark"),
            Self::Light => crate::i18n::gettext(locale, "Light"),
            Self::System => crate::i18n::gettext(locale, "Follow system"),
            Self::Messages => "Messages".into(),
        }
    }
}

/// The typeface the interface is drawn with. Inter and System are stored as
/// `"inter"` and `"system"`, as before faces of one's own could be chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontChoice {
    /// The platform's own interface font.
    System,
    /// The bundled Inter, the same on every machine.
    #[default]
    Inter,
    /// A face installed on this computer, picked from the installed fonts.
    Installed(LocalFace),
    /// MultiZap's copy of a font file the person chose.
    File(LocalFace),
}

impl FontChoice {
    /// The face of one's own this choice draws with, if it names one.
    pub fn local_face(&self) -> Option<&LocalFace> {
        match self {
            Self::System | Self::Inter => None,
            Self::Installed(face) | Self::File(face) => Some(face),
        }
    }
}

/// One face of a font file: its family's name, the file and the face's index
/// in it (zero unless the file is a collection).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LocalFace {
    pub family: String,
    pub path: std::path::PathBuf,
    pub index: u32,
}

/// The zoom factors the interface takes, from the shortcuts, the menu and
/// the settings file alike.
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.6..=2.0;

/// The zoom factors the Zoom menu offers.
pub const ZOOM_PRESETS: [f32; 8] = [0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

/// `zoom` within [`ZOOM_RANGE`], and 100% for a value that is not a number.
pub fn bounded_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() {
        zoom.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end())
    } else {
        1.0
    }
}

/// The sizes, in points, Settings offer for a message's text.
pub const MESSAGE_TEXT_SIZES: std::ops::RangeInclusive<f32> = 12.0..=20.0;

/// `size` within [`MESSAGE_TEXT_SIZES`], and the default for a value that is
/// not a number.
pub fn bounded_message_text_size(size: f32) -> f32 {
    if size.is_finite() {
        size.clamp(*MESSAGE_TEXT_SIZES.start(), *MESSAGE_TEXT_SIZES.end())
    } else {
        crate::theme::MESSAGE_TEXT_SIZE
    }
}

/// How the column of accounts stands at the window's left while two or
/// more numbers are linked. Files before it said `"show_account_column":
/// true` or `false`, read as Full and Hidden; a name from a later release
/// this one lacks reads as Full.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountColumn {
    /// Each account's picture, name, connection and unread chats.
    #[default]
    Full,
    /// The pictures alone, ringed in their connection's colour.
    Compact,
    Hidden,
}

impl AccountColumn {
    pub const ALL: [Self; 3] = [Self::Full, Self::Compact, Self::Hidden];
}

impl<'de> Deserialize<'de> for AccountColumn {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Shown(bool),
            Mode(String),
        }
        Ok(match Stored::deserialize(deserializer)? {
            Stored::Shown(false) => Self::Hidden,
            Stored::Shown(true) => Self::Full,
            Stored::Mode(mode) => match mode.as_str() {
                "compact" => Self::Compact,
                "hidden" => Self::Hidden,
                _ => Self::Full,
            },
        })
    }
}

/// The page every account opens on at start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartPage {
    #[default]
    Chats,
    Calls,
    Updates,
    Communities,
    /// Whichever of those four was on screen last.
    LastUsed,
}

impl StartPage {
    pub const ALL: [Self; 5] = [
        Self::Chats,
        Self::Calls,
        Self::Updates,
        Self::Communities,
        Self::LastUsed,
    ];

    /// The page it opens, with the last one used for Last used.
    pub fn resolve(self, last: crate::model::HomePage) -> crate::model::HomePage {
        use crate::model::HomePage;
        match self {
            Self::Chats => HomePage::Chats,
            Self::Calls => HomePage::Calls,
            Self::Updates => HomePage::Updates,
            Self::Communities => HomePage::Communities,
            Self::LastUsed => last,
        }
    }
}

/// How tall the chat list's rows are. The other lists beside the rail
/// (Calls, Updates, Communities) keep the normal rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatDensity {
    Compact,
    #[default]
    Normal,
    Spacious,
}

impl ChatDensity {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Normal, Self::Spacious];
}

/// An opaque colour of the reader's choosing, stored as `#rrggbb`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b])
    }

    /// `color`'s channels, its opacity left out.
    pub fn of(color: egui::Color32) -> Self {
        let [r, g, b, _] = color.to_srgba_unmultiplied();
        Self([r, g, b])
    }

    pub fn color32(self) -> egui::Color32 {
        let [r, g, b] = self.0;
        egui::Color32::from_rgb(r, g, b)
    }

    /// `#rrggbb`, as palette files write a colour.
    pub fn hex(self) -> String {
        let [r, g, b] = self.0;
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// Reads `#rrggbb`, in either case; `None` for anything else.
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.is_ascii() {
            return None;
        }
        let channel = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
        Some(Self([channel(0)?, channel(2)?, channel(4)?]))
    }
}

impl Serialize for Rgb {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("not a #rrggbb colour: {text}")))
    }
}

/// The colours that may be chosen over the theme in one appearance, light
/// or dark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickColor {
    /// The accent, and what follows it: its hover, the colour on it, links,
    /// read ticks, and your own bubbles unless they have a colour of their own.
    Accent,
    /// Your own messages' bubbles.
    BubbleOut,
    /// Others' messages' bubbles.
    BubbleIn,
}

impl QuickColor {
    pub const ALL: [QuickColor; 3] = [Self::Accent, Self::BubbleOut, Self::BubbleIn];

    /// The ready-made colours offered for it in the `dark` or light
    /// appearance: accents that read as text and as buttons on that
    /// appearance's panels, and bubbles under its text colours.
    pub fn presets(self, dark: bool) -> &'static [Rgb; 8] {
        const ACCENT_LIGHT: [Rgb; 8] = [
            Rgb::new(0x5a, 0x48, 0xd6),
            Rgb::new(0x1f, 0x6f, 0xeb),
            Rgb::new(0x0f, 0x76, 0x6e),
            Rgb::new(0x15, 0x80, 0x3d),
            Rgb::new(0xc2, 0x41, 0x0c),
            Rgb::new(0xbe, 0x18, 0x5d),
            Rgb::new(0xb9, 0x1c, 0x1c),
            Rgb::new(0x47, 0x55, 0x69),
        ];
        const ACCENT_DARK: [Rgb; 8] = [
            Rgb::new(0x8b, 0x7c, 0xff),
            Rgb::new(0x58, 0xa6, 0xff),
            Rgb::new(0x2d, 0xd4, 0xbf),
            Rgb::new(0x4a, 0xde, 0x80),
            Rgb::new(0xfb, 0x92, 0x3c),
            Rgb::new(0xf4, 0x72, 0xb6),
            Rgb::new(0xf8, 0x71, 0x71),
            Rgb::new(0x94, 0xa3, 0xb8),
        ];
        const OUT_LIGHT: [Rgb; 8] = [
            Rgb::new(0xe5, 0xe1, 0xff),
            Rgb::new(0xd9, 0xfd, 0xd3),
            Rgb::new(0xdb, 0xea, 0xfe),
            Rgb::new(0xcc, 0xfb, 0xf1),
            Rgb::new(0xff, 0xed, 0xd5),
            Rgb::new(0xfc, 0xe7, 0xf3),
            Rgb::new(0xfe, 0xf9, 0xc3),
            Rgb::new(0xe2, 0xe8, 0xf0),
        ];
        const OUT_DARK: [Rgb; 8] = [
            Rgb::new(0x3d, 0x35, 0x91),
            Rgb::new(0x00, 0x5c, 0x4b),
            Rgb::new(0x1e, 0x3a, 0x8a),
            Rgb::new(0x13, 0x4e, 0x4a),
            Rgb::new(0x7c, 0x2d, 0x12),
            Rgb::new(0x83, 0x18, 0x43),
            Rgb::new(0x71, 0x3f, 0x12),
            Rgb::new(0x33, 0x41, 0x55),
        ];
        const IN_LIGHT: [Rgb; 8] = [
            Rgb::new(0xff, 0xff, 0xff),
            Rgb::new(0xf1, 0xf5, 0xf9),
            Rgb::new(0xf5, 0xf1, 0xeb),
            Rgb::new(0xee, 0xf2, 0xff),
            Rgb::new(0xec, 0xfd, 0xf5),
            Rgb::new(0xff, 0xf7, 0xed),
            Rgb::new(0xfd, 0xf2, 0xf8),
            Rgb::new(0xf4, 0xf4, 0xf5),
        ];
        const IN_DARK: [Rgb; 8] = [
            Rgb::new(0x1f, 0x24, 0x33),
            Rgb::new(0x20, 0x2c, 0x33),
            Rgb::new(0x26, 0x26, 0x26),
            Rgb::new(0x1e, 0x29, 0x3b),
            Rgb::new(0x1c, 0x2a, 0x26),
            Rgb::new(0x2a, 0x23, 0x20),
            Rgb::new(0x2a, 0x1f, 0x2b),
            Rgb::new(0x27, 0x27, 0x2a),
        ];
        match (self, dark) {
            (Self::Accent, false) => &ACCENT_LIGHT,
            (Self::Accent, true) => &ACCENT_DARK,
            (Self::BubbleOut, false) => &OUT_LIGHT,
            (Self::BubbleOut, true) => &OUT_DARK,
            (Self::BubbleIn, false) => &IN_LIGHT,
            (Self::BubbleIn, true) => &IN_DARK,
        }
    }
}

/// Colours chosen over the theme for one appearance. `None` keeps the
/// theme's own; see [`crate::theme::Palette::with_own_colors`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickColors {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<Rgb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bubble_out: Option<Rgb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bubble_in: Option<Rgb>,
}

impl QuickColors {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn get(&self, color: QuickColor) -> Option<Rgb> {
        match color {
            QuickColor::Accent => self.accent,
            QuickColor::BubbleOut => self.bubble_out,
            QuickColor::BubbleIn => self.bubble_in,
        }
    }

    pub fn set(&mut self, color: QuickColor, value: Option<Rgb>) {
        match color {
            QuickColor::Accent => self.accent = value,
            QuickColor::BubbleOut => self.bubble_out = value,
            QuickColor::BubbleIn => self.bubble_in = value,
        }
    }

    /// `palette` with these colours over it, and what follows them derived
    /// again.
    pub fn paint(&self, palette: crate::theme::Palette) -> crate::theme::Palette {
        palette.with_own_colors(
            self.accent.map(Rgb::color32),
            self.bubble_out.map(Rgb::color32),
            self.bubble_in.map(Rgb::color32),
        )
    }
}

/// Which way a wallpaper gradient runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GradientDirection {
    /// From the top to the bottom.
    #[default]
    Vertical,
    /// From the top-left corner to the bottom-right one.
    Diagonal,
}

/// A wallpaper that runs from one colour to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gradient {
    pub from: Rgb,
    pub to: Rgb,
    #[serde(default)]
    pub direction: GradientDirection,
}

impl Gradient {
    const fn new(from: Rgb, to: Rgb, direction: GradientDirection) -> Self {
        Self {
            from,
            to,
            direction,
        }
    }

    /// The gradients offered in the `dark` or light appearance: soft ones
    /// in light, deep ones in dark, so bubbles and doodles read on either
    /// end.
    pub fn presets(dark: bool) -> &'static [Gradient; 8] {
        use GradientDirection::{Diagonal, Vertical};
        const LIGHT: [Gradient; 8] = [
            Gradient::new(
                Rgb::new(0xff, 0xec, 0xd2),
                Rgb::new(0xfc, 0xc6, 0xb0),
                Vertical,
            ),
            Gradient::new(
                Rgb::new(0xe6, 0xd5, 0xfc),
                Rgb::new(0xbf, 0xdb, 0xfe),
                Diagonal,
            ),
            Gradient::new(
                Rgb::new(0xe0, 0xf7, 0xfa),
                Rgb::new(0xb9, 0xcf, 0xf7),
                Vertical,
            ),
            Gradient::new(
                Rgb::new(0xe3, 0xf8, 0xd5),
                Rgb::new(0xb8, 0xe6, 0xc4),
                Diagonal,
            ),
            Gradient::new(
                Rgb::new(0xfb, 0xd5, 0xeb),
                Rgb::new(0xc7, 0xd2, 0xf0),
                Diagonal,
            ),
            Gradient::new(
                Rgb::new(0xf5, 0xf1, 0xeb),
                Rgb::new(0xe6, 0xd5, 0xb8),
                Vertical,
            ),
            Gradient::new(
                Rgb::new(0xd8, 0xf3, 0xee),
                Rgb::new(0xc2, 0xe0, 0xf2),
                Diagonal,
            ),
            Gradient::new(
                Rgb::new(0xed, 0xe7, 0xf6),
                Rgb::new(0xd5, 0xcb, 0xe8),
                Vertical,
            ),
        ];
        const DARK: [Gradient; 8] = [
            Gradient::new(
                Rgb::new(0x0f, 0x20, 0x27),
                Rgb::new(0x20, 0x3a, 0x43),
                Vertical,
            ),
            Gradient::new(
                Rgb::new(0x14, 0x1e, 0x30),
                Rgb::new(0x24, 0x3b, 0x55),
                Diagonal,
            ),
            Gradient::new(
                Rgb::new(0x1f, 0x1c, 0x2c),
                Rgb::new(0x3a, 0x2d, 0x4f),
                Diagonal,
            ),
            Gradient::new(
                Rgb::new(0x0b, 0x1f, 0x17),
                Rgb::new(0x1d, 0x3b, 0x2a),
                Vertical,
            ),
            Gradient::new(
                Rgb::new(0x2a, 0x0f, 0x12),
                Rgb::new(0x3d, 0x22, 0x14),
                Diagonal,
            ),
            Gradient::new(
                Rgb::new(0x0a, 0x1d, 0x37),
                Rgb::new(0x0f, 0x3b, 0x4c),
                Vertical,
            ),
            Gradient::new(
                Rgb::new(0x16, 0x18, 0x1d),
                Rgb::new(0x2c, 0x30, 0x38),
                Vertical,
            ),
            Gradient::new(
                Rgb::new(0x23, 0x11, 0x33),
                Rgb::new(0x12, 0x20, 0x3a),
                Diagonal,
            ),
        ];
        if dark { &DARK } else { &LIGHT }
    }
}

/// The conversation's background: the active theme's own chat colour, one
/// of the colours WhatsApp's wallpaper picker offers, a colour of the
/// reader's own, or a gradient. The named colours are stored by name as
/// before; the reader's own as `{"custom": "#rrggbb"}` and a gradient as
/// `{"gradient": {"from": .., "to": .., "direction": ..}}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperColor {
    /// The active palette's `chat` colour, so a custom theme sets the wallpaper.
    #[default]
    Theme,
    Beige,
    Cruise,
    Scandal,
    MonteCarlo,
    HawkesBlue,
    Downy,
    Seagull,
    Quartz,
    VeryLightGrey,
    Orinoco,
    Tusk,
    CapeHoney,
    Caramel,
    RoseBud,
    Bittersweet,
    RadicalRed,
    MandarinOrange,
    Flamingo,
    Buccaneer,
    BreakerBay,
    Pelorous,
    ToryBlue,
    Fiord,
    Cinder,
    Tolopea,
    Solitude,
    Canary,
    WillowBrook,
    Black,
    Nordic,
    CardinGreen,
    Tangaroa,
    Tiber,
    BlackRussian,
    Nero,
    Marshland,
    Maire,
    BlackMagic,
    CocoaBrown,
    WoodBark,
    SealBrown,
    SealBrownDarker,
    SealBrownLight,
    Cyprus,
    BlueWhale,
    BlackPearl,
    DarkTolopea,
    Woodsmoke,
    MaireTwo,
    /// A colour of the reader's own.
    Custom(Rgb),
    /// Two colours the background runs between.
    Gradient(Gradient),
}

impl WallpaperColor {
    pub const LIGHT: [Self; 29] = [
        Self::Theme,
        Self::Beige,
        Self::Cruise,
        Self::Scandal,
        Self::MonteCarlo,
        Self::HawkesBlue,
        Self::Downy,
        Self::Seagull,
        Self::Quartz,
        Self::VeryLightGrey,
        Self::Orinoco,
        Self::Tusk,
        Self::CapeHoney,
        Self::Caramel,
        Self::RoseBud,
        Self::Bittersweet,
        Self::RadicalRed,
        Self::MandarinOrange,
        Self::Flamingo,
        Self::Buccaneer,
        Self::BreakerBay,
        Self::Pelorous,
        Self::ToryBlue,
        Self::Fiord,
        Self::Cinder,
        Self::Tolopea,
        Self::Solitude,
        Self::Canary,
        Self::WillowBrook,
    ];

    pub const DARK: [Self; 22] = [
        Self::Theme,
        Self::Black,
        Self::Nordic,
        Self::CardinGreen,
        Self::Tangaroa,
        Self::Tiber,
        Self::BlackRussian,
        Self::Nero,
        Self::Marshland,
        Self::Maire,
        Self::BlackMagic,
        Self::CocoaBrown,
        Self::WoodBark,
        Self::SealBrown,
        Self::SealBrownDarker,
        Self::SealBrownLight,
        Self::Cyprus,
        Self::BlueWhale,
        Self::BlackPearl,
        Self::DarkTolopea,
        Self::Woodsmoke,
        Self::MaireTwo,
    ];

    pub fn choices(dark: bool) -> &'static [Self] {
        if dark { &Self::DARK } else { &Self::LIGHT }
    }

    /// The colour's English name. The interface translates [`Self::Theme`]'s.
    pub fn label(self) -> &'static str {
        match self {
            Self::Theme => "Theme",
            Self::Beige => "Beige",
            Self::Cruise => "Cruise",
            Self::Scandal => "Scandal",
            Self::MonteCarlo => "Monte Carlo",
            Self::HawkesBlue => "Hawkes Blue",
            Self::Downy => "Downy",
            Self::Seagull => "Seagull",
            Self::Quartz => "Quartz",
            Self::VeryLightGrey => "Very light grey",
            Self::Orinoco => "Orinoco",
            Self::Tusk => "Tusk",
            Self::CapeHoney => "Cape honey",
            Self::Caramel => "Caramel",
            Self::RoseBud => "Rose bud",
            Self::Bittersweet => "Bittersweet",
            Self::RadicalRed => "Radical red",
            Self::MandarinOrange => "Mandarin Orange",
            Self::Flamingo => "Flamingo",
            Self::Buccaneer => "Buccaneer",
            Self::BreakerBay => "Breaker Bay",
            Self::Pelorous => "Pelorous",
            Self::ToryBlue => "Tory Blue",
            Self::Fiord => "Fiord",
            Self::Cinder => "Cinder",
            Self::Tolopea => "Tolopea",
            Self::Solitude => "Solitude",
            Self::Canary => "Canary",
            Self::WillowBrook => "Willow Brook",
            Self::Black => "Black",
            Self::Nordic => "Nordic",
            Self::CardinGreen => "Cardin Green",
            Self::Tangaroa => "Tangaroa",
            Self::Tiber => "Tiber",
            Self::BlackRussian => "Black Russian",
            Self::Nero => "Nero",
            Self::Marshland => "Marshland",
            Self::Maire => "Maire",
            Self::BlackMagic => "Black Magic",
            Self::CocoaBrown => "Cocoa Brown",
            Self::WoodBark => "Wood Bark",
            Self::SealBrown => "Seal Brown",
            Self::SealBrownDarker => "Seal Brown Darker",
            Self::SealBrownLight => "Seal Brown Light",
            Self::Cyprus => "Cyprus",
            Self::BlueWhale => "Blue Whale",
            Self::BlackPearl => "Black Pearl",
            Self::DarkTolopea => "Tolopea",
            Self::Woodsmoke => "Woodsmoke",
            Self::MaireTwo => "Maire 2",
            Self::Custom(_) => "Custom colour",
            Self::Gradient(_) => "Gradient",
        }
    }

    /// A fixed colour's value; `None` for [`Self::Theme`], which follows the
    /// palette. A gradient's is the colour halfway along it, which stands
    /// for it where one colour is drawn.
    pub fn rgb(self) -> Option<[u8; 3]> {
        Some(match self {
            Self::Theme => return None,
            Self::Custom(color) => color.0,
            Self::Gradient(gradient) => {
                // As the gradient is painted halfway along.
                let half = gradient
                    .from
                    .color32()
                    .lerp_to_gamma(gradient.to.color32(), 0.5);
                Rgb::of(half).0
            }
            Self::Beige => [245, 241, 235],
            Self::Cruise => [187, 228, 229],
            Self::Scandal => [174, 216, 199],
            Self::MonteCarlo => [122, 203, 165],
            Self::HawkesBlue => [203, 218, 236],
            Self::Downy => [102, 210, 213],
            Self::Seagull => [99, 189, 207],
            Self::Quartz => [214, 208, 240],
            Self::VeryLightGrey => [206, 206, 206],
            Self::Orinoco => [209, 218, 190],
            Self::Tusk => [230, 225, 177],
            Self::CapeHoney => [254, 239, 169],
            Self::Caramel => [254, 210, 151],
            Self::RoseBud => [253, 154, 155],
            Self::Bittersweet => [253, 103, 105],
            Self::RadicalRed => [251, 70, 104],
            Self::MandarinOrange => [146, 32, 64],
            Self::Flamingo => [220, 110, 79],
            Self::Buccaneer => [100, 77, 82],
            Self::BreakerBay => [81, 126, 126],
            Self::Pelorous => [49, 144, 187],
            Self::ToryBlue => [53, 85, 138],
            Self::Fiord => [85, 98, 111],
            Self::Cinder => [29, 35, 38],
            Self::Tolopea => [48, 30, 52],
            Self::Solitude => [236, 240, 241],
            Self::Canary => [255, 254, 162],
            Self::WillowBrook => [231, 232, 210],
            Self::Black => [22, 23, 23],
            Self::Nordic => [15, 36, 36],
            Self::CardinGreen => [18, 38, 31],
            Self::Tangaroa => [17, 30, 39],
            Self::Tiber => [14, 33, 37],
            Self::BlackRussian => [31, 29, 37],
            Self::Nero => [33, 33, 33],
            Self::Marshland => [31, 33, 28],
            Self::Maire => [35, 35, 27],
            Self::BlackMagic => [38, 36, 25],
            Self::CocoaBrown => [38, 31, 23],
            Self::WoodBark => [38, 23, 23],
            Self::SealBrown => [38, 15, 16],
            Self::SealBrownDarker => [25, 5, 11],
            Self::SealBrownLight => [33, 16, 12],
            Self::Cyprus => [10, 29, 37],
            Self::BlueWhale => [13, 21, 35],
            Self::BlackPearl => [13, 15, 17],
            Self::DarkTolopea => [17, 11, 18],
            Self::Woodsmoke => [30, 31, 31],
            Self::MaireTwo => [35, 35, 31],
        })
    }

    /// The colour drawn under `palette`: [`Self::Theme`] is its chat colour,
    /// read at draw time so a theme switch or Omarchy reload shows at once.
    pub fn color32(self, palette: &crate::theme::Palette) -> egui::Color32 {
        match self.rgb() {
            Some([r, g, b]) => egui::Color32::from_rgb(r, g, b),
            None => palette.chat,
        }
    }

    /// What the conversation is painted with under `palette`: the gradient's
    /// two colours, or the one colour [`Self::color32`] gives.
    pub fn fill(self, palette: &crate::theme::Palette) -> crate::wallpaper::Fill {
        match self {
            Self::Gradient(gradient) => crate::wallpaper::Fill::Gradient {
                from: gradient.from.color32(),
                to: gradient.to.color32(),
                direction: gradient.direction,
            },
            color => crate::wallpaper::Fill::Solid(color.color32(palette)),
        }
    }
}

/// How long MultiZap may go without input before the app lock locks it:
/// WhatsApp Web's three choices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoLock {
    OneMinute,
    #[default]
    FifteenMinutes,
    OneHour,
}

impl AutoLock {
    pub const ALL: [AutoLock; 3] = [Self::OneMinute, Self::FifteenMinutes, Self::OneHour];

    pub fn duration(self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Self::OneMinute => 60,
            Self::FifteenMinutes => 15 * 60,
            Self::OneHour => 60 * 60,
        })
    }

    pub fn label(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        match self {
            Self::OneMinute => crate::i18n::gettext(locale, "After 1 minute"),
            Self::FifteenMinutes => crate::i18n::gettext(locale, "After 15 minutes"),
            Self::OneHour => crate::i18n::gettext(locale, "After 1 hour"),
        }
    }
}

/// Which chats show one notification, then stay quiet for ten minutes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationLimit {
    #[default]
    Off,
    Direct,
    Group,
    Both,
}

impl NotificationLimit {
    pub const ALL: [NotificationLimit; 4] = [Self::Off, Self::Direct, Self::Group, Self::Both];

    /// Whether a chat of this kind is limited.
    pub fn applies(self, is_group: bool) -> bool {
        match self {
            Self::Off => false,
            Self::Direct => !is_group,
            Self::Group => is_group,
            Self::Both => true,
        }
    }

    pub fn label(self, locale: crate::i18n::Locale) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Off => crate::i18n::gettext(locale, "Off"),
            Self::Direct => crate::i18n::gettext(locale, "Direct messages"),
            Self::Group => crate::i18n::gettext(locale, "Groups"),
            Self::Both => crate::i18n::gettext(locale, "Direct messages and groups"),
        }
    }
}

/// The sound a new-message notification makes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationSound {
    /// Pidgin's message sound, the default for new messages.
    #[default]
    #[serde(alias = "chime")]
    Receive,
    /// Pidgin's alert sound, the default for mentions and replies to us.
    #[serde(alias = "ripple")]
    Alert,
    /// Whatever the operating system plays for notifications.
    System,
    /// No sound.
    None,
    /// An audio file MultiZap plays itself.
    Custom(std::path::PathBuf),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// [`SETTINGS_VERSION`] when written; missing, and so 0, in older files.
    #[serde(default)]
    pub version: u32,
    pub theme: ThemeChoice,
    /// Whether a `"system"` theme is really Messages. The file says
    /// `"system"` for Messages, which releases before it read as Follow
    /// system instead of rejecting the whole file; this marks the rest.
    #[serde(skip_serializing)]
    pub(crate) messages_theme: bool,
    /// The interface's typeface.
    pub font: FontChoice,
    /// The size of messages' text, their quotes' and the composer's, in
    /// points, within [`MESSAGE_TEXT_SIZES`].
    pub message_text_size: f32,
    /// Windows and Linux: draw MultiZap's own title bar and window buttons
    /// instead of the desktop's. On by default on Windows, where the desktop's
    /// bar is a plain strip; off on Linux, whose desktops draw their own, and
    /// on some Intel graphics drivers a frameless window shows a black band at
    /// the top and its clicks land below where they are drawn (Spotifast
    /// #348, #554), which turning it off cures.
    pub custom_titlebar: bool,
    /// Interface language. `None` follows the operating system's locale.
    pub interface_language: Option<crate::i18n::Locale>,
    /// Filename of the selected local JSON palette.
    pub custom_theme: Option<String>,
    #[serde(
        default,
        deserialize_with = "fastframe_theme::read_cached_theme",
        skip_serializing_if = "Option::is_none"
    )]
    pub custom_theme_cache: Option<crate::theme::CustomTheme>,
    #[serde(
        default,
        deserialize_with = "fastframe_theme::read_cached_theme",
        skip_serializing_if = "Option::is_none"
    )]
    pub system_theme_cache: Option<crate::theme::CustomTheme>,
    /// The palettes Follow system shows in light and in dark mode. An empty
    /// slot is MultiZap's own palette for that mode.
    #[serde(default, skip_serializing_if = "fastframe_theme::Pair::is_default")]
    pub theme_pair: fastframe_theme::Pair<crate::theme::Palette>,
    /// Colours chosen over whatever theme is drawn in the light appearance.
    #[serde(default, skip_serializing_if = "QuickColors::is_empty")]
    pub light_colors: QuickColors,
    /// The same in the dark appearance.
    #[serde(default, skip_serializing_if = "QuickColors::is_empty")]
    pub dark_colors: QuickColors,
    /// egui zoom factor, within [`ZOOM_RANGE`].
    pub zoom: f32,
    pub sidebar_width: f32,
    /// Width of the search pane beside the open chat.
    pub search_pane_width: f32,
    /// Width of the info panel beside the open chat.
    pub info_pane_width: f32,
    /// Width of the second account's pane, beside the first.
    pub beside_pane_width: f32,
    /// How the column of accounts stands at the window's left while two or
    /// more numbers are linked: full, compact or hidden. Changed from its
    /// header and Settings, and shown again from the account switcher. Its
    /// own key, so a release before it reads `show_account_column` as
    /// missing and shows the column rather than refusing the whole file.
    #[serde(alias = "show_account_column")]
    pub account_column: AccountColumn,
    /// The order of the rail's movable destinations, and which are hidden.
    pub rail: crate::model::RailLayout,
    /// The page every account opens on at start.
    pub start_page: StartPage,
    /// The last of the rail's top pages on screen, kept while `start_page`
    /// is Last used.
    pub last_page: crate::model::HomePage,
    /// How tall the chat list's rows are.
    pub chat_density: ChatDensity,
    /// Whether a chat row shows its last message under the name. Hidden,
    /// it still says who is typing or recording, and a draft.
    pub show_chat_preview: bool,
    /// Whether Enter sends. Off, Enter adds a line and Ctrl+Enter (Cmd+Enter
    /// on macOS) sends.
    pub enter_sends: bool,
    /// Send read receipts, subject to the account privacy setting.
    pub send_read_receipts: bool,
    /// Send typing state while composing.
    pub send_typing: bool,
    /// Download attachments when they enter view instead of on click.
    #[serde(alias = "auto_download_images")]
    pub auto_download: bool,
    /// Show the default doodle wallpaper behind conversations.
    pub show_wallpaper: bool,
    /// Colour selected in the wallpaper picker.
    pub wallpaper_color: WallpaperColor,
    /// Colour selected for the dark wallpaper picker.
    pub dark_wallpaper_color: WallpaperColor,
    /// MultiZap's own copy of the chosen wallpaper image, drawn in place of the
    /// colour and doodles in light and dark mode alike.
    pub wallpaper_image: Option<std::path::PathBuf>,
    /// Last open chat, restored at startup.
    pub last_chat: Option<String>,
    /// The hint bar under the composer, hidden with its × and shown again
    /// from the Keyboard shortcuts dialog.
    pub show_shortcut_hints: bool,
    /// Recently used emoji, newest first.
    pub recent_emoji: Vec<String>,
    /// Emoji reaction usage on this device, most-used first (recent breaks ties).
    pub reaction_emoji: Vec<(String, u32)>,
    /// User GIPHY API key. Empty uses the optional built-in key.
    pub giphy_key: String,
    /// Keep the app linked in the tray when the window closes. On macOS,
    /// where a closed MultiZap always stays in the Dock, whether it has a
    /// menu-bar item.
    pub keep_running_in_background: bool,
    /// Desktop notifications while away from the chat.
    pub notifications: bool,
    /// Notifications name the chat and sender and show the message. Off,
    /// every one says only "New message", as behind the app lock.
    pub notification_content: bool,
    /// Sound for new messages, in one-to-one chats and groups alike.
    pub message_sound: NotificationSound,
    /// Sound for group messages that mention us or reply to one of ours, as
    /// Pidgin alerts when someone says your name in a chat.
    pub mention_sound: NotificationSound,
    /// Play the message sound for ordinary group messages. Mentions and
    /// replies to us sound either way.
    pub group_sounds: bool,
    /// Folder for new downloads. `None` keeps them in the cache. Files
    /// already downloaded stay where they are when this changes.
    pub download_folder: Option<std::path::PathBuf>,
    /// The folder of the last Save as, where the next one opens, as the last
    /// open chat is remembered: kept, never shown or chosen in Settings. A
    /// folder gone by then gives way to the downloads folder.
    pub last_save_folder: Option<std::path::PathBuf>,
    /// Archived chats stay archived when a message arrives or is sent, as
    /// with the phone's "Keep chats archived". Off, a new message brings the
    /// chat back to the list.
    pub keep_chats_archived: bool,
    /// Proxy for WhatsApp, media, and updates, such as
    /// `socks5h://127.0.0.1:9050`. Empty follows `ALL_PROXY` / `HTTPS_PROXY`.
    pub proxy: String,
    /// Ask GitHub once a day whether a newer release exists.
    pub check_for_updates: bool,
    /// Download verified updates in the background; restarting remains explicit.
    pub download_updates_automatically: bool,
    /// Voice and audio playback speed multiplier.
    pub voice_speed: f32,
    /// Pause other apps' media while recording, or while a voice message,
    /// audio, or video plays with sound.
    pub pause_other_media: bool,
    /// The two switches `pause_other_media` replaced, read once and folded
    /// into it by [`Settings::load`].
    #[serde(skip_serializing)]
    pub pause_media_while_recording: Option<bool>,
    #[serde(skip_serializing)]
    pub pause_media_while_playing: Option<bool>,
    /// The last choice of the new-contact dialog's "Save to phone" box, which
    /// starts the next one and applies when a contact is renamed.
    pub save_contacts_to_phone: bool,
    /// Legacy plaintext code, accepted once and rewritten as a verifier.
    #[serde(skip_serializing)]
    pub chat_lock_code: Option<String>,
    /// Salted PBKDF2 verifier for the local locked-chats code, `salt$hash`.
    pub chat_lock_code_hash: Option<String>,
    /// The one-time locked-chat code hint has been opened.
    pub chat_lock_hint_dismissed: bool,
    /// Salted, slow verifier of the app lock password
    /// ([`crate::app_lock::verifier`]); `None` leaves the app lock off.
    pub app_lock_hash: Option<String>,
    /// How long MultiZap may go unused before the app lock locks it.
    pub app_lock_after: AutoLock,
    /// SHA-256 of the access token AI assistants present
    /// ([`crate::mcp::policy::verifier`]); `None` until one is made. The token
    /// itself is shown once and never kept.
    pub mcp_token_hash: Option<String>,
    /// Unix seconds the access token was made.
    pub mcp_token_created: Option<i64>,
    /// The key that turns chat ids into the references assistants see
    /// ([`crate::mcp::policy::ChatRefs`]), in hex; made with the first token.
    pub mcp_ref_key: Option<String>,
    /// The built-in AI's provider, models and address, and which providers
    /// have a key in the keyring (`docs/specs/ia-integrada.md`). The keys
    /// themselves are never here.
    pub ai: crate::ai::AiSettings,
    /// Last window width in logical pixels (points at zoom 1), remembered
    /// across restarts; see [`fastframe_shell::window::Geometry`]. `None`
    /// uses the default size.
    pub window_width: Option<f32>,
    /// Last window height in logical pixels. See [`Self::window_width`].
    pub window_height: Option<f32>,
    /// Last window position in logical pixels, as
    /// `ViewportBuilder::with_position` takes it. `None` lets the window
    /// manager place the window, which is also the case on Wayland where the
    /// position is not known.
    pub window_x: Option<f32>,
    /// Last window vertical position. See [`Self::window_x`].
    pub window_y: Option<f32>,
    /// Whether the window was maximized when it last closed.
    pub window_maximized: bool,
    /// The microphone, speaker and camera picked in Settings, for recording,
    /// playback and calls alike.
    pub devices: DevicePreferences,
}

/// The devices picked in Settings, each by the system's own id for it
/// (fastframe-audio's `DeviceId`, or the camera's id), with the name the
/// machine gave it when it was picked or last seen.
///
/// `None` is the system default for sound, and the first camera the machine
/// reports for video, since a camera has no system default. A device that is
/// unplugged keeps its id here, so it is used again once it comes back; until
/// then the default stands in for it, and its saved name says which it was.
/// Matching is by id only: the name is for showing. A file from before names
/// were saved has none until the device is seen again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevicePreferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microphone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microphone_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_name: Option<String>,
}

impl DevicePreferences {
    /// The choice for one kind of device.
    pub fn get(&self, kind: crate::calls::DeviceKind) -> Option<&str> {
        match kind {
            crate::calls::DeviceKind::Microphone => self.microphone.as_deref(),
            crate::calls::DeviceKind::Speaker => self.speaker.as_deref(),
            crate::calls::DeviceKind::Camera => self.camera.as_deref(),
        }
    }

    /// The saved name of the device picked for one kind, if one was saved.
    pub fn name(&self, kind: crate::calls::DeviceKind) -> Option<&str> {
        match kind {
            crate::calls::DeviceKind::Microphone => self.microphone_name.as_deref(),
            crate::calls::DeviceKind::Speaker => self.speaker_name.as_deref(),
            crate::calls::DeviceKind::Camera => self.camera_name.as_deref(),
        }
    }

    fn slot(
        &mut self,
        kind: crate::calls::DeviceKind,
    ) -> (&mut Option<String>, &mut Option<String>) {
        match kind {
            crate::calls::DeviceKind::Microphone => {
                (&mut self.microphone, &mut self.microphone_name)
            }
            crate::calls::DeviceKind::Speaker => (&mut self.speaker, &mut self.speaker_name),
            crate::calls::DeviceKind::Camera => (&mut self.camera, &mut self.camera_name),
        }
    }

    /// Picks a device for one kind, with the name it is listed under; an
    /// empty id is the default, which keeps no name.
    pub fn set(
        &mut self,
        kind: crate::calls::DeviceKind,
        id: Option<String>,
        name: Option<String>,
    ) {
        let id = id.filter(|id| !id.is_empty());
        let name = id.as_ref().and(name.filter(|name| !name.trim().is_empty()));
        let (slot, saved) = self.slot(kind);
        *slot = id;
        *saved = name;
    }

    /// Takes each picked device's name from the machine's list where it is
    /// listed, so a device renamed, or picked before names were saved, shows
    /// its current name once it is seen. Whether anything changed.
    pub fn refresh_names(&mut self, list: &crate::calls::DeviceList) -> bool {
        use crate::calls::DeviceKind;
        let mut changed = false;
        for kind in [
            DeviceKind::Microphone,
            DeviceKind::Speaker,
            DeviceKind::Camera,
        ] {
            let (id, saved) = self.slot(kind);
            let Some(id) = id.as_deref() else {
                continue;
            };
            let Some(label) = list.label(kind, id) else {
                continue;
            };
            if saved.as_deref() != Some(label) {
                *saved = Some(label.to_owned());
                changed = true;
            }
        }
        changed
    }

    /// Names a device a call could not find by its saved name rather than its
    /// id, when it is the one picked here: the machine no longer lists it, so
    /// the id is all the call has.
    pub fn name_lost(&self, lost: &mut [crate::calls::LostDevice]) {
        for device in lost {
            if self.get(device.kind) == Some(device.name.as_str())
                && let Some(name) = self.name(device.kind)
            {
                device.name = name.to_owned();
            }
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            theme: ThemeChoice::System,
            messages_theme: false,
            font: FontChoice::Inter,
            message_text_size: crate::theme::MESSAGE_TEXT_SIZE,
            custom_titlebar: cfg!(windows),
            interface_language: None,
            custom_theme: None,
            custom_theme_cache: None,
            system_theme_cache: None,
            theme_pair: fastframe_theme::Pair::default(),
            light_colors: QuickColors::default(),
            dark_colors: QuickColors::default(),
            zoom: 1.0,
            sidebar_width: 300.0,
            search_pane_width: 380.0,
            info_pane_width: 380.0,
            beside_pane_width: 440.0,
            account_column: AccountColumn::Full,
            rail: crate::model::RailLayout::default(),
            start_page: StartPage::Chats,
            last_page: crate::model::HomePage::Chats,
            chat_density: ChatDensity::Normal,
            show_chat_preview: true,
            enter_sends: true,
            send_read_receipts: true,
            send_typing: true,
            auto_download: true,
            show_wallpaper: true,
            wallpaper_color: WallpaperColor::Theme,
            dark_wallpaper_color: WallpaperColor::Theme,
            wallpaper_image: None,
            last_chat: None,
            show_shortcut_hints: true,
            recent_emoji: Vec::new(),
            reaction_emoji: Vec::new(),
            giphy_key: String::new(),
            keep_running_in_background: true,
            notifications: true,
            notification_content: true,
            message_sound: NotificationSound::Receive,
            mention_sound: NotificationSound::Alert,
            group_sounds: true,
            download_folder: None,
            last_save_folder: None,
            keep_chats_archived: true,
            proxy: String::new(),
            check_for_updates: true,
            download_updates_automatically: false,
            save_contacts_to_phone: true,
            voice_speed: 1.0,
            pause_other_media: true,
            pause_media_while_recording: None,
            pause_media_while_playing: None,
            chat_lock_code: None,
            chat_lock_code_hash: None,
            chat_lock_hint_dismissed: false,
            app_lock_hash: None,
            app_lock_after: AutoLock::default(),
            mcp_token_hash: None,
            mcp_token_created: None,
            mcp_ref_key: None,
            ai: crate::ai::AiSettings::default(),
            window_width: None,
            window_height: None,
            window_x: None,
            window_y: None,
            window_maximized: false,
            devices: DevicePreferences::default(),
        }
    }
}

/// The settings file's format. Files without a version predate it and are
/// migrated once by [`Settings::load`]:
///
/// 1. The wallpaper colours that were the defaults (Beige, and Black in dark
///    mode) become [`WallpaperColor::Theme`], the new default.
/// 2. The platform's font, the former default, becomes Inter, the new one.
pub const SETTINGS_VERSION: u32 = 3;

/// Optional build-time GIPHY key from `MULTIZAP_GIPHY_KEY`. A build without
/// the secret sets it empty, which [`Settings::effective_giphy_key`] reads
/// as no key.
pub const BUILT_IN_GIPHY_KEY: Option<&str> = option_env!("MULTIZAP_GIPHY_KEY");

/// The settings' fields that hold a secret, or a proxy's address, which may
/// carry its password: [`Settings`]' `Debug` never shows them.
const SECRET_FIELDS: &[&str] = &[
    "giphy_key",
    "proxy",
    "chat_lock_code",
    "chat_lock_code_hash",
    "app_lock_hash",
    "mcp_token_hash",
    "mcp_ref_key",
];

impl std::fmt::Debug for Settings {
    /// The settings as their file holds them, with what [`SECRET_FIELDS`]
    /// names left out, so that no `{:?}`, in a log or a failed assertion,
    /// ever shows a key, a verifier or a proxy's password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut value = serde_json::to_value(self).map_err(|_| std::fmt::Error)?;
        if let Some(fields) = value.as_object_mut() {
            for name in SECRET_FIELDS {
                if let Some(field) = fields.get_mut(*name)
                    && !field.is_null()
                    && field.as_str() != Some("")
                {
                    *field = "<redacted>".into();
                }
            }
        }
        write!(f, "Settings {value:#}")
    }
}

impl Settings {
    pub fn wallpaper_color_for(&self, dark: bool) -> WallpaperColor {
        if dark {
            self.dark_wallpaper_color
        } else {
            self.wallpaper_color
        }
    }

    /// The wallpaper colour for `palette`, with Theme resolved against it.
    pub fn wallpaper_background(&self, palette: &crate::theme::Palette) -> egui::Color32 {
        self.wallpaper_color_for(palette.dark).color32(palette)
    }

    /// What the conversation is painted with under `palette`.
    pub fn wallpaper_fill(&self, palette: &crate::theme::Palette) -> crate::wallpaper::Fill {
        self.wallpaper_color_for(palette.dark).fill(palette)
    }

    /// The colours chosen over the theme in the `dark` or light appearance.
    pub fn quick_colors(&self, dark: bool) -> &QuickColors {
        if dark {
            &self.dark_colors
        } else {
            &self.light_colors
        }
    }

    pub fn quick_colors_mut(&mut self, dark: bool) -> &mut QuickColors {
        if dark {
            &mut self.dark_colors
        } else {
            &mut self.light_colors
        }
    }

    /// The palette drawn once the appearance is resolved to `dark`: the
    /// theme's ([`Self::palette_for`]), with the quick colours of its own
    /// appearance over it.
    pub(crate) fn painted_palette(&self, dark: bool) -> crate::theme::Palette {
        let palette = self.palette_for(dark).with_signature();
        self.quick_colors(palette.dark).paint(palette)
    }

    /// The palette a theme file or the desktop fixes, whatever the system's
    /// appearance: the chosen local theme, or the live Omarchy palette while
    /// Follow system is on. Its base decides light or dark.
    pub(crate) fn cached_palette(&self) -> Option<crate::theme::Palette> {
        let theme = if self.custom_theme.is_some() {
            self.custom_theme_cache.as_ref()
        } else if self.theme == ThemeChoice::System {
            self.system_theme_cache.as_ref()
        } else {
            None
        };
        theme.map(|theme| theme.palette)
    }

    /// Whether the window is light or dark: the fixed palette's base, else
    /// the theme choice, else the system's own appearance.
    pub(crate) fn theme_preference(&self) -> egui::ThemePreference {
        match self.cached_palette() {
            Some(palette) if palette.dark => egui::ThemePreference::Dark,
            Some(_) => egui::ThemePreference::Light,
            None => match self.theme {
                ThemeChoice::Dark => egui::ThemePreference::Dark,
                ThemeChoice::Light => egui::ThemePreference::Light,
                // Messages follows the system's appearance, as Messages does.
                ThemeChoice::System | ThemeChoice::Messages => egui::ThemePreference::System,
            },
        }
    }

    /// The palette to draw once the appearance is resolved to `dark`. A
    /// fixed palette wins; a chosen local theme whose colours are not cached
    /// yet keeps MultiZap's own palette rather than flashing the pair's.
    pub(crate) fn palette_for(&self, dark: bool) -> crate::theme::Palette {
        use crate::theme::Palette;
        if let Some(palette) = self.cached_palette() {
            return palette;
        }
        match self.theme {
            ThemeChoice::System if self.custom_theme.is_some() && dark => Palette::dark(),
            ThemeChoice::System if self.custom_theme.is_some() => Palette::light(),
            choice => self.choice_palette(choice, dark),
        }
    }

    /// The palette `choice` shows while the system's appearance is `dark`,
    /// whatever is chosen now: what its swatches in the theme menu paint.
    /// Messages, Light and Dark are their own; Follow system is the desktop's
    /// palette while Omarchy is followed, else the pair's slot for that mode,
    /// which is MultiZap's own palette while it is empty.
    pub(crate) fn choice_palette(&self, choice: ThemeChoice, dark: bool) -> crate::theme::Palette {
        use crate::theme::Palette;
        match choice {
            ThemeChoice::Messages if dark => Palette::messages(),
            ThemeChoice::Messages => Palette::messages_light(),
            ThemeChoice::Dark => Palette::dark(),
            ThemeChoice::Light => Palette::light(),
            ThemeChoice::System => self.system_theme_cache.as_ref().map_or_else(
                || {
                    self.theme_pair
                        .palette(fastframe_theme::Base::from_dark(dark))
                },
                |theme| theme.palette,
            ),
        }
    }

    /// Returns the user key, built-in key, or `None`.
    pub fn effective_giphy_key(&self) -> Option<String> {
        let own = self.giphy_key.trim();
        if !own.is_empty() {
            return Some(own.to_owned());
        }
        BUILT_IN_GIPHY_KEY
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_owned)
    }

    /// The remembered window geometry for the next window. A size or
    /// position counts only when both of its values are there.
    pub fn window_geometry(&self) -> fastframe_shell::window::Geometry {
        fastframe_shell::window::Geometry {
            size: self
                .window_width
                .zip(self.window_height)
                .map(<[f32; 2]>::from),
            position: self.window_x.zip(self.window_y).map(<[f32; 2]>::from),
            maximized: self.window_maximized,
        }
    }

    /// Stores the window geometry in the settings' own fields.
    pub fn set_window_geometry(&mut self, geometry: fastframe_shell::window::Geometry) {
        (self.window_width, self.window_height) = geometry.size.map(|[w, h]| (w, h)).unzip();
        (self.window_x, self.window_y) = geometry.position.map(|[x, y]| (x, y)).unzip();
        self.window_maximized = geometry.maximized;
    }

    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(contents) => match serde_json::from_str::<Self>(&contents) {
                Ok(mut settings) => {
                    settings.migrate();
                    settings.bound_sizes();
                    settings.fold_legacy_media_pause();
                    if let Some(code) = settings.chat_lock_code.take() {
                        settings.set_chat_lock_code(Some(&code));
                        if let Err(error) = settings.save(path) {
                            log::warn!("could not replace the legacy locked-chat code: {error}");
                        }
                    }
                    settings
                }
                Err(_error) => {
                    log::warn!("settings file is unreadable, using defaults");
                    Self::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                log::warn!("could not read settings: {error}");
                Self::default()
            }
        }
    }

    /// Replaces the settings file whole, never leaving it half written.
    /// Waits for the disk, so never on the thread that draws the window:
    /// there, [`Self::save_to`].
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        fastframe_file::write(path, self.contents()?)
    }

    /// Hands the settings file to `files`, which replaces it off this thread.
    pub fn save_to(&self, files: &fastframe_file::Writer, path: &Path) -> std::io::Result<()> {
        files.write(path, self.contents()?, fastframe_file::Access::Default);
        Ok(())
    }

    fn contents(&self) -> std::io::Result<String> {
        serde_json::to_string_pretty(&self.to_file()?).map_err(std::io::Error::other)
    }

    /// The settings as the file stores them: Messages is written as Follow
    /// system plus a mark, so older releases still read the file.
    fn to_file(&self) -> std::io::Result<serde_json::Value> {
        let mut value = serde_json::to_value(self).map_err(std::io::Error::other)?;
        if self.theme == ThemeChoice::Messages
            && let Some(fields) = value.as_object_mut()
        {
            fields.insert("theme".into(), serde_json::to_value(ThemeChoice::System)?);
            fields.insert("messages_theme".into(), true.into());
        }
        Ok(value)
    }

    /// Brings a file written before [`SETTINGS_VERSION`] up to date. Each
    /// step runs once: the next save records the version, so a colour chosen
    /// again afterwards is kept.
    fn migrate(&mut self) {
        if std::mem::take(&mut self.messages_theme) && self.theme == ThemeChoice::System {
            self.theme = ThemeChoice::Messages;
        }
        if self.version < 1 {
            // Old files store every field, so a default colour cannot be told
            // from a chosen one; the old defaults move to the new one.
            if self.wallpaper_color == WallpaperColor::Beige {
                self.wallpaper_color = WallpaperColor::Theme;
            }
            if self.dark_wallpaper_color == WallpaperColor::Black {
                self.dark_wallpaper_color = WallpaperColor::Theme;
            }
        }
        if self.version < 2 && self.font == FontChoice::System {
            // As with the colours: the old default moves to the new one.
            self.font = FontChoice::Inter;
        }
        if self.version < 3 {
            // Written before keys were bound to an address.
            self.ai.adopt_unbound_key();
        }
        self.version = self.version.max(SETTINGS_VERSION);
    }

    /// Holds a hand-edited or damaged file's zoom and text size to what the
    /// interface offers, as the shortcuts and the controls do.
    fn bound_sizes(&mut self) {
        self.zoom = bounded_zoom(self.zoom);
        self.message_text_size = bounded_message_text_size(self.message_text_size);
    }

    /// Folds the former recording and playback switches into
    /// `pause_other_media`. A file that still has them was last written by a
    /// version without the merged switch, so they win: media keeps pausing
    /// only if neither was turned off, which never pauses music for someone
    /// who asked it not to be. The next save drops them.
    fn fold_legacy_media_pause(&mut self) {
        let recording = self.pause_media_while_recording.take();
        let playing = self.pause_media_while_playing.take();
        if recording.is_some() || playing.is_some() {
            self.pause_other_media = recording.unwrap_or(true) && playing.unwrap_or(true);
        }
    }

    pub fn set_chat_lock_code(&mut self, code: Option<&str>) {
        self.chat_lock_code = None;
        self.chat_lock_code_hash = code
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .map(Self::chat_lock_verifier);
    }

    /// Checking is deliberately slow, so callers memoize the answer.
    pub fn verifies_chat_lock_code(&self, code: &str) -> bool {
        let Some((salt, expected)) = self
            .chat_lock_code_hash
            .as_deref()
            .and_then(|stored| stored.split_once('$'))
        else {
            return false;
        };
        let (Some(salt), Some(expected)) = (unhex(salt), unhex(expected)) else {
            return false;
        };
        ring::pbkdf2::verify(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            CHAT_LOCK_ROUNDS,
            &salt,
            code.trim().as_bytes(),
            &expected,
        )
        .is_ok()
    }

    /// `salt$hash`, both hex. Codes are short enough to be guessed offline,
    /// so the stored form is salted and slow rather than a bare digest.
    fn chat_lock_verifier(code: &str) -> String {
        let salt: [u8; 16] = ring::rand::generate(&ring::rand::SystemRandom::new())
            .expect("the system random generator is unavailable")
            .expose();
        let mut hash = [0u8; 32];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            CHAT_LOCK_ROUNDS,
            &salt,
            code.as_bytes(),
            &mut hash,
        );
        format!("{}${}", hex(&salt), hex(&hash))
    }
}

/// Preferences that belong to one WhatsApp account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountSettings {
    pub send_read_receipts: bool,
    pub send_typing: bool,
    #[serde(alias = "auto_download_images")]
    pub auto_download: bool,
    pub last_chat: Option<String>,
    pub notifications: bool,
    /// Which chats notify once, then stay quiet for ten minutes.
    pub limit_notifications: NotificationLimit,
    pub save_contacts_to_phone: bool,
    /// This account's copy of the chosen chat wallpaper image.
    pub wallpaper_image: Option<std::path::PathBuf>,
    /// Whether this account's phone is asked for older history in the
    /// background. Off by default: it asks the phone for history nobody
    /// scrolled to, so an account that has never turned it on does not.
    pub history_prefetch: bool,
    /// The chip or label the chat list last showed, as
    /// [`crate::model::ListFilter::key`] writes it; `None` shows every chat.
    pub list_filter: Option<String>,
    /// The chip the Calls page last showed, as
    /// [`crate::model::CallFilter::key`] writes it; `None` shows every call.
    pub call_filter: Option<String>,
    /// A name for this account given on this computer, shown instead of the
    /// profile name wherever the window names the account. Never sent to
    /// WhatsApp; `None` uses the profile name.
    pub nickname: Option<String>,
    /// What AI assistants connected through `multizap mcp` may see and do in
    /// this account. Off by default.
    pub mcp: crate::mcp::policy::McpAccess,
    /// Which of this account's chats the built-in AI may read. Off by
    /// default.
    pub ai: crate::ai::AiAccess,
}

impl Default for AccountSettings {
    fn default() -> Self {
        Self {
            send_read_receipts: true,
            send_typing: true,
            auto_download: true,
            last_chat: None,
            notifications: true,
            limit_notifications: NotificationLimit::Off,
            save_contacts_to_phone: true,
            wallpaper_image: None,
            history_prefetch: false,
            list_filter: None,
            call_filter: None,
            nickname: None,
            mcp: crate::mcp::policy::McpAccess::default(),
            ai: crate::ai::AiAccess::default(),
        }
    }
}

impl AccountSettings {
    pub fn from_legacy(settings: &Settings) -> Self {
        Self {
            send_read_receipts: settings.send_read_receipts,
            send_typing: settings.send_typing,
            auto_download: settings.auto_download,
            last_chat: settings.last_chat.clone(),
            notifications: settings.notifications,
            limit_notifications: NotificationLimit::Off,
            save_contacts_to_phone: settings.save_contacts_to_phone,
            wallpaper_image: settings.wallpaper_image.clone(),
            history_prefetch: false,
            list_filter: None,
            call_filter: None,
            nickname: None,
            mcp: crate::mcp::policy::McpAccess::default(),
            ai: crate::ai::AiAccess::default(),
        }
    }

    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(contents) => serde_json::from_str(&contents).unwrap_or_else(|error| {
                log::warn!("account settings are unreadable, using the defaults: {error}");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    /// Replaces the file whole, waiting for the disk: only before the
    /// window's thread is running (the first account's migration).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let contents = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fastframe_file::write(path, contents)
    }

    /// Hands the file to `files`, which replaces it off this thread.
    pub fn save_to(&self, files: &fastframe_file::Writer, path: &Path) -> std::io::Result<()> {
        let contents = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        files.write(path, contents, fastframe_file::Access::Default);
        Ok(())
    }
}

/// Which accounts exist on this computer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountRoster {
    pub next_id: u32,
    pub active: String,
    pub order: Vec<String>,
    /// The account shown beside the active one, in a pane of its own.
    #[serde(default)]
    pub beside: Option<String>,
    /// Accounts taken off the list whose files are not all deleted yet:
    /// written before their deletion starts, so a deletion that fails or is
    /// cut short (the process ending) is tried again at the next start
    /// instead of leaving the account's archive, session and key behind.
    #[serde(default)]
    pub removing: Vec<PendingRemoval>,
}

/// A removed account whose files are still to be deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRemoval {
    pub id: String,
    /// The keyring identity of its archive's key, a digest of the folder's
    /// path: kept because it can only be worked out while the folder exists,
    /// and the key must not outlive the archive.
    #[serde(default)]
    pub key: Option<String>,
}

impl Default for AccountRoster {
    fn default() -> Self {
        Self {
            next_id: 2,
            active: "1".into(),
            order: vec!["1".into()],
            beside: None,
            removing: Vec::new(),
        }
    }
}

impl AccountRoster {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let mut roster = match std::fs::read_to_string(path) {
            Ok(contents) => serde_json::from_str(&contents).map_err(std::io::Error::other)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error),
        };
        roster.sanitize();
        Ok(roster)
    }

    /// Drops ids that cannot be folder names, so a hand-edited file cannot
    /// point state or a later delete at an arbitrary path. Keeps the first
    /// spelling of a repeated id so two workers never share one archive.
    pub fn sanitize(&mut self) {
        let mut seen = HashSet::new();
        self.order
            .retain(|id| crate::model::AccountId::is_safe(id) && seen.insert(id.clone()));
        if !self.order.iter().any(|id| id == &self.active) {
            self.active = self.order.first().cloned().unwrap_or_else(|| "1".into());
        }
        // An account stands beside another, never beside itself.
        if self
            .beside
            .as_ref()
            .is_some_and(|id| id == &self.active || !self.order.contains(id))
        {
            self.beside = None;
        }
        // A pending removal deletes only what no listed account owns: an id
        // that is listed again (a hand-edited file, or account 1 brought back
        // as the default) is a live account, and its files stay.
        let mut pending = HashSet::new();
        let order = &self.order;
        self.removing.retain(|removal| {
            crate::model::AccountId::is_safe(&removal.id)
                && !order.contains(&removal.id)
                && pending.insert(removal.id.clone())
        });
        // Nor is an id still being deleted handed to a new account.
        let highest = self
            .order
            .iter()
            .chain(self.removing.iter().map(|removal| &removal.id))
            .filter_map(|id| id.parse::<u32>().ok())
            .max()
            .unwrap_or(1);
        self.next_id = self.next_id.max(highest + 1).max(2);
    }

    /// Hands the file to `files`, which replaces it off this thread.
    pub fn save_to(&self, files: &fastframe_file::Writer, path: &Path) -> std::io::Result<()> {
        let contents = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        files.write(path, contents, fastframe_file::Access::Default);
        Ok(())
    }

    pub fn allocate(&mut self) -> crate::model::AccountId {
        let id = crate::model::AccountId(self.next_id.to_string());
        self.next_id += 1;
        self.order.push(id.0.clone());
        self.active = id.0.clone();
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `{:?}` shows the settings without their secrets.
    #[test]
    fn debug_leaves_out_keys_verifiers_and_the_proxy() {
        let mut settings = Settings {
            giphy_key: "giphy-test-key".into(),
            proxy: "socks5://user:test-password@127.0.0.1:1080".into(),
            app_lock_hash: Some("lock-test-verifier".into()),
            mcp_token_hash: Some("token-test-verifier".into()),
            mcp_ref_key: Some("ref-test-key".into()),
            ..Settings::default()
        };
        settings.set_chat_lock_code(Some("1234"));
        let shown = format!("{settings:?}");
        for secret in [
            "giphy-test-key",
            "test-password",
            "lock-test-verifier",
            "token-test-verifier",
            "ref-test-key",
            settings.chat_lock_code_hash.as_deref().unwrap(),
        ] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
        assert!(shown.contains("<redacted>"));
        assert!(shown.contains("\"zoom\""), "the rest is shown");
    }

    #[test]
    fn the_built_in_ai_starts_off_and_keeps_no_key_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.ai, crate::ai::AiSettings::default());
        assert_eq!(settings.ai.provider, crate::ai::AiProvider::Anthropic);
        assert_eq!(settings.ai.anthropic_model, "claude-opus-5-5");
        assert_eq!(settings.ai.openai_base_url, "https://api.openai.com/v1");
        assert!(settings.ai.openai_model.is_empty());
        assert!(settings.ai.gemini_model.is_empty());
        assert!(settings.ai.keys.is_empty());
        let account: AccountSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(account.ai, crate::ai::AiAccess::default());
        assert!(!account.ai.enabled);
        assert!(!AccountSettings::from_legacy(&settings).ai.enabled);
        let mut chosen = settings.clone();
        chosen.ai.provider = crate::ai::AiProvider::Gemini;
        chosen.ai.gemini_model = "gemini-test".into();
        chosen.ai.mark_key(crate::ai::AiProvider::Gemini, true);
        let json = serde_json::to_string(&chosen).unwrap();
        let read: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(read.ai, chosen.ai);
    }

    #[test]
    fn theme_defaults_to_follow_system_for_new_and_missing_settings() {
        assert_eq!(ThemeChoice::default(), ThemeChoice::System);
        assert_eq!(Settings::default().theme, ThemeChoice::System);

        let dir = tempfile::tempdir().unwrap();
        let missing_path = dir.path().join("missing-settings.json");
        assert_eq!(Settings::load(&missing_path).theme, ThemeChoice::System);

        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(Settings::load(&path).theme, ThemeChoice::System);
    }

    /// Each theme's name goes through gettext as its own literal, so a
    /// catalog can say it. No catalog translates these yet, and the template
    /// is regenerated on main, so this file's own gettext call proves the
    /// literal. "Messages" is the theme's own name, and stays.
    #[test]
    fn theme_names_are_asked_for_in_the_interface_language() {
        const SOURCE: &str = include_str!("settings.rs");
        for choice in ThemeChoice::ALL {
            let shown = choice.said(crate::i18n::Locale::default());
            assert_eq!(shown, choice.label(), "{choice:?}");
            if *choice != ThemeChoice::Messages {
                assert!(
                    SOURCE.contains(&format!("gettext(locale, \"{}\")", choice.label())),
                    "{choice:?}: {:?} is not a gettext literal",
                    choice.label()
                );
            }
        }
    }

    #[test]
    fn explicitly_saved_themes_survive_load_and_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");

        for theme in [
            ThemeChoice::Dark,
            ThemeChoice::Light,
            ThemeChoice::System,
            ThemeChoice::Messages,
        ] {
            let settings = Settings {
                theme,
                ..Settings::default()
            };
            settings.save(&path).unwrap();
            assert_eq!(Settings::load(&path).theme, theme);
        }
    }

    #[test]
    fn earlier_bundled_sound_names_still_load() {
        let settings: Settings =
            serde_json::from_str(r#"{"message_sound":"chime","mention_sound":"ripple"}"#).unwrap();
        assert_eq!(settings.message_sound, NotificationSound::Receive);
        assert_eq!(settings.mention_sound, NotificationSound::Alert);
    }

    #[test]
    fn the_former_group_sound_gives_way_to_mentions_and_quiet_groups() {
        // Group sound used to play for every group message; it is dropped,
        // and groups follow the message sound until they are silenced.
        let settings: Settings =
            serde_json::from_str(r#"{"message_sound":"system","group_sound":"none"}"#).unwrap();
        assert_eq!(settings.message_sound, NotificationSound::System);
        assert_eq!(settings.mention_sound, NotificationSound::Alert);
        assert!(settings.group_sounds);
    }

    /// Settings written before the font could be chosen draw with Inter,
    /// the default; the choice is saved by name.
    #[test]
    fn the_font_defaults_to_inter_and_is_saved_by_name() {
        let older: Settings = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(older.font, FontChoice::Inter);
        let chosen: Settings = serde_json::from_str(r#"{"font":"inter"}"#).unwrap();
        assert_eq!(chosen.font, FontChoice::Inter);
        let saved = serde_json::to_value(&chosen).unwrap();
        assert_eq!(saved["font"], "inter");
    }

    /// A face of one's own is saved with its family, file and index, and
    /// read back as it was; Inter and System keep their old names, so files
    /// written before and after read alike.
    #[test]
    fn a_face_of_ones_own_is_saved_with_its_file() {
        let face = LocalFace {
            family: "Fira Sans".into(),
            path: std::path::PathBuf::from("fonts").join("FiraSans.ttc"),
            index: 2,
        };
        for font in [
            FontChoice::Installed(face.clone()),
            FontChoice::File(face.clone()),
        ] {
            let settings = Settings {
                font: font.clone(),
                ..Settings::default()
            };
            let saved = serde_json::to_value(&settings).unwrap();
            let fields = saved["font"].as_object().expect("a map of one choice");
            let stored = &fields[if matches!(font, FontChoice::File(_)) {
                "file"
            } else {
                "installed"
            }];
            assert_eq!(stored["family"], "Fira Sans");
            assert_eq!(stored["index"], 2);
            let read: Settings = serde_json::from_value(saved).unwrap();
            assert_eq!(read.font, font);
            assert_eq!(read.font.local_face(), Some(&face));
        }
        let system: Settings = serde_json::from_str(r#"{"version":2,"font":"system"}"#).unwrap();
        assert_eq!(system.font, FontChoice::System);
        assert_eq!(system.font.local_face(), None);
        assert_eq!(
            serde_json::to_value(&system).unwrap()["font"],
            "system",
            "older releases still read it"
        );
    }

    /// A file's zoom and message text size are held to what the controls
    /// offer, and a file without the text size gets the default.
    #[test]
    fn zoom_and_text_size_are_bounded_when_read() {
        let (settings, stored) = load_from(r#"{"zoom":7.5,"message_text_size":30}"#);
        assert_eq!(settings.zoom, 2.0);
        assert_eq!(settings.message_text_size, 20.0);
        assert_eq!(stored["zoom"], 2.0);
        assert_eq!(stored["message_text_size"], 20.0);
        let (settings, _) = load_from(r#"{"zoom":0.1,"message_text_size":4}"#);
        assert_eq!(settings.zoom, 0.6);
        assert_eq!(settings.message_text_size, 12.0);
        let (settings, _) = load_from(r#"{"zoom":1.25,"message_text_size":16.5}"#);
        assert_eq!(settings.zoom, 1.25);
        assert_eq!(settings.message_text_size, 16.5);
        let (settings, _) = load_from(r#"{"theme":"dark"}"#);
        assert_eq!(settings.zoom, 1.0);
        assert_eq!(settings.message_text_size, crate::theme::MESSAGE_TEXT_SIZE);
        assert_eq!(bounded_zoom(f32::NAN), 1.0);
        assert_eq!(
            bounded_message_text_size(f32::INFINITY),
            crate::theme::MESSAGE_TEXT_SIZE
        );
    }

    /// The Messages theme is saved by name, and palettes cached before
    /// bubble styles existed keep MultiZap's rounded bubbles.
    #[test]
    fn messages_theme_round_trips_and_old_palettes_keep_whatsapp_bubbles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let settings = Settings {
            theme: ThemeChoice::Messages,
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        // Releases before Messages read the file, and see Follow system.
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["theme"], "system");
        assert_eq!(written["messages_theme"], true);
        assert_eq!(Settings::load(&path).theme, ThemeChoice::Messages);
        // Follow system stays Follow system, without the mark.
        let system = Settings {
            theme: ThemeChoice::System,
            ..Settings::default()
        };
        system.save(&path).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("messages_theme")
        );
        assert_eq!(Settings::load(&path).theme, ThemeChoice::System);
        // Files written by development builds before this still load.
        let parsed: Settings = serde_json::from_str(r#"{"theme":"messages"}"#).expect("parses");
        assert_eq!(parsed.theme, ThemeChoice::Messages);
        let mut cached = serde_json::to_value(crate::theme::Palette::dark()).unwrap();
        cached.as_object_mut().unwrap().remove("bubbles");
        let cached: crate::theme::Palette = serde_json::from_value(cached).unwrap();
        assert_eq!(cached.bubbles, crate::theme::BubbleStyle::Rounded);
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated() {
        let parsed: Settings =
            serde_json::from_str(r#"{"theme":"light","future_field":1}"#).expect("parses");
        assert_eq!(parsed.theme, ThemeChoice::Light);
        assert!(parsed.enter_sends);
        assert!(parsed.check_for_updates);
        assert!(!parsed.download_updates_automatically);
        assert!(parsed.show_wallpaper);
        assert_eq!(parsed.wallpaper_color, WallpaperColor::Theme);
        assert!(parsed.pause_other_media);
        assert_eq!(parsed.window_width, None);
        assert_eq!(parsed.window_height, None);
        assert_eq!(parsed.window_x, None);
        assert_eq!(parsed.window_y, None);
        assert!(!parsed.window_maximized);
    }

    #[test]
    fn the_window_geometry_defaults_to_unset() {
        // Files written before the window was remembered open with the
        // default size.
        let settings = Settings::default();
        assert_eq!(
            settings.window_geometry(),
            fastframe_shell::window::Geometry::default()
        );
        let older: Settings = serde_json::from_str(r#"{"zoom":1.25}"#).unwrap();
        assert_eq!(
            older.window_geometry(),
            fastframe_shell::window::Geometry::default()
        );
        // Half a size or position is no size or position.
        let half = Settings {
            window_width: Some(1280.0),
            window_x: Some(100.0),
            ..Settings::default()
        };
        assert_eq!(
            half.window_geometry(),
            fastframe_shell::window::Geometry::default()
        );
    }

    /// The geometry fastframe-shell remembers lands in the settings' own
    /// fields and comes back from a saved file unchanged.
    #[test]
    fn the_window_geometry_round_trips_through_the_settings_file() {
        let geometry = fastframe_shell::window::Geometry {
            size: Some([1280.0, 800.0]),
            position: Some([100.0, 50.0]),
            maximized: true,
        };
        let mut remembered = Settings {
            zoom: 1.25,
            ..Settings::default()
        };
        remembered.set_window_geometry(geometry);
        assert_eq!(
            (
                remembered.window_width,
                remembered.window_height,
                remembered.window_x,
                remembered.window_y,
                remembered.window_maximized
            ),
            (Some(1280.0), Some(800.0), Some(100.0), Some(50.0), true)
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        remembered.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded, remembered);
        assert_eq!(loaded.window_geometry(), geometry);

        // Without a position (Wayland) none is stored.
        remembered.set_window_geometry(fastframe_shell::window::Geometry {
            position: None,
            ..geometry
        });
        assert_eq!((remembered.window_x, remembered.window_y), (None, None));
    }

    fn load_from(contents: &str) -> (Settings, serde_json::Value) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, contents).unwrap();
        let settings = Settings::load(&path);
        settings.save(&path).unwrap();
        let stored = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        (settings, stored)
    }

    /// The column's former switch reads as Full or Hidden and is written
    /// back under its own key; the modes round-trip, and a mode from a later
    /// release reads as Full rather than refusing the whole file.
    #[test]
    fn the_account_column_reads_the_former_switch() {
        for (stored, mode) in [
            ("true", AccountColumn::Full),
            ("false", AccountColumn::Hidden),
        ] {
            let (settings, file) = load_from(&format!(
                r#"{{"enter_sends":false,"show_account_column":{stored}}}"#
            ));
            assert_eq!(settings.account_column, mode, "{stored}");
            assert!(!settings.enter_sends, "the rest of the file is kept");
            assert!(file.get("show_account_column").is_none());
            assert_eq!(
                file["account_column"],
                serde_json::to_value(mode).unwrap(),
                "{stored}"
            );
        }
        for mode in AccountColumn::ALL {
            let text = serde_json::to_string(&mode).unwrap();
            let (settings, _) = load_from(&format!(r#"{{"account_column":{text}}}"#));
            assert_eq!(settings.account_column, mode, "{text}");
        }
        let (settings, _) = load_from(r#"{"account_column":"floating","enter_sends":false}"#);
        assert_eq!(settings.account_column, AccountColumn::Full);
        assert!(!settings.enter_sends);
        assert_eq!(Settings::default().account_column, AccountColumn::Full);
    }

    /// The layout settings start at their defaults, round-trip, and a rail
    /// list naming a destination this release lacks keeps the rest.
    #[test]
    fn layout_settings_round_trip() {
        use crate::model::{HomePage, RailItem, RailLayout};
        let defaults = Settings::default();
        assert_eq!(defaults.rail, RailLayout::default());
        assert_eq!(defaults.start_page, StartPage::Chats);
        assert_eq!(defaults.last_page, HomePage::Chats);
        assert_eq!(defaults.chat_density, ChatDensity::Normal);
        assert!(defaults.show_chat_preview);

        let rail = RailLayout::default()
            .moved(RailItem::Communities, true)
            .with_shown(RailItem::Calls, false);
        let settings = Settings {
            rail: rail.clone(),
            start_page: StartPage::LastUsed,
            last_page: HomePage::Updates,
            chat_density: ChatDensity::Compact,
            show_chat_preview: false,
            ..Settings::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        settings.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.rail, rail);
        assert_eq!(loaded.start_page, StartPage::LastUsed);
        assert_eq!(loaded.last_page, HomePage::Updates);
        assert_eq!(loaded.chat_density, ChatDensity::Compact);
        assert!(!loaded.show_chat_preview);

        let (settings, _) = load_from(
            r#"{"enter_sends":false,"rail":{"order":["starred","later",7,"updates","starred"],
                "hidden":["archived","later","all_unread"]}}"#,
        );
        assert!(!settings.enter_sends);
        assert_eq!(
            settings.rail.group(true),
            [RailItem::Updates, RailItem::Calls, RailItem::Communities]
        );
        assert_eq!(
            settings.rail.group(false),
            [RailItem::Starred, RailItem::AllUnread, RailItem::Archived]
        );
        assert!(settings.rail.is_hidden(RailItem::AllUnread));
        assert!(
            !settings.rail.is_hidden(RailItem::Archived),
            "Archived is never hidden"
        );
    }

    /// A colour of one's own and a gradient are kept in the same field as a
    /// named wallpaper colour; files with names load as before, and the new
    /// kinds round-trip as `#rrggbb` text.
    #[test]
    fn wallpapers_of_ones_own_share_the_named_colours_field() {
        let (settings, stored) = load_from(
            r#"{"version":2,"wallpaper_color":"cruise","dark_wallpaper_color":"nordic"}"#,
        );
        assert_eq!(settings.wallpaper_color, WallpaperColor::Cruise);
        assert_eq!(settings.dark_wallpaper_color, WallpaperColor::Nordic);
        assert_eq!(stored["wallpaper_color"], "cruise");

        let gradient = Gradient {
            from: Rgb::new(0x14, 0x1e, 0x30),
            to: Rgb::new(0x24, 0x3b, 0x55),
            direction: GradientDirection::Diagonal,
        };
        let (settings, stored) = load_from(
            r##"{"version":2,
                "wallpaper_color":{"custom":"#AbCdEf"},
                "dark_wallpaper_color":{"gradient":{"from":"#141e30","to":"#243b55","direction":"diagonal"}}}"##,
        );
        assert_eq!(
            settings.wallpaper_color,
            WallpaperColor::Custom(Rgb::new(0xab, 0xcd, 0xef))
        );
        assert_eq!(
            settings.dark_wallpaper_color,
            WallpaperColor::Gradient(gradient)
        );
        assert_eq!(stored["wallpaper_color"]["custom"], "#abcdef");
        assert_eq!(stored["dark_wallpaper_color"]["gradient"]["to"], "#243b55");
        assert_eq!(
            stored["dark_wallpaper_color"]["gradient"]["direction"],
            "diagonal"
        );
        // A direction left out is vertical.
        let (settings, _) = load_from(
            r##"{"version":2,"wallpaper_color":{"gradient":{"from":"#000000","to":"#ffffff"}}}"##,
        );
        assert!(matches!(
            settings.wallpaper_color,
            WallpaperColor::Gradient(Gradient {
                direction: GradientDirection::Vertical,
                ..
            })
        ));

        // The colour a single fill stands for is the one halfway along.
        let light = crate::theme::Palette::light();
        let fill = WallpaperColor::Gradient(Gradient {
            from: Rgb::new(0, 100, 200),
            to: Rgb::new(100, 200, 255),
            direction: GradientDirection::Vertical,
        });
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 400.0));
        assert_eq!(
            fill.color32(&light),
            fill.fill(&light).at(area, area.center())
        );
        assert_ne!(fill.color32(&light), egui::Color32::from_rgb(0, 100, 200));
        assert_eq!(
            WallpaperColor::Custom(Rgb::new(1, 2, 3)).color32(&light),
            egui::Color32::from_rgb(1, 2, 3)
        );
        assert!(matches!(
            fill.fill(&light),
            crate::wallpaper::Fill::Gradient { .. }
        ));
        for dark in [false, true] {
            assert_eq!(Gradient::presets(dark).len(), 8);
        }
        assert_eq!(Rgb::parse("#12345"), None);
        assert_eq!(Rgb::parse("123456"), None);
        assert_eq!(Rgb::parse("#12345g"), None);
    }

    /// Quick colours are kept apart for light and dark, written only once
    /// chosen, and paint over the palette of their own appearance.
    #[test]
    fn quick_colours_are_kept_per_appearance() {
        let (settings, stored) = load_from(r#"{"version":2}"#);
        assert!(settings.light_colors.is_empty() && settings.dark_colors.is_empty());
        assert!(stored.get("light_colors").is_none());
        assert!(stored.get("dark_colors").is_none());

        let mut chosen = Settings {
            theme: ThemeChoice::Dark,
            ..Settings::default()
        };
        chosen
            .quick_colors_mut(true)
            .set(QuickColor::Accent, Some(Rgb::new(0xe0, 0x5a, 0x2b)));
        chosen
            .quick_colors_mut(false)
            .set(QuickColor::BubbleIn, Some(Rgb::new(0xf5, 0xf1, 0xeb)));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        chosen.save(&path).unwrap();
        let stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(stored["dark_colors"]["accent"], "#e05a2b");
        assert!(stored["dark_colors"].get("bubble_in").is_none());
        assert_eq!(stored["light_colors"]["bubble_in"], "#f5f1eb");
        let loaded = Settings::load(&path);
        assert_eq!(loaded, chosen);
        assert_eq!(
            loaded.quick_colors(true).get(QuickColor::Accent),
            Some(Rgb::new(0xe0, 0x5a, 0x2b))
        );

        let painted = loaded.painted_palette(true);
        assert_eq!(painted.accent, egui::Color32::from_rgb(0xe0, 0x5a, 0x2b));
        assert_eq!(painted.bubble_in, crate::theme::Palette::dark().bubble_in);
        // A fixed light theme takes the light colours, whatever the system.
        let light = Settings {
            theme: ThemeChoice::Light,
            ..loaded
        };
        let painted = light.painted_palette(true);
        assert!(!painted.dark);
        assert_eq!(painted.bubble_in, egui::Color32::from_rgb(0xf5, 0xf1, 0xeb));
        assert_eq!(painted.accent, crate::theme::Palette::light().accent);
        for color in QuickColor::ALL {
            for dark in [false, true] {
                assert_eq!(color.presets(dark).len(), 8);
            }
        }
    }

    #[test]
    fn removed_settings_are_ignored_and_dropped_on_save() {
        let (settings, stored) = load_from(
            r#"{"enter_sends":false,"label_chips":true,"show_sender_pictures":true,
                "names_from_contacts":false,"collapse_chat_list":false,
                "save_contacts_to_phone":false,"keep_chat_list_position":true}"#,
        );
        assert!(!settings.enter_sends, "the rest of the file still loads");
        assert!(
            !settings.save_contacts_to_phone,
            "the old switch starts the new-contact box"
        );
        for key in [
            "label_chips",
            "show_sender_pictures",
            "names_from_contacts",
            "collapse_chat_list",
            "pause_media_while_recording",
            "pause_media_while_playing",
            "keep_chat_list_position",
        ] {
            assert!(stored.get(key).is_none(), "{key} is dropped on save");
        }
        assert_eq!(stored["pause_other_media"], true);
    }

    #[test]
    fn the_two_media_pause_switches_merge_into_one() {
        let merged = |contents: &str| {
            let (settings, stored) = load_from(contents);
            assert!(stored.get("pause_media_while_recording").is_none());
            assert!(stored.get("pause_media_while_playing").is_none());
            settings.pause_other_media
        };
        assert!(merged(
            r#"{"pause_media_while_recording":true,"pause_media_while_playing":true}"#
        ));
        assert!(!merged(
            r#"{"pause_media_while_recording":false,"pause_media_while_playing":true}"#
        ));
        assert!(!merged(
            r#"{"pause_media_while_recording":true,"pause_media_while_playing":false}"#
        ));
        assert!(!merged(r#"{"pause_media_while_playing":false}"#));
        assert!(merged(r#"{"pause_media_while_recording":true}"#));
        assert!(merged("{}"), "on by default");
        assert!(!merged(r#"{"pause_other_media":false}"#));
    }

    #[test]
    fn damaged_theme_cache_does_not_discard_other_settings() {
        let settings: Settings = serde_json::from_str(r#"{"custom_theme":"mine.json","custom_theme_cache":{"damaged":true},"enter_sends":false}"#).unwrap();
        assert!(!settings.enter_sends);
        assert!(settings.custom_theme_cache.is_none());
        assert_eq!(settings.custom_theme.as_deref(), Some("mine.json"));
    }

    fn pair_theme(filename: &str, base: fastframe_theme::Base) -> crate::theme::CustomTheme {
        let mut palette = <crate::theme::Palette as fastframe_theme::Palette>::base(base);
        palette.accent = egui::Color32::from_rgb(1, 2, 3);
        crate::theme::CustomTheme {
            filename: filename.into(),
            palette,
        }
    }

    #[test]
    fn an_empty_theme_pair_is_left_out_and_the_pair_round_trips() {
        use fastframe_theme::Base;
        let mut settings = Settings::default();
        let value = serde_json::to_value(&settings).unwrap();
        assert!(value.get("theme_pair").is_none(), "empty pairs are omitted");

        let dusk = pair_theme("Dusk.json", Base::Dark);
        assert!(settings.theme_pair.set(Base::Dark, Some(&dusk)));
        let text = serde_json::to_string(&settings).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(value["theme_pair"].get("light").is_none());
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.theme_pair, settings.theme_pair);
        assert_eq!(back.theme_pair.filename(Base::Dark), Some("Dusk.json"));
    }

    #[test]
    fn a_damaged_theme_pair_slot_does_not_discard_other_settings() {
        use fastframe_theme::Base;
        let settings: Settings = serde_json::from_str(
            r#"{"theme_pair":{"light":{"filename":"Dawn.json","palette":{"damaged":true}},"dark":{"palette":{}}},"enter_sends":false}"#,
        )
        .unwrap();
        assert!(!settings.enter_sends, "the rest of the file still loads");
        assert_eq!(settings.theme_pair.filename(Base::Light), Some("Dawn.json"));
        assert_eq!(settings.theme_pair.slot(Base::Light).unwrap().palette, None);
        assert_eq!(settings.theme_pair.filename(Base::Dark), None);
        // A slot whose colours are unreadable is MultiZap's own until the
        // file is read again.
        assert_eq!(settings.palette_for(false), crate::theme::Palette::light());
    }

    #[test]
    fn follow_system_takes_the_pairs_slot_for_the_systems_mode() {
        use crate::theme::Palette;
        use fastframe_theme::Base;
        let mut settings = Settings::default();
        // An empty pair is the Indigo it always was.
        assert_eq!(settings.palette_for(true), Palette::dark());
        assert_eq!(settings.palette_for(false), Palette::light());
        assert_eq!(settings.theme_preference(), egui::ThemePreference::System);

        let dawn = pair_theme("Dawn.json", Base::Light);
        let dusk = pair_theme("Dusk.json", Base::Dark);
        settings.theme_pair.set(Base::Light, Some(&dawn));
        settings.theme_pair.set(Base::Dark, Some(&dusk));
        assert_eq!(settings.palette_for(false), dawn.palette);
        assert_eq!(settings.palette_for(true), dusk.palette);
        assert_eq!(settings.theme_preference(), egui::ThemePreference::System);

        // The pair belongs to Follow system alone; it stays for later.
        settings.theme = ThemeChoice::Light;
        assert_eq!(settings.palette_for(true), Palette::light());
        settings.theme = ThemeChoice::Dark;
        assert_eq!(settings.palette_for(false), Palette::dark());
        settings.theme = ThemeChoice::Messages;
        assert_eq!(settings.palette_for(true), Palette::messages());
        assert_eq!(settings.palette_for(false), Palette::messages_light());
        assert!(!settings.theme_pair.is_default());
    }

    #[test]
    fn a_fixed_palette_beats_the_pair_and_decides_light_or_dark() {
        use crate::theme::Palette;
        use fastframe_theme::Base;
        let mut settings = Settings::default();
        settings
            .theme_pair
            .set(Base::Dark, Some(&pair_theme("Dusk.json", Base::Dark)));
        let dawn = pair_theme("Dawn.json", Base::Light);
        settings.custom_theme = Some(dawn.filename.clone());
        settings.custom_theme_cache = Some(dawn.clone());
        assert_eq!(settings.palette_for(true), dawn.palette);
        assert_eq!(settings.theme_preference(), egui::ThemePreference::Light);

        // Its colours not read yet: MultiZap's own, never the pair's.
        settings.custom_theme_cache = None;
        assert_eq!(settings.palette_for(true), Palette::dark());
        assert_eq!(settings.palette_for(false), Palette::light());

        // The desktop's palette, while Follow system follows it.
        settings.custom_theme = None;
        let mut desktop = pair_theme("omarchy.json", Base::Dark);
        desktop.palette.accent = egui::Color32::GREEN;
        settings.system_theme_cache = Some(desktop.clone());
        assert_eq!(settings.palette_for(false), desktop.palette);
        assert_eq!(settings.theme_preference(), egui::ThemePreference::Dark);
        assert_eq!(
            settings.choice_palette(ThemeChoice::System, false),
            desktop.palette
        );
        assert_eq!(
            settings.choice_palette(ThemeChoice::Light, false),
            Palette::light()
        );
    }

    /// Prisma is chosen as any palette file is: saved by name with its
    /// colours and read back after a restart, left for another theme and
    /// chosen again with the quick colours kept, and offered as the dark half
    /// of Follow system. Its artwork comes with its colours only.
    #[test]
    fn prisma_persists_and_comes_back_with_its_quick_colours() {
        use crate::theme::{PRISMA, Palette, Signature};
        use fastframe_theme::Base;
        let prisma = crate::theme::presets()
            .find(|theme| theme.filename == PRISMA)
            .expect("Prisma ships");
        let choose = |settings: &mut Settings| {
            settings.custom_theme = Some(prisma.filename.clone());
            settings.custom_theme_cache = Some(prisma.clone());
        };
        let blue = Rgb::new(0x7c, 0x8c, 0xff);
        let mut settings = Settings::default();
        choose(&mut settings);
        settings.dark_colors.set(QuickColor::Accent, Some(blue));
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        settings.save(&path).unwrap();

        let mut settings = Settings::load(&path);
        assert_eq!(settings.custom_theme.as_deref(), Some(PRISMA));
        assert_eq!(settings.theme_preference(), egui::ThemePreference::Dark);
        let painted = settings.painted_palette(true);
        assert_eq!(painted.signature, Signature::Prisma);
        assert_eq!(painted.accent, blue.color32());
        assert_eq!(painted.window, prisma.palette.window);
        assert_eq!(painted.bubble_in, prisma.palette.bubble_in);

        // Another theme: MultiZap's own, with the quick colours kept.
        settings.custom_theme = None;
        settings.custom_theme_cache = None;
        settings.theme = ThemeChoice::Dark;
        let other = settings.painted_palette(true);
        assert_eq!(other.signature, Signature::Plain);
        assert_eq!(other.window, Palette::dark().window);
        assert_eq!(settings.dark_colors.accent, Some(blue));
        // And back.
        choose(&mut settings);
        assert_eq!(settings.painted_palette(true), painted);

        // Follow system, with Prisma as the theme for dark mode.
        settings.custom_theme = None;
        settings.custom_theme_cache = None;
        settings.theme = ThemeChoice::System;
        assert!(settings.theme_pair.set(Base::Dark, Some(&prisma)));
        assert_eq!(settings.theme_preference(), egui::ThemePreference::System);
        assert_eq!(settings.painted_palette(true).signature, Signature::Prisma);
        assert_eq!(settings.palette_for(true), prisma.palette);
        assert_eq!(settings.palette_for(false), Palette::light());
    }

    /// The folder of the last Save as is kept across runs without a setting
    /// of its own: older files simply have none.
    #[test]
    fn the_last_save_folder_round_trips_and_older_files_have_none() {
        let (older, _) = load_from(r#"{"zoom": 1.0}"#);
        assert_eq!(older.last_save_folder, None);
        let (settings, stored) = load_from(r#"{"last_save_folder": "D:/PDFs"}"#);
        assert_eq!(
            settings.last_save_folder,
            Some(std::path::PathBuf::from("D:/PDFs"))
        );
        assert_eq!(stored["last_save_folder"], "D:/PDFs");
    }

    #[test]
    fn picked_devices_round_trip_and_older_files_keep_the_defaults() {
        use crate::calls::DeviceKind;

        let older: Settings = serde_json::from_str(r#"{"zoom": 1.0}"#).expect("parses");
        assert_eq!(older.devices, DevicePreferences::default());
        let written = serde_json::to_string(&Settings::default()).expect("writes");
        assert!(
            !written.contains("microphone"),
            "the default writes no device ids: {written}"
        );

        let mut settings = Settings::default();
        settings.devices.set(
            DeviceKind::Microphone,
            Some("alsa_input.usb-mic".into()),
            Some("USB Microphone".into()),
        );
        settings.devices.set(
            DeviceKind::Camera,
            Some("1".into()),
            Some("USB Webcam".into()),
        );
        settings.devices.set(
            DeviceKind::Speaker,
            Some(String::new()),
            Some("Desk".into()),
        );
        assert_eq!(
            settings.devices.get(DeviceKind::Microphone),
            Some("alsa_input.usb-mic")
        );
        assert_eq!(
            settings.devices.get(DeviceKind::Speaker),
            None,
            "an empty id is the default"
        );
        assert_eq!(settings.devices.name(DeviceKind::Speaker), None);
        assert_eq!(
            settings.devices.name(DeviceKind::Camera),
            Some("USB Webcam")
        );
        let read: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).expect("writes"))
                .expect("reads");
        assert_eq!(read.devices, settings.devices);
    }

    /// A file from before names were saved has ids only: it loads, with no
    /// names, and keeps the ids.
    #[test]
    fn picked_devices_from_before_names_load_with_their_ids() {
        use crate::calls::DeviceKind;

        let older: Settings = serde_json::from_str(
            r#"{"devices": {"microphone": "alsa_input.usb-mic", "camera": "1"}}"#,
        )
        .expect("parses");
        assert_eq!(
            older.devices.get(DeviceKind::Microphone),
            Some("alsa_input.usb-mic")
        );
        assert_eq!(older.devices.get(DeviceKind::Camera), Some("1"));
        assert_eq!(older.devices.name(DeviceKind::Microphone), None);
        assert_eq!(older.devices.name(DeviceKind::Camera), None);
    }

    /// A picked device the machine lists again takes the name it has now,
    /// whether it had none saved or another one; one not listed keeps its own.
    #[test]
    fn picked_devices_take_their_current_names_when_seen_again() {
        use crate::calls::{AudioDevice, CameraDevice, DeviceKind, DeviceList};

        let mut devices = DevicePreferences {
            microphone: Some("usb-mic".into()),
            speaker: Some("desk".into()),
            speaker_name: Some("Old Speakers".into()),
            camera: Some("gone".into()),
            camera_name: Some("USB Webcam".into()),
            ..DevicePreferences::default()
        };
        let list = DeviceList {
            microphones: vec![AudioDevice {
                id: "usb-mic".into(),
                label: "USB Microphone".into(),
            }],
            speakers: vec![AudioDevice {
                id: "desk".into(),
                label: "Desk Speakers".into(),
            }],
            cameras: vec![CameraDevice {
                id: "0".into(),
                label: "Integrated Camera".into(),
            }],
        };
        assert!(devices.refresh_names(&list));
        assert_eq!(devices.name(DeviceKind::Microphone), Some("USB Microphone"));
        assert_eq!(devices.name(DeviceKind::Speaker), Some("Desk Speakers"));
        assert_eq!(
            devices.name(DeviceKind::Camera),
            Some("USB Webcam"),
            "an unplugged camera keeps its saved name"
        );
        assert_eq!(devices.get(DeviceKind::Camera), Some("gone"));
        assert!(!devices.refresh_names(&list), "nothing changes twice");
    }

    /// A call names a picked device it cannot find by the saved name, not
    /// the id; a device with no saved name, or another one, is left alone.
    #[test]
    fn a_lost_picked_device_is_named_by_its_saved_name() {
        use crate::calls::{DeviceKind, LostDevice};

        let devices = DevicePreferences {
            microphone: Some("alsa_input.usb-mic".into()),
            camera: Some("cam-1".into()),
            camera_name: Some("USB Webcam".into()),
            ..DevicePreferences::default()
        };
        let mut lost = vec![
            LostDevice {
                kind: DeviceKind::Camera,
                name: "cam-1".into(),
            },
            LostDevice {
                kind: DeviceKind::Microphone,
                name: "alsa_input.usb-mic".into(),
            },
            LostDevice {
                kind: DeviceKind::Speaker,
                name: "Headset".into(),
            },
        ];
        devices.name_lost(&mut lost);
        let names: Vec<&str> = lost.iter().map(|device| device.name.as_str()).collect();
        assert_eq!(names, ["USB Webcam", "alsa_input.usb-mic", "Headset"]);
    }

    #[test]
    fn round_trips_through_disk() {
        let dir = std::env::temp_dir().join(format!("multizap-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        let settings = Settings {
            zoom: 1.25,
            enter_sends: false,
            voice_speed: 1.5,
            pause_other_media: false,
            interface_language: Some(crate::i18n::Locale::German),
            message_sound: NotificationSound::None,
            mention_sound: NotificationSound::Custom("/sounds/ding.wav".into()),
            group_sounds: false,
            ..Settings::default()
        };
        settings.save(&path).expect("saves");
        assert_eq!(Settings::load(&path), settings);
        assert!(
            std::fs::read_to_string(&path)
                .expect("reads")
                .contains(r#""interface_language": "de""#),
            "the language keeps its stable serde name"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_locked_chat_verifier_is_salted_and_rejects_other_codes() {
        let mut settings = Settings::default();
        settings.set_chat_lock_code(Some(" 1234 "));
        assert!(settings.verifies_chat_lock_code("1234"));
        assert!(!settings.verifies_chat_lock_code("1235"));
        assert!(!settings.verifies_chat_lock_code(""));
        let first = settings.chat_lock_code_hash.clone();
        settings.set_chat_lock_code(Some("1234"));
        // A fresh salt every time, so the same code never stores the same value.
        assert_ne!(first, settings.chat_lock_code_hash);
        assert!(settings.verifies_chat_lock_code("1234"));
        settings.set_chat_lock_code(None);
        assert!(!settings.verifies_chat_lock_code("1234"));
    }

    #[test]
    fn legacy_locked_chat_code_is_rewritten_as_a_verifier() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"chat_lock_code":"1234"}"#).unwrap();
        let settings = Settings::load(&path);
        assert!(settings.verifies_chat_lock_code("1234"));
        // The random hex verifier may contain "1234" by chance, so check
        // fields rather than searching the file for the digits.
        let stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(stored.get("chat_lock_code").is_none());
        let verifier = stored["chat_lock_code_hash"].as_str().unwrap();
        assert_ne!(verifier.trim(), "1234");
        assert!(verifier.contains('$'));
    }

    #[test]
    fn wallpaper_palette_contains_the_official_colours() {
        // WhatsApp's 28 light and 21 dark colours, after the theme's own.
        assert_eq!(WallpaperColor::LIGHT.len(), 29);
        assert_eq!(WallpaperColor::DARK.len(), 22);
        assert_eq!(WallpaperColor::LIGHT[0], WallpaperColor::Theme);
        assert_eq!(WallpaperColor::DARK[0], WallpaperColor::Theme);
        assert_eq!(WallpaperColor::Beige.rgb(), Some([245, 241, 235]));
        assert_eq!(WallpaperColor::Black.rgb(), Some([22, 23, 23]));
        assert_eq!(WallpaperColor::WillowBrook.label(), "Willow Brook");
    }

    #[test]
    fn the_theme_wallpaper_is_the_palettes_chat_colour() {
        use crate::theme::Palette;
        let settings = Settings::default();
        assert_eq!(settings.wallpaper_color, WallpaperColor::Theme);
        assert_eq!(settings.dark_wallpaper_color, WallpaperColor::Theme);
        let light = Palette::light();
        let dark = Palette::dark();
        assert_eq!(settings.wallpaper_background(&light), light.chat);
        assert_eq!(settings.wallpaper_background(&dark), dark.chat);
        let mut custom = Palette::dark();
        custom.chat = egui::Color32::from_rgb(30, 30, 46);
        assert_eq!(settings.wallpaper_background(&custom), custom.chat);
        // A fixed colour ignores the palette.
        let chosen = Settings {
            dark_wallpaper_color: WallpaperColor::Nordic,
            ..Settings::default()
        };
        assert_eq!(
            chosen.wallpaper_background(&custom),
            egui::Color32::from_rgb(15, 36, 36)
        );
        assert_eq!(chosen.wallpaper_background(&light), light.chat);
    }

    /// Saves handed to the file writer write the same files `save` does,
    /// once the writer is flushed.
    #[test]
    fn saves_through_the_writer_land_after_a_flush() {
        let dir = tempfile::tempdir().unwrap();
        let files = fastframe_file::Writer::new();
        let settings = Settings {
            theme: ThemeChoice::Messages,
            check_for_updates: false,
            ..Settings::default()
        };
        let settings_path = dir.path().join("settings.json");
        settings.save_to(&files, &settings_path).unwrap();
        let account = AccountSettings {
            history_prefetch: true,
            ..AccountSettings::default()
        };
        let account_path = dir.path().join("accounts").join("2").join("settings.json");
        account.save_to(&files, &account_path).unwrap();
        let mut roster = AccountRoster::default();
        roster.allocate();
        let roster_path = dir.path().join("accounts.json");
        roster.save_to(&files, &roster_path).unwrap();

        assert!(files.flush(std::time::Duration::from_secs(10)));
        assert_eq!(Settings::load(&settings_path), settings);
        assert_eq!(AccountSettings::load(&account_path), account);
        assert_eq!(AccountRoster::load(&roster_path).unwrap(), roster);
    }

    /// Files that stored the platform's font, the former default, move to
    /// Inter once; the platform's chosen afterwards sticks.
    #[test]
    fn the_old_default_font_becomes_inter_once() {
        let (settings, stored) = load_from(r#"{"version":1,"font":"system"}"#);
        assert_eq!(settings.font, FontChoice::Inter);
        assert_eq!(stored["version"], SETTINGS_VERSION);
        assert_eq!(stored["font"], "inter");
        let (settings, _) = load_from(r#"{"font":"system"}"#);
        assert_eq!(settings.font, FontChoice::Inter);

        let (settings, stored) = load_from(r#"{"version":2,"font":"system"}"#);
        assert_eq!(settings.font, FontChoice::System);
        assert_eq!(stored["font"], "system");
    }

    /// An OpenAI-compatible key marked with no address is bound to the
    /// address set only in settings written before keys were bound to one,
    /// once. In a file written since, it stays bound to none, and so is sent
    /// nowhere, whatever address is set when the file is read.
    #[test]
    fn only_a_key_saved_before_addresses_is_bound_as_the_settings_are_read() {
        let file = |version: u32| {
            format!(
                r#"{{"version":{version},"ai":{{"provider":"openai","keys":["openai"],
                "openai_base_url":"https://api.example/v1","openai_key_origin":null}}}}"#
            )
        };
        let (settings, stored) = load_from(&file(2));
        assert_eq!(
            settings.ai.openai_key_origin.as_deref(),
            Some("https://api.example")
        );
        assert_eq!(stored["version"], SETTINGS_VERSION);
        let (settings, _) = load_from(&file(3));
        assert_eq!(settings.ai.openai_key_origin, None);
        assert!(settings.ai.openai_key_elsewhere().is_some(), "sent nowhere");
    }

    #[test]
    fn the_old_default_wallpaper_colours_become_the_theme_once() {
        let (settings, stored) =
            load_from(r#"{"wallpaper_color":"beige","dark_wallpaper_color":"black"}"#);
        assert_eq!(settings.wallpaper_color, WallpaperColor::Theme);
        assert_eq!(settings.dark_wallpaper_color, WallpaperColor::Theme);
        assert_eq!(stored["version"], SETTINGS_VERSION);
        assert_eq!(stored["wallpaper_color"], "theme");

        // Chosen colours survive the migration.
        let (settings, _) =
            load_from(r#"{"wallpaper_color":"cruise","dark_wallpaper_color":"nordic"}"#);
        assert_eq!(settings.wallpaper_color, WallpaperColor::Cruise);
        assert_eq!(settings.dark_wallpaper_color, WallpaperColor::Nordic);
        let (settings, _) =
            load_from(r#"{"wallpaper_color":"beige","dark_wallpaper_color":"tiber"}"#);
        assert_eq!(settings.wallpaper_color, WallpaperColor::Theme);
        assert_eq!(settings.dark_wallpaper_color, WallpaperColor::Tiber);

        // Once migrated, choosing Beige or Black again sticks.
        let (settings, _) =
            load_from(r#"{"version":2,"wallpaper_color":"beige","dark_wallpaper_color":"black"}"#);
        assert_eq!(settings.wallpaper_color, WallpaperColor::Beige);
        assert_eq!(settings.dark_wallpaper_color, WallpaperColor::Black);

        // A current file round-trips unchanged, image path included.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let chosen = Settings {
            wallpaper_color: WallpaperColor::Beige,
            dark_wallpaper_color: WallpaperColor::Black,
            wallpaper_image: Some(dir.path().join("wallpaper.png")),
            ..Settings::default()
        };
        chosen.save(&path).unwrap();
        assert_eq!(Settings::load(&path), chosen);
        assert_eq!(
            Settings::load(&path),
            chosen,
            "loading again changes nothing"
        );
    }

    #[test]
    fn a_hand_edited_account_id_cannot_leave_the_accounts_folder() {
        use crate::model::AccountId;
        assert!(AccountId::is_safe("1"));
        assert!(AccountId::is_safe("12"));
        assert!(!AccountId::is_safe(""));
        assert!(!AccountId::is_safe("0"));
        assert!(!AccountId::is_safe("01"));
        assert!(!AccountId::is_safe(".."));
        assert!(!AccountId::is_safe("/tmp"));
        assert!(!AccountId::is_safe("1/../etc"));
    }

    #[test]
    fn a_roster_drops_unsafe_ids() {
        let mut roster = AccountRoster {
            next_id: 4,
            active: "../etc".into(),
            order: vec!["1".into(), "..".into(), "/tmp".into()],
            beside: None,
            removing: Vec::new(),
        };
        roster.sanitize();
        assert_eq!(roster.order, ["1".to_string()]);
        assert_eq!(roster.active, "1");
        assert!(roster.next_id > 1);
    }

    #[test]
    fn a_roster_keeps_the_first_copy_of_a_repeated_id() {
        let mut roster = AccountRoster {
            next_id: 3,
            active: "1".into(),
            order: vec!["1".into(), "1".into(), "2".into()],
            beside: None,
            removing: Vec::new(),
        };
        roster.sanitize();
        assert_eq!(roster.order, ["1".to_string(), "2".to_string()]);
    }

    /// A removal still pending survives the file, deletes nothing a listed
    /// account owns, and keeps its id from being handed out again.
    #[test]
    fn a_pending_removal_never_names_a_listed_account() {
        let pending = |id: &str| PendingRemoval {
            id: id.into(),
            key: Some("archive-00".into()),
        };
        let mut roster = AccountRoster {
            next_id: 2,
            active: "1".into(),
            order: vec!["1".into()],
            beside: None,
            removing: vec![pending("1"), pending(".."), pending("7"), pending("7")],
        };
        roster.sanitize();
        assert_eq!(roster.removing, [pending("7")]);
        assert_eq!(roster.next_id, 8, "an id being deleted is not reused");
        assert_eq!(roster.allocate().0, "8");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        std::fs::write(&path, serde_json::to_string(&roster).unwrap()).unwrap();
        assert_eq!(AccountRoster::load(&path).unwrap().removing, [pending("7")]);
        // A file written before removals were kept reads as none pending.
        std::fs::write(
            &path,
            r#"{"next_id": 3, "active": "1", "order": ["1", "2"]}"#,
        )
        .unwrap();
        assert!(AccountRoster::load(&path).unwrap().removing.is_empty());
    }

    #[test]
    fn a_broken_roster_file_does_not_become_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        std::fs::write(&path, "{").unwrap();
        assert!(AccountRoster::load(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    }

    #[test]
    fn allocating_an_account_advances_the_roster() {
        let mut roster = AccountRoster::default();
        assert_eq!(roster.order, ["1".to_string()]);
        let second = roster.allocate();
        assert_eq!(second.as_str(), "2");
        assert_eq!(roster.next_id, 3);
        assert_eq!(roster.active, "2");
        assert_eq!(roster.order, ["1".to_string(), "2".to_string()]);
    }

    #[test]
    fn a_missing_roster_file_starts_with_the_first_account() {
        let dir = tempfile::tempdir().unwrap();
        let roster = AccountRoster::load(&dir.path().join("accounts.json")).unwrap();
        assert_eq!(roster, AccountRoster::default());
    }
}

#[cfg(test)]
mod giphy_tests {
    use super::*;

    #[test]
    fn the_users_key_wins_and_is_trimmed() {
        let settings = Settings {
            giphy_key: "  abc  ".into(),
            ..Settings::default()
        };
        assert_eq!(settings.effective_giphy_key().as_deref(), Some("abc"));
    }

    #[test]
    fn without_a_key_of_their_own_the_built_in_one_is_used() {
        let settings = Settings {
            giphy_key: "   ".into(),
            ..Settings::default()
        };
        let expected = BUILT_IN_GIPHY_KEY
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_owned);
        assert_eq!(settings.effective_giphy_key(), expected);
    }

    #[test]
    fn notification_limits_are_off_unless_saved() {
        let settings: AccountSettings = serde_json::from_str(r#"{"notifications":true}"#).unwrap();
        assert_eq!(settings.limit_notifications, NotificationLimit::Off);
        let saved = AccountSettings {
            limit_notifications: NotificationLimit::Group,
            ..AccountSettings::default()
        };
        let again: AccountSettings =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(again, saved);
    }

    #[test]
    fn a_notification_limit_names_the_chats_it_applies_to() {
        for (limit, direct, group) in [
            (NotificationLimit::Off, false, false),
            (NotificationLimit::Direct, true, false),
            (NotificationLimit::Group, false, true),
            (NotificationLimit::Both, true, true),
        ] {
            assert_eq!(limit.applies(false), direct, "{limit:?} for direct chats");
            assert_eq!(limit.applies(true), group, "{limit:?} for groups");
        }
    }
}
