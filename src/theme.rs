//! Colors, typography, icons, and base widgets.
//!
//! The UI uses Inter's font weights and Phosphor icons. [`Palette`] holds all
//! light and dark theme colors.

use egui::{Color32, CornerRadius, Response, Sense, Stroke, Vec2};

/// A local JSON palette, known by its filename in the themes directory.
pub type CustomTheme = fastframe_theme::CustomTheme<Palette>;

/// The palettes Settings offers: local files, the shared presets, and on
/// Linux the live Omarchy palette.
pub type Catalog = fastframe_theme::Catalog<Palette>;

/// What a normal launch adds to the catalogue. Demos and tests leave it out
/// and stay isolated from the desktop and its files.
pub const DESKTOP_THEMES: fastframe_theme::DesktopThemes = fastframe_theme::DesktopThemes {
    slug: "multizap",
    omarchy_template: include_str!("../contrib/omarchy/multizap.json.tpl"),
    // Every template MultiZap shipped before, so an untouched copy installed
    // by an older release is replaced with the current one.
    omarchy_previous_templates: &[include_str!(
        "../contrib/omarchy/previous/multizap-1.json.tpl"
    )],
    presets: true,
};

/// The shared palettes and MultiZap's own ([`OWN_PALETTES`]), as MultiZap
/// reads them, in filename order as the catalogue lists them.
pub fn presets() -> impl Iterator<Item = CustomTheme> {
    let mut themes: Vec<CustomTheme> = fastframe_theme::presets::themes::<Palette>()
        .chain(OWN_PALETTES.iter().map(|(filename, text)| CustomTheme {
            filename: (*filename).to_owned(),
            palette: fastframe_theme::parse_palette(text).unwrap_or_else(|error| {
                panic!("MultiZap's palette {filename} is invalid: {error}")
            }),
        }))
        .collect();
    themes.sort_by(|a, b| a.filename.cmp(&b.filename));
    themes.into_iter()
}

/// Prisma's file: black and smoked graphite, near-white buttons, and a
/// spectrum kept to its artwork ([`Signature::Prisma`]).
pub const PRISMA: &str = "Prisma.json";

/// The palettes MultiZap itself ships, beside the shared ones fastframe-theme
/// installs: each filename and its JSON, in the format any theme file uses.
pub const OWN_PALETTES: &[(&str, &str)] = &[(PRISMA, include_str!("../assets/themes/Prisma.json"))];

/// The file in the themes folder that lists MultiZap's own palettes already
/// offered there, one filename per line, as fastframe-theme's
/// `.installed-palettes` does for the shared ones.
pub const OWN_INSTALLED: &str = ".installed-multizap-palettes";

/// Prisma's colours, as its file paints them.
fn prisma() -> &'static Palette {
    static PRISMA_PALETTE: std::sync::LazyLock<Palette> = std::sync::LazyLock::new(|| {
        fastframe_theme::parse_palette(OWN_PALETTES[0].1).expect("Prisma.json is a valid palette")
    });
    &PRISMA_PALETTE
}

/// Writes MultiZap's own palettes into the themes folder, creating it when
/// missing, the first time each is offered, as the shared palettes are
/// installed: an ordinary file the person may read, change or delete, never
/// rewritten, and one deleted is not written again. A file already there
/// under the same name is the person's and is never touched: when it paints
/// the same colours it already is the palette, and otherwise the palette goes
/// in beside it as `<name> (MultiZap).json`, unless that name is taken too.
/// Either way the palette counts as offered. Each file is written to a
/// temporary file of its own and moved into place only where nothing has its
/// name, so nothing is replaced or written through a symbolic link, and the
/// record is kept only once the palettes are in place.
///
/// # Errors
///
/// When the folder, a palette or the record cannot be written, or the record
/// cannot be read: then nothing is written, so a palette the person deleted
/// never comes back.
pub fn install_own_palettes(directory: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(directory)?;
    let record = directory.join(OWN_INSTALLED);
    let mut installed = read_installed(&record)?;
    let offered: Vec<_> = OWN_PALETTES
        .iter()
        .filter(|(name, _)| !installed.contains(*name))
        .collect();
    if offered.is_empty() {
        return Ok(());
    }
    installed.extend(offered.iter().map(|(name, _)| (*name).to_owned()));
    let list: String = installed.iter().map(|name| format!("{name}\n")).collect();
    // Written first, so a folder that takes no file stops it before any
    // palette is in place.
    let new_record = temporary_file(directory, &list)?;
    for (name, contents) in offered {
        let path = directory.join(name);
        let written = match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                publish(directory, name, contents)?
            }
            Err(error) => return Err(error),
            Ok(_) => false,
        };
        if !written && !paints_the_same(&path, contents) {
            let stem = name.strip_suffix(".json").unwrap_or(name);
            publish(directory, &format!("{stem} (MultiZap).json"), contents)?;
        }
    }
    new_record.persist(&record).map_err(|error| error.error)?;
    Ok(())
}

/// The palettes the record at `record` lists, none when there is no record.
fn read_installed(record: &std::path::Path) -> std::io::Result<std::collections::BTreeSet<String>> {
    let metadata = match std::fs::metadata(record) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        metadata => metadata?,
    };
    if !metadata.is_file() || metadata.len() > fastframe_theme::MAX_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the record of MultiZap's palettes is not a small file",
        ));
    }
    Ok(std::fs::read_to_string(record)?
        .lines()
        .map(str::to_owned)
        .collect())
}

/// Whether the file at `path` is a palette painting what `contents` paints,
/// read as the catalog reads palettes: a file of at most
/// [`fastframe_theme::MAX_FILE_BYTES`].
fn paints_the_same(path: &std::path::Path, contents: &str) -> bool {
    let readable = std::fs::metadata(path).is_ok_and(|metadata| {
        metadata.is_file() && metadata.len() <= fastframe_theme::MAX_FILE_BYTES
    });
    readable
        && std::fs::read_to_string(path)
            .ok()
            .and_then(|text| fastframe_theme::parse_palette::<Palette>(&text).ok())
            .zip(fastframe_theme::parse_palette::<Palette>(contents).ok())
            .is_some_and(|(theirs, ours)| theirs == ours)
}

/// A new file of MultiZap's own in `directory` holding `contents`, under a
/// name no other file has; removed again unless it is moved into place.
fn temporary_file(
    directory: &std::path::Path,
    contents: &str,
) -> std::io::Result<tempfile::NamedTempFile> {
    use std::io::Write as _;
    let mut file = tempfile::Builder::new()
        .prefix(".multizap-palette-")
        .suffix(".tmp")
        .tempfile_in(directory)?;
    file.write_all(contents.as_bytes())?;
    Ok(file)
}

/// Puts `contents` in `directory` as `name`, unless something already has
/// that name: then nothing is touched, and false.
fn publish(directory: &std::path::Path, name: &str, contents: &str) -> std::io::Result<bool> {
    match temporary_file(directory, contents)?.persist_noclobber(directory.join(name)) {
        Ok(_) => Ok(true),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error.error),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Palette {
    pub dark: bool,
    pub window: Color32,
    pub panel: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub surface_active: Color32,
    pub outline: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub overlay: Color32,
    pub shadow: Color32,
    /// Conversation background behind message bubbles.
    pub chat: Color32,
    /// Incoming message bubble.
    pub bubble_in: Color32,
    /// Outgoing message bubble.
    pub bubble_out: Color32,
    pub link: Color32,
    /// Read-receipt blue.
    pub read: Color32,
    /// How message bubbles are shaped. Neither palette files nor the copy
    /// of a palette cached in settings can set it, so custom themes keep
    /// MultiZap's rounded ones: only the built-in Messages palettes choose
    /// another.
    #[serde(skip)]
    pub bubbles: BubbleStyle,
    /// Which bubbles have a colour the reader chose over the palette's
    /// ([`Palette::with_own_colors`]), on which links are made to read as
    /// the text is. Never from a palette file or a cached copy.
    #[serde(skip)]
    pub chosen_bubbles: ChosenBubbles,
    /// The artwork a built-in palette brings: only a palette painting exactly
    /// Prisma's colours draws Prisma's ([`Palette::with_signature`]). Never
    /// from a palette file or a cached copy, so an edited copy is a palette
    /// of its own.
    #[serde(skip)]
    pub signature: Signature,
}

/// Artwork a built-in palette brings beside its colours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Signature {
    /// None: every palette but Prisma.
    #[default]
    Plain,
    /// Prisma's smoked glass with a fine spectrum, drawn while no chat is
    /// open (`ui::prisma`).
    Prisma,
}

/// Which bubbles have a colour of the reader's choosing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChosenBubbles {
    /// Others' bubbles.
    pub incoming: bool,
    /// Your own, chosen or following an accent that was.
    pub outgoing: bool,
}

/// The shape of message bubbles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BubbleStyle {
    /// MultiZap's own: round corners, lifted by a shadow, with no tail.
    #[default]
    Rounded,
    /// As macOS Messages draws them: rounder, flat, with a curled tail under
    /// the last message of a run.
    Messages,
}

impl Palette {
    /// MultiZap's own dark theme, Indigo: cool ink greys with a violet
    /// accent, your own bubbles in a deep indigo.
    pub fn dark() -> Self {
        Self {
            dark: true,
            window: Color32::from_rgb(0x0f, 0x11, 0x17),
            panel: Color32::from_rgb(0x15, 0x18, 0x21),
            surface: Color32::from_rgb(0x1d, 0x21, 0x30),
            surface_hover: Color32::from_rgb(0x25, 0x2a, 0x3b),
            surface_active: Color32::from_rgb(0x2f, 0x35, 0x49),
            outline: Color32::from_rgb(0x25, 0x2a, 0x38),
            text: Color32::from_rgb(0xec, 0xee, 0xf6),
            // Secondary and dim text reach WCAG AA (4.5:1) on the window,
            // panel, surface, and menu colours, and on hovered and selected rows.
            secondary: Color32::from_rgb(0xa3, 0xa8, 0xbc),
            dim: Color32::from_rgb(0x98, 0x9e, 0xb2),
            accent: Color32::from_rgb(0x8b, 0x7c, 0xff),
            accent_hover: Color32::from_rgb(0xa4, 0x97, 0xff),
            on_accent: Color32::from_rgb(0x0f, 0x11, 0x17),
            danger: Color32::from_rgb(0xff, 0x6b, 0x7a),
            warning: Color32::from_rgb(0xff, 0xd2, 0x7a),
            overlay: Color32::from_rgb(0x1f, 0x23, 0x33),
            shadow: Color32::from_black_alpha(150),
            chat: Color32::from_rgb(0x0f, 0x11, 0x17),
            bubble_in: Color32::from_rgb(0x1f, 0x24, 0x33),
            bubble_out: Color32::from_rgb(0x3d, 0x35, 0x91),
            // Light enough to stay at AA on your own indigo bubbles too.
            link: Color32::from_rgb(0xb4, 0xac, 0xff),
            // Sky blue, apart from the violet, so a read message shows it.
            read: Color32::from_rgb(0x7c, 0xc4, 0xff),
            bubbles: BubbleStyle::Rounded,
            chosen_bubbles: ChosenBubbles::default(),
            signature: Signature::Plain,
        }
    }

    /// A dark theme in the neutral greys of macOS, with bubbles shaped and
    /// coloured as a default Mac's Messages draws them: others' in its grey,
    /// yours in iMessage blue with white text, shaded down the view. The
    /// accent is the system blue, as on the Mac.
    pub fn messages() -> Self {
        Self {
            dark: true,
            window: Color32::from_rgb(0x1e, 0x1e, 0x1e),
            panel: Color32::from_rgb(0x26, 0x26, 0x27),
            surface: Color32::from_rgb(0x32, 0x32, 0x34),
            surface_hover: Color32::from_rgb(0x3a, 0x3a, 0x3c),
            surface_active: Color32::from_rgb(0x46, 0x46, 0x49),
            outline: Color32::from_rgb(0x38, 0x38, 0x3a),
            text: Color32::from_rgb(0xf5, 0xf5, 0xf7),
            secondary: Color32::from_rgb(0xae, 0xae, 0xb2),
            dim: Color32::from_rgb(0xa4, 0xa4, 0xa9),
            // `NSColor.systemBlue` in Dark Aqua, lightening on hover to
            // Messages' own lighter blue, white on it as on the Mac.
            accent: Color32::from_rgb(0x00, 0x91, 0xff),
            accent_hover: Color32::from_rgb(0x40, 0x9c, 0xff),
            on_accent: Color32::WHITE,
            danger: Color32::from_rgb(0xff, 0x45, 0x3a),
            warning: Color32::from_rgb(0xff, 0xd6, 0x0a),
            overlay: Color32::from_rgb(0x2c, 0x2c, 0x2e),
            shadow: Color32::from_black_alpha(150),
            chat: Color32::from_rgb(0x1e, 0x1e, 0x1e),
            bubble_in: MESSAGES_GRAY_DARK,
            bubble_out: MESSAGES_BLUE_DARK[0],
            link: Color32::from_rgb(0x64, 0xd2, 0xff),
            read: Color32::from_rgb(0x64, 0xd2, 0xff),
            bubbles: BubbleStyle::Messages,
            chosen_bubbles: ChosenBubbles::default(),
            signature: Signature::Plain,
        }
    }

    /// The Messages theme in macOS's light greys, with Messages' light grey
    /// and its light iMessage blue, white text on it.
    pub fn messages_light() -> Self {
        Self {
            dark: false,
            window: Color32::WHITE,
            panel: Color32::from_rgb(0xf2, 0xf2, 0xf4),
            surface: Color32::from_rgb(0xe8, 0xe8, 0xea),
            surface_hover: Color32::from_rgb(0xde, 0xde, 0xe0),
            surface_active: Color32::from_rgb(0xd1, 0xd1, 0xd6),
            outline: Color32::from_rgb(0xd8, 0xd8, 0xdc),
            text: Color32::from_rgb(0x1d, 0x1d, 0x1f),
            secondary: Color32::from_rgb(0x5e, 0x5e, 0x63),
            dim: Color32::from_rgb(0x64, 0x64, 0x69),
            // `NSColor.systemBlue` in Aqua, deepening on hover to the
            // Mac's own deeper blue, `NSColor.linkColor`.
            accent: Color32::from_rgb(0x00, 0x88, 0xff),
            accent_hover: Color32::from_rgb(0x00, 0x68, 0xda),
            on_accent: Color32::WHITE,
            danger: Color32::from_rgb(0xd7, 0x00, 0x15),
            warning: Color32::from_rgb(0xa0, 0x5a, 0x00),
            overlay: Color32::WHITE,
            shadow: Color32::from_black_alpha(LIGHT_SHADOW_ALPHA),
            chat: Color32::WHITE,
            bubble_in: MESSAGES_GRAY_LIGHT,
            bubble_out: MESSAGES_BLUE_LIGHT[0],
            link: Color32::from_rgb(0x00, 0x66, 0xcc),
            read: Color32::from_rgb(0x00, 0x66, 0xcc),
            bubbles: BubbleStyle::Messages,
            chosen_bubbles: ChosenBubbles::default(),
            signature: Signature::Plain,
        }
    }

    /// MultiZap's own light theme, Indigo: a faintly violet grey around white
    /// panels, the accent a deep violet, your own bubbles a pale lavender.
    pub fn light() -> Self {
        Self {
            dark: false,
            window: Color32::from_rgb(0xf4, 0xf4, 0xf8),
            panel: Color32::from_rgb(0xff, 0xff, 0xff),
            surface: Color32::from_rgb(0xf1, 0xf0, 0xf7),
            surface_hover: Color32::from_rgb(0xe8, 0xe6, 0xf2),
            surface_active: Color32::from_rgb(0xdc, 0xd9, 0xea),
            outline: Color32::from_rgb(0xe6, 0xe4, 0xef),
            text: Color32::from_rgb(0x16, 0x17, 0x2b),
            // Secondary and dim text reach WCAG AA (4.5:1) on the window,
            // panel, surface, chat, and menu colours, and on hovered and
            // selected rows. The accent reads as text on white and under
            // white button labels.
            secondary: Color32::from_rgb(0x54, 0x57, 0x72),
            dim: Color32::from_rgb(0x5c, 0x5e, 0x74),
            accent: Color32::from_rgb(0x5a, 0x48, 0xd6),
            accent_hover: Color32::from_rgb(0x4a, 0x39, 0xc0),
            on_accent: Color32::WHITE,
            danger: Color32::from_rgb(0xd6, 0x12, 0x3a),
            warning: Color32::from_rgb(0x9a, 0x64, 0x00),
            overlay: Color32::from_rgb(0xff, 0xff, 0xff),
            shadow: Color32::from_black_alpha(LIGHT_SHADOW_ALPHA),
            chat: Color32::from_rgb(0xf1, 0xf0, 0xf7),
            bubble_in: Color32::from_rgb(0xff, 0xff, 0xff),
            bubble_out: Color32::from_rgb(0xe5, 0xe1, 0xff),
            link: Color32::from_rgb(0x4a, 0x3b, 0xb8),
            // A blue apart from the violet text and links, still 3:1 on the
            // lavender bubble.
            read: Color32::from_rgb(0x3d, 0x63, 0xc9),
            bubbles: BubbleStyle::Rounded,
            chosen_bubbles: ChosenBubbles::default(),
            signature: Signature::Plain,
        }
    }

    /// The two ends of the gradient your own bubbles run through in the
    /// Messages style, top of the view to bottom: ChatKit draws them with a
    /// dynamic gradient (`CKUIBehavior.shouldUseDynamicGradient`, on for the
    /// Mac). [`Palette::bubble_out`] is the top, the lighter end, against
    /// which the text on the bubble is checked. `None` elsewhere.
    pub fn bubble_out_gradient(&self) -> Option<(Color32, Color32)> {
        self.messages_blue().map(|[top, bottom]| (top, bottom))
    }

    /// iMessage blue, top and bottom, while your own bubbles are drawn in
    /// it: in the Messages style, unless a colour of the reader's own
    /// replaced it ([`Self::with_own_colors`]), which is drawn flat.
    fn messages_blue(&self) -> Option<[Color32; 2]> {
        let blue = if self.dark {
            MESSAGES_BLUE_DARK
        } else {
            MESSAGES_BLUE_LIGHT
        };
        (self.bubbles == BubbleStyle::Messages && self.bubble_out == blue[0]).then_some(blue)
    }

    /// Whether your own bubbles are Messages' iMessage blue, with white on
    /// them as Apple draws it rather than the palette's text colours.
    pub fn white_on_own_bubbles(&self) -> bool {
        self.messages_blue().is_some()
    }

    /// The palette with colours of the reader's own over it, for the accent
    /// and for your own and others' bubbles, and what follows them derived
    /// again by the rules a palette file's missing colours follow
    /// ([`fastframe_theme::Palette::derive`]): the accent gives its hover,
    /// the colour on it, links, read ticks and your own bubbles, unless
    /// those have a colour of their own. `None` keeps the palette's colour.
    pub fn with_own_colors(
        mut self,
        accent: Option<Color32>,
        bubble_out: Option<Color32>,
        bubble_in: Option<Color32>,
    ) -> Self {
        use fastframe_theme::Palette as _;
        let mut given = std::collections::BTreeSet::new();
        for (name, color) in [
            ("accent", accent),
            ("bubble_out", bubble_out),
            ("bubble_in", bubble_in),
        ] {
            if let Some(color) = color {
                self.set(name, color);
                given.insert(name);
            }
        }
        self.derive(&given);
        // Links take the accent, and a colour picked by hand may be too close
        // to the panels and the chat behind them to read: move it toward the
        // text only as far as 4.5:1 needs, as secondary text is. (On a bubble
        // of one's own colour [`Palette::on_bubble`] does the same.)
        if accent.is_some() {
            let backgrounds = [self.panel, self.window, self.chat, self.surface];
            self.link = readable_on_all(&backgrounds, self.link, self.text, 4.5);
        }
        // Your own bubbles follow a chosen accent unless they have a colour
        // of their own.
        self.chosen_bubbles.outgoing |= bubble_out.is_some() || accent.is_some();
        self.chosen_bubbles.incoming |= bubble_in.is_some();
        self
    }

    /// Whether the accent is so pale that white cannot be told from it, as
    /// Prisma's near-white buttons: white marks on it take the colour drawn
    /// on the accent instead ([`Self::mark_on_accent`]). Every other shipped
    /// accent stays above 2:1 with white.
    pub fn pale_accent(&self) -> bool {
        contrast(Color32::WHITE, self.accent) < PALE_ACCENT
    }

    /// The colour of a mark drawn white on the accent, as a check or a
    /// switch's knob: white, or on a pale accent the colour drawn on it.
    pub fn mark_on_accent(&self) -> Color32 {
        if self.pale_accent() {
            self.on_accent
        } else {
            Color32::WHITE
        }
    }

    /// The colour of words and icons on the danger colour filled in (a
    /// destructive button, hanging up): white, unless the palette draws its
    /// buttons light ([`Self::pale_accent`]), whose pale danger colour takes
    /// white or near-black, whichever reads better on it.
    pub fn on_danger(&self) -> Color32 {
        if self.pale_accent() {
            text_on(self.danger, Color32::WHITE)
        } else {
            Color32::WHITE
        }
    }

    /// The palette with the artwork of the built-in palette whose colours it
    /// paints exactly: Prisma's colours bring Prisma's glass. Settings check
    /// it before quick colours go over it, which keep it.
    pub fn with_signature(mut self) -> Self {
        if self == *prisma() {
            self.signature = Signature::Prisma;
        }
        self
    }

    /// Whether this is the Messages theme's glass: a frosted header, glass
    /// pills and tints, on every platform. Whether the desktop also shows
    /// through the window is [`crate::backdrop::active`].
    pub fn vibrant(&self) -> bool {
        self.bubbles == BubbleStyle::Messages
    }

    /// The chat list's background. Over a window's material it only darkens
    /// it a little; without one, it is the panel's own colour.
    pub fn sidebar(&self) -> Color32 {
        if self.vibrant() && crate::backdrop::active() {
            self.panel.gamma_multiply(SIDEBAR_TINT)
        } else {
            self.panel
        }
    }

    /// The navigation rail's background: the chat list's, one shade darker,
    /// so the two read as separate columns without a line between them. A
    /// translucent sidebar darkens the same way, with a little more of it
    /// opaque.
    pub fn rail(&self) -> Color32 {
        let sidebar = self.sidebar();
        let shade = if self.dark {
            DARK_RAIL_SHADE
        } else {
            RAIL_SHADE
        };
        let keep = 1.0 - shade;
        let channel = |value: u8| (f32::from(value) * keep).round() as u8;
        Color32::from_rgba_premultiplied(
            channel(sidebar.r()),
            channel(sidebar.g()),
            channel(sidebar.b()),
            (f32::from(sidebar.a()) + (255.0 - f32::from(sidebar.a())) * shade).round() as u8,
        )
    }

    /// The conversation's background on a vibrant theme: mostly `color`,
    /// with a little of the material behind the window showing through.
    pub fn vibrant_chat(&self, color: Color32) -> Color32 {
        color.gamma_multiply(CHAT_TINT)
    }

    /// The veil of a vibrant header over the frosted messages under it, a
    /// light one: its name and buttons sit on pills of their own.
    pub fn vibrant_header(&self, color: Color32) -> Color32 {
        // A light veil over dark content reads as fog where a dark one
        // reads as shade, so the light palette's is thinner.
        color.gamma_multiply(if self.dark {
            HEADER_TINT
        } else {
            LIGHT_HEADER_TINT
        })
    }

    /// A glass pill under a vibrant header's name or buttons: much more of
    /// `color` than the veil, so text on it reads over any picture.
    pub fn vibrant_pill(&self, color: Color32) -> Color32 {
        // White glass reads as an opaque box well before dark glass does.
        color.gamma_multiply(if self.dark {
            PILL_TINT
        } else {
            LIGHT_PILL_TINT
        })
    }

    /// A see-through tint of the text colour, for surfaces over a vibrant
    /// window's material: white in a dark palette and black in a light one,
    /// `strength` of the way to opaque, so the blur shows through.
    pub fn tint(&self, strength: f32) -> Color32 {
        let [r, g, b, _] = self.text.to_srgba_unmultiplied();
        Color32::from_rgba_unmultiplied(r, g, b, (strength * 255.0).round() as u8)
    }

    /// Glass: what floats over a vibrant conversation, such as the header's
    /// pills, the composer and the day chips.
    pub fn glass(&self) -> Color32 {
        self.vibrant_pill(self.chat)
    }

    /// The faint edge around glass.
    pub fn glass_edge(&self) -> Stroke {
        Stroke::new(1.0, self.text.gamma_multiply(0.08))
    }

    /// The palette for a message bubble's contents. The text is the
    /// palette's where it reads at 4.5:1 on the bubble, else white or
    /// near-black, whichever reads better, as on a bubble of the reader's
    /// own colour. Secondary and dim text and the read ticks move toward that
    /// text just far enough to stay readable on the bubble: a grey that reads
    /// on the panel can vanish on the outgoing bubble. Links do too on a
    /// bubble whose colour the reader chose or whose text had to change;
    /// elsewhere they keep the palette's colour, as its author chose it.
    /// Works for custom themes as well.
    pub fn on_bubble(&self, own: bool) -> Self {
        let fill = if own { self.bubble_out } else { self.bubble_in };
        // Buttons and icons inside a bubble tint it with the accent, which in
        // Messages is the bubble's own blue: draw them white on your own.
        let own_messages = own && self.white_on_own_bubbles();
        let chosen = if own {
            self.chosen_bubbles.outgoing
        } else {
            self.chosen_bubbles.incoming
        };
        // Light Messages draws your own bubble saturated, with white on it.
        if own_messages && !self.dark {
            let soft = Color32::WHITE.lerp_to_gamma(fill, 0.2);
            return Self {
                text: Color32::WHITE,
                secondary: readable_on(fill, soft, Color32::WHITE, 4.5),
                dim: readable_on(fill, soft, Color32::WHITE, 4.5),
                link: Color32::WHITE,
                read: Color32::WHITE,
                // Cards inside the bubble wash it with the window colour,
                // and buttons tint it with the accent: darker blue and white
                // keep both visible under white text.
                window: fill.lerp_to_gamma(Color32::BLACK, 0.55),
                accent: Color32::WHITE,
                accent_hover: Color32::WHITE,
                on_accent: fill,
                ..*self
            };
        }
        let (accent, on_accent) = if own_messages {
            (Color32::WHITE, fill)
        } else {
            (self.accent, self.on_accent)
        };
        // Dark Messages keeps its own text on the blue, as Apple does.
        let text = if own_messages {
            self.text
        } else {
            text_on(fill, self.text)
        };
        Self {
            text,
            secondary: readable_on(fill, self.secondary, text, 4.5),
            dim: readable_on(fill, self.dim, text, 4.5),
            // Icons need 3:1 (WCAG 1.4.11).
            read: readable_on(fill, self.read, text, 3.0),
            accent,
            accent_hover: if own_messages {
                accent
            } else {
                self.accent_hover
            },
            on_accent,
            // The palette's cyan all but vanishes on the blue; white, as in
            // the light palette and in Messages, stands out.
            link: if own_messages {
                Color32::WHITE
            } else if chosen || text != self.text {
                readable_on(fill, self.link, text, 4.5)
            } else {
                self.link
            },
            ..*self
        }
    }

    /// The soft shadow that lifts message bubbles and date chips off the
    /// wallpaper: two points down with a short blur, a little denser than
    /// the palette's own shadow colour, so custom themes steer it. A shadow
    /// alone barely darkens a dark chat; [`Palette::raised_edge`] lights
    /// the top as well.
    pub fn bubble_shadow(&self) -> egui::epaint::Shadow {
        egui::epaint::Shadow {
            offset: [0, 2],
            blur: 6,
            spread: 0,
            color: denser(self.lift_shadow(), SHADOW_DENSITY),
        }
    }

    /// The shadow under a surface that floats over the window for a moment:
    /// menus, toasts, the emoji picker, and egui's own popups.
    pub fn float_shadow(&self) -> egui::epaint::Shadow {
        egui::epaint::Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: self.shadow,
        }
    }

    /// The deeper shadow under a modal surface that holds the window until
    /// it closes: dialogs, the update dialog, and the image preview.
    pub fn modal_shadow(&self) -> egui::epaint::Shadow {
        egui::epaint::Shadow {
            offset: [0, 12],
            blur: 40,
            spread: 0,
            color: self.shadow,
        }
    }

    /// The palette's shadow colour, no heavier than the light theme's: a
    /// dark palette's own shadow is meant for popups and menus, and under
    /// every bubble it weighed on an otherwise flat theme.
    pub fn lift_shadow(&self) -> Color32 {
        let [r, g, b, a] = self.shadow.to_srgba_unmultiplied();
        Color32::from_rgba_unmultiplied(r, g, b, a.min(LIGHT_SHADOW_ALPHA))
    }

    /// The faint light along the top edge of a raised surface of colour
    /// `fill`. In a dark theme the fill moves a little toward the text
    /// colour, so it follows every dark palette, mid-dark ones included; in
    /// a light one, where the text is dark, it moves toward white instead,
    /// which shows on tinted surfaces and vanishes on white ones.
    pub fn raised_edge(&self, fill: Color32) -> Color32 {
        if self.dark {
            fill.lerp_to_gamma(self.text, DARK_EDGE_TINT)
        } else {
            fill.lerp_to_gamma(Color32::WHITE, LIGHT_EDGE_TINT)
        }
    }

    /// The colour a palette file calls `name`, the mirror of
    /// [`fastframe_theme::Palette::set`]: `None` for a name it does not have.
    pub fn get(&self, name: &str) -> Option<Color32> {
        Some(match name {
            "window" => self.window,
            "panel" => self.panel,
            "surface" => self.surface,
            "surface_hover" => self.surface_hover,
            "surface_active" => self.surface_active,
            "outline" => self.outline,
            "text" => self.text,
            "secondary" => self.secondary,
            "dim" => self.dim,
            "accent" => self.accent,
            "accent_hover" => self.accent_hover,
            "on_accent" => self.on_accent,
            "danger" => self.danger,
            "warning" => self.warning,
            "overlay" => self.overlay,
            "shadow" => self.shadow,
            "chat" => self.chat,
            "bubble_in" => self.bubble_in,
            "bubble_out" => self.bubble_out,
            "link" => self.link,
            "read" => self.read,
            _ => return None,
        })
    }

    /// Group-sender color derived from the avatar hue.
    pub fn sender(&self, hue: f32) -> Color32 {
        if self.dark {
            hsl(hue, 0.6, 0.68)
        } else {
            hsl(hue, 0.65, 0.38)
        }
    }

    /// Avatar background derived from the chat hue, dark enough in either
    /// palette for the white initials on it to read at 3:1 on every hue.
    pub fn avatar(&self, hue: f32) -> Color32 {
        let (saturation, lightness) = if self.dark {
            (0.38, 0.42)
        } else {
            (0.45, 0.40)
        };
        hsl(hue, saturation, lightness)
    }
}

impl fastframe_theme::PaletteBase for Palette {
    fn palette_base(&self) -> fastframe_theme::Base {
        fastframe_theme::Base::from_dark(self.dark)
    }
}

impl fastframe_theme::Palette for Palette {
    fn base(base: fastframe_theme::Base) -> Self {
        match base {
            fastframe_theme::Base::Dark => Self::dark(),
            fastframe_theme::Base::Light => Self::light(),
        }
    }

    fn set(&mut self, name: &str, color: Color32) -> bool {
        match name {
            "window" => self.window = color,
            "panel" => self.panel = color,
            "surface" => self.surface = color,
            "surface_hover" => self.surface_hover = color,
            "surface_active" => self.surface_active = color,
            "outline" => self.outline = color,
            "text" => self.text = color,
            "secondary" => self.secondary = color,
            "dim" => self.dim = color,
            "accent" => self.accent = color,
            "accent_hover" => self.accent_hover = color,
            "on_accent" => self.on_accent = color,
            "danger" => self.danger = color,
            "warning" => self.warning = color,
            "overlay" => self.overlay = color,
            "shadow" => self.shadow = color,
            "chat" => self.chat = color,
            "bubble_in" => self.bubble_in = color,
            "bubble_out" => self.bubble_out = color,
            "link" => self.link = color,
            "read" => self.read = color,
            _ => return false,
        }
        true
    }

    /// Fills what a palette file left out from what it gave, so a file can be
    /// as short as one accent colour: first the interface colours that
    /// follow another one (hover and selection, outline, the softer texts,
    /// the accent's hover and the colour on it), then the chat colours,
    /// which Spotifast's palettes lack and which follow the surface, the
    /// text and the accent. Explicit colours always win.
    fn derive(&mut self, given: &std::collections::BTreeSet<&str>) {
        let missing = |name: &str| !given.contains(name);
        if given.contains("accent") {
            if missing("accent_hover") {
                self.accent_hover = self.accent.lerp_to_gamma(self.text, ACCENT_HOVER_MIX);
            }
            if missing("on_accent") {
                self.on_accent =
                    if contrast(self.window, self.accent) >= contrast(self.text, self.accent) {
                        self.window
                    } else {
                        self.text
                    };
            }
        }
        if given.contains("surface") {
            if missing("surface_hover") {
                self.surface_hover = self.surface.lerp_to_gamma(self.text, SURFACE_HOVER_MIX);
            }
            if missing("surface_active") {
                self.surface_active = self.surface.lerp_to_gamma(self.text, SURFACE_ACTIVE_MIX);
            }
        }
        if given.contains("panel") && missing("outline") {
            self.outline = self.panel.lerp_to_gamma(self.text, OUTLINE_MIX);
        }
        if ["text", "panel", "window"]
            .iter()
            .any(|name| given.contains(name))
        {
            let backgrounds = [self.panel, self.window, self.surface];
            if missing("secondary") {
                self.secondary = readable_on_all(
                    &backgrounds,
                    self.text.lerp_to_gamma(self.panel, SECONDARY_MIX),
                    self.text,
                    4.5,
                );
            }
            if missing("dim") {
                self.dim = readable_on_all(
                    &backgrounds,
                    self.text.lerp_to_gamma(self.panel, DIM_MIX),
                    self.text,
                    4.5,
                );
            }
        }
        if given.contains("window") && !given.contains("chat") {
            self.chat = self.window;
        }
        // Bubbles stand a little further from the chat than the interface's
        // surfaces do, keeping text on them at 4.5:1 in every shared palette.
        if given.contains("surface") && !given.contains("bubble_in") {
            self.bubble_in = self.surface.lerp_to_gamma(self.text, 0.05);
        }
        if given.contains("accent") {
            if !given.contains("bubble_out") {
                // Less of the accent where that much would leave the text
                // under 4.5:1 (Catppuccin Frappe's mauve).
                let mut tint = 0.24;
                self.bubble_out = self.surface.lerp_to_gamma(self.accent, tint);
                while tint > 0.1 && contrast(self.text, self.bubble_out) < 4.5 {
                    tint -= 0.02;
                    self.bubble_out = self.surface.lerp_to_gamma(self.accent, tint);
                }
            }
            if !given.contains("link") {
                self.link = self.accent;
            }
            if !given.contains("read") {
                self.read = self.accent;
            }
        }
        if given.contains("panel") && !given.contains("overlay") {
            self.overlay = self.panel;
        }
    }
}

/// How far a palette file's accent moves toward its text for the accent under
/// the pointer, when the file gives no `accent_hover`.
const ACCENT_HOVER_MIX: f32 = 0.2;
/// How far a palette file's surface moves toward its text for a surface under
/// the pointer, when the file gives no `surface_hover`.
const SURFACE_HOVER_MIX: f32 = 0.06;
/// The same for a selected surface, when the file gives no `surface_active`.
const SURFACE_ACTIVE_MIX: f32 = 0.12;
/// How far a palette file's panel moves toward its text for the outlines,
/// when the file gives no `outline`.
const OUTLINE_MIX: f32 = 0.1;
/// How far a palette file's text starts toward its panel for secondary text,
/// when the file gives no `secondary`; it then moves back toward the text as
/// far as it must to stay readable.
const SECONDARY_MIX: f32 = 0.35;
/// The same for dim text, when the file gives no `dim`.
const DIM_MIX: f32 = 0.45;

/// How strong the tint of a field over a vibrant window is, and of a row
/// under the pointer and a selected one.
pub const TINT_FIELD: f32 = 0.08;
pub const TINT_HOVER: f32 = 0.06;
pub const TINT_SELECTED: f32 = 0.12;
// Messages' balloon colours, as ChatKit's asset catalogue defines them
// (`/System/iOSSupport/System/Library/PrivateFrameworks/ChatKit.framework/
// Resources/Assets.car`, macOS 27 build 26A428, `assetutil --info`) and
// `CKUITheme` resolves them for light and dark. Others' balloons are
// `gray_balloonColors`, flat. Your own are iMessage blue, `blue_balloonColors`
// (`CKBlueBalloonColor0` to `CKBlueBalloonColor1`) in their default
// appearances, as a Mac with default settings draws them. White text on
// them is Apple's choice and falls short of WCAG AA (about 1.9:1 at the
// light top, 3.3:1 at the dark bottom); see `own_messages_bubbles_follow_apple`.
/// Messages' grey for others' balloons in the light appearance.
pub const MESSAGES_GRAY_LIGHT: Color32 = Color32::from_rgb(0xe9, 0xe9, 0xeb);
/// Messages' grey for others' balloons in the dark appearance.
pub const MESSAGES_GRAY_DARK: Color32 = Color32::from_rgb(0x3b, 0x3b, 0x3d);
/// iMessage blue, top and bottom, in the light appearance.
pub const MESSAGES_BLUE_LIGHT: [Color32; 2] = [
    Color32::from_rgb(0x5a, 0xc8, 0xfa),
    Color32::from_rgb(0x00, 0x88, 0xff),
];
/// iMessage blue, top and bottom, in the dark appearance.
pub const MESSAGES_BLUE_DARK: [Color32; 2] = [
    Color32::from_rgb(0x40, 0x9c, 0xff),
    Color32::from_rgb(0x00, 0x91, 0xff),
];

/// How opaque a vibrant theme's header is over the messages under it.
const HEADER_TINT: f32 = 0.3;
/// The same in a light palette, where a veil over dark content reads as fog.
const LIGHT_HEADER_TINT: f32 = 0.2;
/// How opaque the glass pills under a vibrant header's name and buttons are.
const PILL_TINT: f32 = 0.72;
/// The same in a light palette.
const LIGHT_PILL_TINT: f32 = 0.5;
/// How opaque a vibrant theme's conversation background is.
const CHAT_TINT: f32 = 0.82;
/// How much of the panel colour tints a vibrant sidebar.
const SIDEBAR_TINT: f32 = 0.35;
/// How much black the rail lays over the chat list's colour in a light
/// palette.
const RAIL_SHADE: f32 = 0.05;
/// The same in a dark palette, whose panel is already near black.
const DARK_RAIL_SHADE: f32 = 0.22;
/// How much denser than the palette's shadow colour a bubble's shadow is.
const SHADOW_DENSITY: f32 = 1.04;
/// How far a dark theme's raised edge moves from the surface toward the text.
const DARK_EDGE_TINT: f32 = 0.128;
/// The light palette's shadow opacity, the most a raised surface casts.
const LIGHT_SHADOW_ALPHA: u8 = 50;
/// How far a light theme's raised edge moves from the surface toward white.
const LIGHT_EDGE_TINT: f32 = 0.48;
/// How thick the raised edge is, in points.
pub const RAISED_EDGE: f32 = 1.0;

/// `color` with its opacity scaled by `factor`, up to opaque.
fn denser(color: Color32, factor: f32) -> Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let alpha = (f32::from(a) * factor).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

/// Converts HSL to color bytes for non-egui drawing.
pub fn hsl_rgb(hue: f32, saturation: f32, lightness: f32) -> [u8; 3] {
    let color = hsl(hue, saturation, lightness);
    [color.r(), color.g(), color.b()]
}

fn hsl(hue: f32, saturation: f32, lightness: f32) -> Color32 {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let sector = hue / 60.0;
    let x = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
    let (r, g, b) = match sector as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = lightness - chroma / 2.0;
    let channel = |value: f32| ((value + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(channel(r), channel(g), channel(b))
}

pub const RADIUS: u8 = 8;
pub const RADIUS_SMALL: u8 = 4;
pub const FOCUS_STROKE_WIDTH: f32 = 1.0;
pub const ROW_HEIGHT: f32 = 68.0;
pub const TOP_BAR_HEIGHT: f32 = 60.0;
/// Height of the title bar MultiZap draws across the window's top on Windows
/// and Linux (Linux's buttons keep the height fastframe-titlebar gives them).
pub const TITLEBAR_HEIGHT: f32 = 40.0;

/// The size of a message's text unless Settings choose another, every theme
/// alike.
pub const MESSAGE_TEXT_SIZE: f32 = 14.5;

/// The size of messages' text the window draws: Settings, Appearance, Message
/// text size. In tests a thread of their own keeps the default unless the
/// test sets another, so tests running together do not change each other's
/// layouts.
#[cfg(not(test))]
static MESSAGE_TEXT: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(MESSAGE_TEXT_SIZE.to_bits());

#[cfg(test)]
thread_local! {
    static MESSAGE_TEXT: std::cell::Cell<f32> = const { std::cell::Cell::new(MESSAGE_TEXT_SIZE) };
}

/// Draws messages' text, their quotes' and the composer's at `size` points,
/// already within [`crate::settings::MESSAGE_TEXT_SIZES`].
pub fn set_message_text_size(size: f32) {
    #[cfg(not(test))]
    MESSAGE_TEXT.store(size.to_bits(), std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    MESSAGE_TEXT.with(|cell| cell.set(size));
}

/// The size of messages' text, in points: [`MESSAGE_TEXT_SIZE`] unless
/// [`set_message_text_size`] chose another.
pub fn message_text_size() -> f32 {
    #[cfg(not(test))]
    let size = f32::from_bits(MESSAGE_TEXT.load(std::sync::atomic::Ordering::Relaxed));
    #[cfg(test)]
    let size = MESSAGE_TEXT.with(std::cell::Cell::get);
    size
}

pub fn regular(size: f32) -> egui::FontId {
    fastframe_fonts::Weight::Regular.font_id(size)
}

pub fn medium(size: f32) -> egui::FontId {
    fastframe_fonts::Weight::Medium.font_id(size)
}

pub fn semibold(size: f32) -> egui::FontId {
    fastframe_fonts::Weight::SemiBold.font_id(size)
}

pub fn bold(size: f32) -> egui::FontId {
    fastframe_fonts::Weight::Bold.font_id(size)
}

/// The face for counting timers (recording, playback positions): Inter at
/// `weight`, whose figures are all one width, so a timer does not shift as
/// it counts. San Francisco and Segoe UI draw proportional figures.
pub fn tabular(weight: fastframe_fonts::Weight, size: f32) -> egui::FontId {
    egui::FontId::new(size, tabular_family(weight))
}

fn tabular_family(weight: fastframe_fonts::Weight) -> egui::FontFamily {
    egui::FontFamily::Name(format!("multizap-tabular-{}", weight.name()).into())
}

/// Installs fonts, icons, and base style.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    // A size-bounded image loader on top of egui_extras', so a received
    // thumbnail or photo declaring absurd dimensions cannot allocate past a
    // ceiling (a zero-click DoS otherwise); see `crate::bounded_image`.
    crate::bounded_image::install(ctx);
    // Served by a loader that never forgets them, so `reduce_texture_memory`
    // below cannot leave an icon drawn at two sizes without bytes.
    fastframe_icons::install::<Icon>(ctx);
    // The drawn caption buttons' fallback glyphs.
    fastframe_titlebar::install(ctx);
    // Drop the raw bytes and the decoded pixels once a texture is on the GPU.
    // egui keeps all three copies of every image otherwise, and only ever
    // evicts the textures of SVGs.
    ctx.options_mut(|options| options.reduce_texture_memory = true);
}

/// Applies the palette to egui widgets.
pub fn apply(ctx: &egui::Context, palette: &Palette) {
    let mut style = (*ctx.global_style()).clone();
    let visuals = &mut style.visuals;
    *visuals = if palette.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.dark_mode = palette.dark;
    // Hinting, sub-pixel positions and glyph coverage as the desktop draws
    // them. On Linux coverage stays linear in both themes, as FreeType and
    // cairo draw it; egui's dark curve (2c - c²) made text heavier than GTK's.
    text_rendering().apply_to_visuals(visuals);
    visuals.panel_fill = palette.panel;
    visuals.window_fill = palette.overlay;
    visuals.extreme_bg_color = palette.surface;
    visuals.faint_bg_color = palette.surface;
    visuals.code.bg_color = palette.surface;
    visuals.override_text_color = Some(palette.text);
    visuals.weak_text_color = Some(palette.secondary);
    visuals.hyperlink_color = palette.link;
    // Selected text is drawn in the accent over a wash of it; a pale accent's
    // wash is fainter, so its own colour still reads at 4.5:1 over your own
    // bubble.
    let wash = if palette.pale_accent() { 0.28 } else { 0.35 };
    visuals.selection.bg_fill = palette.accent.gamma_multiply(wash);
    visuals.selection.stroke = Stroke::new(FOCUS_STROKE_WIDTH, palette.accent);
    visuals.window_stroke = Stroke::new(1.0, palette.outline);
    visuals.window_corner_radius = CornerRadius::same(RADIUS + 2);
    visuals.menu_corner_radius = CornerRadius::same(RADIUS);
    visuals.window_shadow = palette.modal_shadow();
    visuals.popup_shadow = palette.float_shadow();
    let corner = CornerRadius::same(RADIUS_SMALL + 2);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = corner;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke = Stroke::new(1.0, palette.text);
        widget.expansion = 0.0;
    }
    visuals.widgets.noninteractive.corner_radius = corner;
    visuals.widgets.noninteractive.bg_fill = palette.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.outline);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.inactive.bg_fill = palette.surface;
    visuals.widgets.inactive.weak_bg_fill = palette.surface;
    visuals.widgets.hovered.bg_fill = palette.surface_hover;
    visuals.widgets.hovered.weak_bg_fill = palette.surface_hover;
    visuals.widgets.active.bg_fill = palette.surface_active;
    visuals.widgets.active.weak_bg_fill = palette.surface_active;
    visuals.widgets.open.bg_fill = palette.surface_hover;
    visuals.widgets.open.weak_bg_fill = palette.surface_hover;
    visuals.text_cursor.stroke = Stroke::new(2.0, palette.accent);
    visuals.grid.striped = false;
    visuals.table.striped = false;
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Circle;

    use egui::FontFamily::{Monospace, Proportional};
    use egui::{FontId, TextStyle};
    style.text_styles = [
        (TextStyle::Small, FontId::new(11.5, Proportional)),
        (TextStyle::Body, FontId::new(14.0, Proportional)),
        (TextStyle::Button, FontId::new(14.0, Proportional)),
        (TextStyle::Heading, FontId::new(22.0, Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, Monospace)),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size = Vec2::new(40.0, 28.0);
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.window_margin = egui::Margin::same(16);
    style.spacing.scroll = egui::style::ScrollStyle {
        bar_width: 8.0,
        floating_width: 6.0,
        floating_allocated_width: 0.0,
        handle_min_length: 28.0,
        bar_inner_margin: 3.0,
        bar_outer_margin: 2.0,
        dormant_background_opacity: 0.0,
        dormant_handle_opacity: 0.0,
        active_background_opacity: 0.0,
        active_handle_opacity: 0.55,
        interact_handle_opacity: 0.85,
        foreground_color: true,
        ..egui::style::ScrollStyle::floating()
    };
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.4;
    style.animation_time = 0.12;
    style.url_in_tooltip = false;
    ctx.set_global_style(style);
    crate::ui::look::install(ctx, palette);
}

/// The interface's typeface as last chosen (Settings, Appearance, Font), and
/// a face of one's own once it has been read.
struct Typeface {
    /// Inter rather than the platform's font; a face of one's own has Inter
    /// behind it too.
    inter: bool,
    /// The file and index of the face of one's own the choice names.
    wanted: Option<(std::path::PathBuf, u32)>,
    /// That face, once read off the interface thread.
    local: Option<fastframe_fonts::LocalFont>,
}

/// The window's [`Typeface`]. In tests each thread has its own, so tests
/// running together do not change each other's choice.
#[cfg(not(test))]
static TYPEFACE: std::sync::Mutex<Typeface> = std::sync::Mutex::new(Typeface {
    inter: false,
    wanted: None,
    local: None,
});

#[cfg(test)]
thread_local! {
    static TYPEFACE: std::cell::RefCell<Typeface> = const {
        std::cell::RefCell::new(Typeface {
            inter: false,
            wanted: None,
            local: None,
        })
    };
}

fn with_typeface<R>(change: impl FnOnce(&mut Typeface) -> R) -> R {
    #[cfg(not(test))]
    let result = change(
        &mut TYPEFACE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    #[cfg(test)]
    let result = TYPEFACE.with(|typeface| change(&mut typeface.borrow_mut()));
    result
}

/// Chooses the interface's typeface and installs it. Call it before
/// [`install`] with the saved choice, and again when the choice changes. A
/// face of one's own is read off the interface thread and handed over with
/// [`use_local_font`]; until then Inter draws.
pub fn set_font(ctx: &egui::Context, font: &crate::settings::FontChoice) {
    let inter = *font != crate::settings::FontChoice::System;
    let wanted = font
        .local_face()
        .map(|face| (face.path.clone(), face.index));
    let changed = with_typeface(|typeface| {
        let before = (typeface.inter, typeface.local.is_some());
        if typeface.wanted != wanted {
            typeface.local = None;
        }
        typeface.inter = inter;
        typeface.wanted = wanted;
        before != (typeface.inter, typeface.local.is_some())
    });
    if changed {
        install_fonts(ctx);
    }
}

/// Draws the interface in `font`, read from `face`, if that is still the
/// face [`set_font`] last chose. Returns whether it did.
pub fn use_local_font(
    ctx: &egui::Context,
    face: &crate::settings::LocalFace,
    font: fastframe_fonts::LocalFont,
) -> bool {
    let still_wanted = with_typeface(|typeface| {
        let still_wanted = typeface
            .wanted
            .as_ref()
            .is_some_and(|(path, index)| *path == face.path && *index == face.index);
        if still_wanted {
            typeface.local = Some(font);
        }
        still_wanted
    });
    if still_wanted {
        install_fonts(ctx);
    }
    still_wanted
}

/// Whether Inter is the chosen typeface, alone or behind a face of one's own.
#[cfg(test)]
pub fn inter_chosen() -> bool {
    with_typeface(|typeface| typeface.inter)
}

/// The typeface the interface is asked to draw with: the setting's, and
/// always Inter in tests, so layouts do not depend on the machine.
fn primary_font(inter: bool) -> fastframe_fonts::Primary {
    if cfg!(test) || inter {
        fastframe_fonts::Primary::Inter
    } else {
        fastframe_fonts::Primary::System
    }
}

/// The chosen interface font at four weights (the platform's, or Inter
/// where there is none), egui's own fonts behind it, and installed fonts
/// for the scripts it lacks, hinted as the desktop asks. A face of one's own
/// leads every weight, with Inter behind it for the glyphs it lacks. Inter
/// also draws the [`tabular`] timers. Tests never draw a face of one's own,
/// so layouts do not depend on another test's choice.
fn install_fonts(ctx: &egui::Context) {
    let (primary, local) = with_typeface(|typeface| {
        let local = if cfg!(test) {
            None
        } else {
            typeface.local.clone()
        };
        (primary_font(typeface.inter), local)
    });
    let mut fonts = font_definitions(primary, local);
    text_rendering().apply_to(&mut fonts);
    ctx.set_fonts(fonts);
    crate::markup::fonts_changed(ctx);
}

/// The interface's fonts: `primary`, led by `local` when there is one, and
/// the [`tabular`] families in Inter.
fn font_definitions(
    primary: fastframe_fonts::Primary,
    local: Option<fastframe_fonts::LocalFont>,
) -> egui::FontDefinitions {
    let mut setup = fastframe_fonts::FontSetup::default().primary(primary);
    if let Some(local) = local {
        setup = setup.local_font(local);
    }
    let mut fonts = setup.definitions();
    add_tabular(&mut fonts);
    fonts
}

/// Registers Inter at each weight as the [`tabular`] families, each falling
/// back like the interface family of the same weight.
fn add_tabular(fonts: &mut egui::FontDefinitions) {
    use fastframe_fonts::Weight;
    for weight in Weight::ALL {
        let name = format!("multizap-tabular-{}", weight.name());
        let mut data = egui::FontData::from_static(fastframe_fonts::INTER);
        data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight.value())]);
        fonts
            .font_data
            .insert(name.clone(), std::sync::Arc::new(data));
        let mut family = vec![name];
        if let Some(behind) = fonts.families.get(&weight.family()) {
            family.extend(behind.iter().cloned());
        }
        fonts.families.insert(tabular_family(weight), family);
    }
}

/// The desktop's text rendering: read once, on the first window, and kept
/// current by [`follow_text_rendering`].
static TEXT_RENDERING: std::sync::Mutex<Option<fastframe_text::TextRendering>> =
    std::sync::Mutex::new(None);

/// Set when the desktop's text rendering changed and no window has applied
/// it yet.
static TEXT_RENDERING_CHANGED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// How the desktop draws text. The first call reads its settings, which can
/// block for about a second on Linux when the desktop portal does not answer;
/// tests use the platform's defaults, so the machine does not decide them.
pub fn text_rendering() -> fastframe_text::TextRendering {
    *TEXT_RENDERING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(|| {
            if cfg!(test) {
                fastframe_text::TextRendering::platform_default()
            } else {
                fastframe_text::detect()
            }
        })
}

/// Follows changes to the desktop's font settings (the desktop portal on
/// Linux) and calls `wake` so a window picks them up through
/// [`apply_text_rendering_change`]. Elsewhere, and without a portal, the
/// settings read at start stay.
pub fn follow_text_rendering(wake: impl Fn() + Send + 'static) {
    let current = text_rendering();
    let watched = fastframe_text::watch::watch(current, move |rendering| {
        *TEXT_RENDERING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(rendering);
        TEXT_RENDERING_CHANGED.store(true, std::sync::atomic::Ordering::Release);
        wake();
    });
    if let Err(error) = watched {
        log::debug!("not following the desktop's font settings: {error}");
    }
}

/// Reinstalls the fonts when the desktop's text rendering changed since the
/// last call. Returns whether it did, so the caller reapplies its visuals.
pub fn apply_text_rendering_change(ctx: &egui::Context) -> bool {
    let changed = TEXT_RENDERING_CHANGED.swap(false, std::sync::atomic::Ordering::AcqRel);
    if changed {
        install_fonts(ctx);
    }
    changed
}

fastframe_icons::icons! {
    /// Every icon the interface draws: Phosphor's Bold weight (MIT, see
    /// `assets/icons/Phosphor-LICENSE.txt`), its Fill weight for a lit
    /// rail destination, and MultiZap's own view-once and star-slash drawn
    /// to the same stroke. Bold keeps the stroke Lucide's 2 px had at the
    /// interface's sizes; Regular reads faint on a display at 100%.
    pub enum Icon {
        prefix: "multizap-icon-",
        directory: "../assets/icons/",
        Archive => "archive",
        ArchiveFill => "archive-fill",
        ArrowDown => "arrow-down",
        ArrowLeft => "arrow-left",
        ArrowLeftRight => "arrows-left-right",
        Ban => "prohibit",
        Bell => "bell",
        BellOff => "bell-slash",
        Calendar => "calendar-blank",
        Camera => "camera",
        Check => "check",
        CheckCheck => "checks",
        ChevronDown => "caret-down",
        ChevronLeft => "caret-left",
        ChevronRight => "caret-right",
        ChevronUp => "caret-up",
        ListChecks => "list-checks",
        CircleAlert => "warning-circle",
        CircleCheck => "check-circle",
        CircleDashed => "circle-dashed",
        CircleDashedFill => "circle-dashed-fill",
        CircleX => "x-circle",
        Columns2 => "square-split-horizontal",
        Clock => "clock",
        Contact => "identification-card",
        Copy => "copy",
        Download => "download-simple",
        Timer => "timer",
        Ellipsis => "dots-three",
        Eraser => "eraser",
        ExternalLink => "arrow-square-out",
        Eye => "eye",
        EyeOff => "eye-slash",
        FileText => "file-text",
        Folder => "folder-simple",
        Forward => "arrow-bend-up-right",
        Gif => "gif",
        Heart => "heart",
        Image => "image",
        Inbox => "tray",
        InboxFill => "tray-fill",
        Info => "info",
        Keyboard => "keyboard",
        Link => "link",
        Lock => "lock-simple",
        LockFill => "lock-simple-fill",
        LockOpen => "lock-simple-open",
        LogOut => "sign-out",
        MapPin => "map-pin",
        Maximize => "arrows-out-simple",
        MessageCircle => "chat-circle",
        MessageCircleFill => "chat-circle-fill",
        Mic => "microphone",
        MicOff => "microphone-slash",
        Minimize => "arrows-in-simple",
        Minus => "minus",
        Monitor => "monitor",
        Moon => "moon",
        Music => "music-notes",
        PanelLeft => "sidebar-simple",
        Palette => "palette",
        Paperclip => "paperclip",
        Pause => "pause",
        Pencil => "pencil-simple",
        Phone => "phone",
        PhoneFill => "phone-fill",
        PhoneIncoming => "phone-incoming",
        PhoneMissed => "phone-x",
        PhoneOff => "phone-slash",
        PhoneOutgoing => "phone-outgoing",
        PhonePlus => "phone-plus",
        Pin => "push-pin",
        PinOff => "push-pin-slash",
        Play => "play",
        Plus => "plus",
        QrCode => "qr-code",
        Refresh => "arrows-clockwise",
        RotateLeft => "arrow-counter-clockwise",
        RotateRight => "arrow-clockwise",
        Reply => "arrow-bend-up-left",
        Search => "magnifying-glass",
        Send => "paper-plane-right",
        Settings => "gear",
        SettingsFill => "gear-fill",
        Shield => "shield",
        ShieldOff => "shield-slash",
        Smartphone => "device-mobile",
        Smile => "smiley",
        SquarePen => "note-pencil",
        Star => "star",
        StarFill => "star-fill",
        StarOff => "star-slash",
        Sticker => "sticker",
        Sun => "sun",
        Tag => "tag",
        TextAa => "text-aa",
        Trash => "trash",
        User => "user",
        UserMinus => "user-minus",
        UserPlus => "user-plus",
        Users => "users",
        UsersFill => "users-fill",
        Video => "video-camera",
        VideoOff => "video-camera-slash",
        ViewOnce => "view-once",
        Volume2 => "speaker-high",
        VolumeX => "speaker-x",
        WifiOff => "wifi-slash",
        X => "x",
    }
}

/// A static icon.
pub fn icon(ui: &mut egui::Ui, icon: Icon, size: f32, color: Color32) -> Response {
    ui.add(icon.image(color, size))
}

/// Paints a centered icon in `rect` without allocating space.
pub fn paint_icon(ui: &egui::Ui, icon: Icon, rect: egui::Rect, size: f32, color: Color32) {
    let icon_rect = egui::Rect::from_center_size(rect.center(), Vec2::splat(size));
    icon.image(color, size).paint_at(ui, icon_rect);
}

/// The room an icon button keeps around its icon: one is this much wider
/// than its icon.
pub const ICON_BUTTON_PAD: f32 = 12.0;

/// Frameless icon button with hover color: fastframe-ui's button drawn
/// with its [`FramelessIcon`](fastframe_ui::button_styles::FramelessIcon)
/// style, named for screen readers by its tooltip.
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    size: f32,
    color: Color32,
    hover: Color32,
    tooltip: &str,
) -> Response {
    let style = fastframe_ui::button_styles::FramelessIcon { color, hover };
    let response = ui.add(
        fastframe_ui::Button::icon_only(icon.image(color, size))
            .style(&style)
            .icon_size(size)
            // An icon-only button has no name of its own: the tooltip is
            // its name.
            .accessibility_label(tooltip),
    );
    reveal_focus(&response);
    #[cfg(any(test, feature = "demo"))]
    crate::ui::focus::name_button(ui.ctx(), tooltip, response.id);
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// Round filled icon button: fastframe-ui's button in its own colours,
/// as round as it is tall, named for screen readers by its tooltip.
pub fn circle_button(
    ui: &mut egui::Ui,
    icon: Icon,
    diameter: f32,
    fill: Color32,
    fill_hover: Color32,
    icon_color: Color32,
    tooltip: &str,
) -> Response {
    let icon_size = diameter * 0.46;
    let response = ui.add(
        fastframe_ui::Button::icon_only(icon.image(icon_color, icon_size))
            .height(diameter)
            .icon_size(icon_size)
            .colors(fastframe_ui::ButtonColors {
                background: fill,
                foreground: icon_color,
                hover_background: fill_hover,
                hover_foreground: icon_color,
            })
            .accessibility_label(tooltip),
    );
    reveal_focus(&response);
    focus_outline_on_fill(ui, response.id, response.rect, diameter / 2.0, fill);
    #[cfg(any(test, feature = "demo"))]
    crate::ui::focus::name_button(ui.ctx(), tooltip, response.id);
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// Draws the app's mark as it ships: the indigo tile and the folded ribbon M
/// of `packaging/icons/multizap.svg`, rendered once per pixel size, `size`
/// points across.
pub fn mark(ui: &egui::Ui, center: egui::Pos2, size: f32) {
    let ctx = ui.ctx();
    let pixels = (size * ctx.pixels_per_point()).round().max(1.0) as usize;
    let id = egui::Id::unique(("multizap-mark", pixels));
    let texture = match ctx.data_mut(|data| data.get_temp::<egui::TextureHandle>(id)) {
        Some(texture) => texture,
        None => {
            let rgba = crate::util::app_icon_rgba(pixels);
            let image = egui::ColorImage::from_rgba_unmultiplied([pixels, pixels], &rgba);
            let texture = ctx.load_texture(
                format!("multizap-mark-{pixels}"),
                image,
                egui::TextureOptions::LINEAR,
            );
            ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
            texture
        }
    };
    let rect = egui::Rect::from_center_size(center, Vec2::splat(size));
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
}

/// Draws the logo's shape in flat colours, for the empty conversation's faint
/// watermark: the rounded tile in `tile`, and the folded ribbon of the M in
/// `glyph`, its two folds a shade nearer the tile. The points are
/// `packaging/icons/multizap.svg`'s, in its 128-unit square, where the tile
/// is 120 across.
pub fn logo(ui: &egui::Ui, center: egui::Pos2, size: f32, tile: Color32, glyph: Color32) {
    let scale = size / 120.0;
    let at = |x: f32, y: f32| center + Vec2::new(x - 64.0, y - 64.0) * scale;
    let polygon = |points: &[(f32, f32)], fill: Color32| {
        let points = points.iter().map(|&(x, y)| at(x, y)).collect();
        egui::Shape::convex_polygon(points, fill, Stroke::NONE)
    };
    let painter = ui.painter();
    painter.rect_filled(
        egui::Rect::from_center_size(center, Vec2::splat(size)),
        CornerRadius::same((28.0 * scale).round() as u8),
        tile,
    );
    let fold = tile.lerp_to_gamma(glyph, 0.62);
    // The ribbon, each segment over the one before: the left stem, the
    // diagonal down to the valley, the diagonal up, and the right stem.
    painter.add(polygon(
        &[(30.5, 34.0), (45.5, 34.0), (45.5, 94.0), (30.5, 94.0)],
        glyph,
    ));
    painter.add(polygon(
        &[(30.5, 34.0), (45.5, 34.0), (71.5, 82.0), (56.5, 82.0)],
        fold,
    ));
    painter.add(polygon(
        &[(56.5, 82.0), (71.5, 82.0), (97.5, 34.0), (82.5, 34.0)],
        glyph,
    ));
    painter.add(polygon(
        &[(82.5, 34.0), (97.5, 34.0), (97.5, 94.0), (82.5, 94.0)],
        fold,
    ));
}

/// A pill-shaped text button: filled for the primary action, outlined
/// otherwise. fastframe-ui's button, which the look draws as a pill.
pub fn pill_button(ui: &mut egui::Ui, palette: &Palette, label: &str, primary: bool) -> Response {
    let role = if primary {
        fastframe_ui::ButtonRole::Primary
    } else {
        fastframe_ui::ButtonRole::Normal
    };
    let response = ui.add(
        fastframe_ui::Button::new(label)
            .role(role)
            .size(fastframe_ui::Size::Large),
    );
    reveal_focus(&response);
    focus_outline_on_fill(
        ui,
        response.id,
        response.rect,
        response.rect.height() / 2.0,
        if primary {
            palette.accent
        } else {
            Color32::TRANSPARENT
        },
    );
    response
}

/// Subtle button with an optional icon and label: fastframe-ui's ghost
/// button, which the look draws on the surface colour.
pub fn soft_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    active: bool,
) -> Response {
    let mut button = fastframe_ui::Button::new(label)
        .style(&fastframe_ui::button_styles::Ghost)
        .size(fastframe_ui::Size::Medium)
        .selected(active);
    if let Some(icon) = icon {
        button = button
            .icon(icon.image(palette.text, SOFT_ICON))
            .icon_size(SOFT_ICON);
    }
    let response = ui.add(button);
    reveal_focus(&response);
    // A filter that is off says so, which fastframe's button leaves unsaid.
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, label)
    });
    focus_outline(ui, response.id, response.rect, response.rect.height() / 2.0);
    response
}

/// The icon in a [`soft_button`].
const SOFT_ICON: f32 = 15.0;

/// Calculates [`soft_button`] width before layout.
pub fn soft_button_width(ui: &egui::Ui, label: &str, icon: bool) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), medium(13.0), Color32::WHITE);
    let icon_width = if icon { SOFT_ICON + 6.0 } else { 0.0 };
    (galley.size().x + icon_width + 24.0).ceil()
}

/// Whether focus last moved by keyboard, like the web's `:focus-visible`.
pub fn keyboard_focus_id() -> egui::Id {
    egui::Id::unique("keyboard-focus")
}

/// The visible control may be larger than its text editor, or circular rather
/// than rectangular. Keep its outline geometry with the current frame only.
#[derive(Clone, Copy, Debug)]
pub struct FocusOutline {
    pub rect: egui::Rect,
    pub radius: f32,
    pub clip: egui::Rect,
    pub frame: u64,
    pub fill: Color32,
}

pub fn focus_outline(ui: &egui::Ui, id: egui::Id, rect: egui::Rect, radius: f32) {
    focus_outline_on_fill(ui, id, rect, radius, Color32::TRANSPARENT);
}

fn focus_outline_on_fill(
    ui: &egui::Ui,
    id: egui::Id,
    rect: egui::Rect,
    radius: f32,
    fill: Color32,
) {
    let outline = FocusOutline {
        rect,
        radius,
        clip: ui.clip_rect(),
        frame: ui.ctx().cumulative_frame_nr(),
        fill,
    };
    ui.ctx()
        .data_mut(|data| data.insert_temp(id.with("focus-outline"), outline));
}

/// Leaves the focused widget to show its focus itself when it lies in
/// `ui`'s layer, as a fastframe-ui menu's rows do by their highlight: the
/// central ring then skips it.
pub fn no_focus_ring_in_layer(ui: &egui::Ui) {
    let ctx = ui.ctx();
    let Some(id) = ctx.memory(|memory| memory.focused()) else {
        return;
    };
    if ctx
        .read_response(id)
        .is_some_and(|response| response.layer_id == ui.layer_id())
    {
        focus_outline(ui, id, egui::Rect::NOTHING, 0.0);
    }
}

/// Scrolls a widget that keyboard focus reached into view. egui does not do
/// this itself, and a scroll target only counts when set while the widget's
/// scroll area is being laid out, so each focusable widget calls this.
pub fn reveal_focus(response: &Response) {
    reveal_focus_aligned(response, None);
}

/// [`reveal_focus`] for a widget in `ui`'s scroll area that may be too short
/// for the margin egui keeps around a scroll target (ours, and the item
/// spacing at each end): there egui would line the margin up with the top
/// and leave the widget's foot cut off, so the widget is centred instead.
pub fn reveal_focus_in(ui: &egui::Ui, response: &Response) {
    let margin = 2.0 * (FOCUS_SCROLL_MARGIN + ui.spacing().item_spacing.y);
    let short = response.rect.height() + margin > ui.clip_rect().height();
    reveal_focus_aligned(response, short.then_some(egui::Align::Center));
}

/// Room kept around a widget [`reveal_focus`] scrolls into view.
const FOCUS_SCROLL_MARGIN: f32 = 4.0;

fn reveal_focus_aligned(response: &Response, align: Option<egui::Align>) {
    let keyboard = response
        .ctx
        .data(|data| data.get_temp::<bool>(keyboard_focus_id()).unwrap_or(false));
    // Once per focus change: scrolling again before the first scroll lands
    // would overshoot.
    if keyboard && response.gained_focus() && response.interact_rect != response.rect {
        // Jump rather than glide: the focus should be visible at once.
        // A small margin avoids subpixel clipping when scroll offsets round to
        // device pixels, and leaves room for the focus stroke.
        let mut target = response.clone();
        target.rect = target.rect.expand(FOCUS_SCROLL_MARGIN);
        target.scroll_to_me_animation(align, egui::style::ScrollAnimation::none());
    }
}

/// Animated busy indicator: fastframe-ui's stepped spinner, one spoke lit
/// with the others fading behind it, ten frames a second.
pub fn spinner(ui: &mut egui::Ui, size: f32, color: Color32) -> Response {
    progress(ui, size, None, color)
}

/// Paints a centered spinner `size` points across in `rect` without
/// allocating space: fastframe-ui's stepped spinner.
pub fn paint_spinner(ui: &egui::Ui, rect: egui::Rect, size: f32, color: Color32) {
    paint_progress(ui, rect, size, None, color);
}

/// A ring `size` points across in the middle of `rect`, filled to
/// `fraction` of the way round, or a stepped spinner while how far it has
/// got is unknown, painted without allocating space: fastframe-ui's
/// progress circle.
pub fn paint_progress(
    ui: &egui::Ui,
    rect: egui::Rect,
    size: f32,
    fraction: Option<f32>,
    color: Color32,
) {
    let ring = egui::Rect::from_center_size(rect.center(), Vec2::splat(size));
    fastframe_ui::Progress::new()
        .style(&fastframe_ui::progress_styles::Circular)
        .value(fraction.map(|fraction| fraction * 100.0))
        .color(color)
        .paint_at(ui, ring);
}

/// A ring `size` points across filled to `fraction`, or a [`spinner`] while
/// how far it has got is unknown: fastframe-ui's progress circle in space
/// of its own.
pub fn progress(ui: &mut egui::Ui, size: f32, fraction: Option<f32>, color: Color32) -> Response {
    ui.add(
        fastframe_ui::Progress::new()
            .style(&fastframe_ui::progress_styles::Circular)
            .value(fraction.map(|fraction| fraction * 100.0))
            .width(size)
            .color(color),
    )
}

/// Truncated single-line text.
pub fn text(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    font: egui::FontId,
    color: Color32,
) -> Response {
    ui.add(
        egui::Label::new(egui::RichText::new(text).font(font).color(color))
            .truncate()
            .selectable(false),
    )
}

/// Selectable text label.
pub fn selectable_text(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    font: egui::FontId,
    color: Color32,
) -> Response {
    ui.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).selectable(true))
}

/// Wrapping text label.
pub fn paragraph(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    font: egui::FontId,
    color: Color32,
) -> Response {
    ui.add(
        egui::Label::new(egui::RichText::new(text).font(font).color(color))
            .wrap()
            .selectable(false),
    )
}

/// Clickable single-line text with a hover underline.
pub fn link(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    font: egui::FontId,
    color: Color32,
) -> Response {
    let response = ui.add(
        egui::Label::new(egui::RichText::new(text).font(font).color(color))
            .truncate()
            .selectable(false)
            .sense(Sense::click()),
    );
    if response.hovered() {
        let rect = response.rect;
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(1.0, color));
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn section_title(ui: &mut egui::Ui, palette: &Palette, label: &str) -> Response {
    text(ui, label, bold(17.0), palette.text)
}

pub fn subtle(ui: &mut egui::Ui, palette: &Palette, label: &str) -> Response {
    text(ui, label, regular(13.0), palette.secondary)
}

/// Below this contrast with white an accent is pale ([`Palette::pale_accent`]):
/// a white mark on it could not be told from it.
const PALE_ACCENT: f32 = 1.5;

/// The near-black text goes to on a light bubble its palette's text does not
/// read on.
pub const INK: Color32 = Color32::from_rgb(0x12, 0x12, 0x14);

/// The text for a fill the palette did not choose its text for: `text` where
/// it reads at 4.5:1 on `fill`, else white or [`INK`], whichever reads better.
pub fn text_on(fill: Color32, text: Color32) -> Color32 {
    if contrast(text, fill) >= 4.5 {
        text
    } else if contrast(Color32::WHITE, fill) >= contrast(INK, fill) {
        Color32::WHITE
    } else {
        INK
    }
}

/// Mixes two colors; `t = 1` returns `b`.
pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// WCAG contrast ratio between two opaque colours, from 1 to 21.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    fn luminance(color: Color32) -> f32 {
        let channel = |value: u8| {
            let value = f32::from(value) / 255.0;
            if value <= 0.040_45 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
    }
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `color`, blended toward `toward` only as far as needed to reach `target`
/// contrast on `background`.
pub fn readable_on(background: Color32, color: Color32, toward: Color32, target: f32) -> Color32 {
    let mut step = 0.0;
    loop {
        let candidate = blend(color, toward, step);
        if step >= 1.0 || contrast(candidate, background) >= target {
            return candidate;
        }
        step = (step + 0.05_f32).min(1.0);
    }
}

/// `color`, blended toward `toward` only as far as needed to reach `target`
/// contrast on every one of `backgrounds`.
pub fn readable_on_all(
    backgrounds: &[Color32],
    color: Color32,
    toward: Color32,
    target: f32,
) -> Color32 {
    let mut step = 0.0;
    loop {
        let candidate = blend(color, toward, step);
        if step >= 1.0
            || backgrounds
                .iter()
                .all(|background| contrast(candidate, *background) >= target)
        {
            return candidate;
        }
        step = (step + 0.05_f32).min(1.0);
    }
}

/// Native macOS layout, also selectable in offline layout previews.
pub fn macos_chrome(ctx: &egui::Context) -> bool {
    #[cfg(any(test, feature = "demo"))]
    if ctx.data(|data| {
        data.get_temp::<bool>(egui::Id::unique("macos-preview"))
            .unwrap_or(false)
    }) {
        return true;
    }
    let _ = ctx;
    cfg!(target_os = "macos")
}

#[cfg(any(test, feature = "demo"))]
pub fn preview_macos(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("macos-preview"), true));
}

/// Horizontal clearance for the window's buttons at the left of its top
/// edge: the traffic lights on macOS, which do not scale with UI zoom, or the
/// caption buttons MultiZap draws where the desktop puts them on the left.
pub fn traffic_light_inset(ctx: &egui::Context) -> f32 {
    if cfg!(target_os = "macos") {
        fastframe_titlebar::footprint(ctx, TOP_BAR_HEIGHT).left
    } else if macos_chrome(ctx) && !ctx.input(|input| input.viewport().fullscreen.unwrap_or(false))
    {
        // The demo's preview of the macOS layout on other platforms.
        fastframe_titlebar::TRAFFIC_LIGHTS_WIDTH / ctx.zoom_factor()
    } else {
        caption_footprint(ctx).left
    }
}

/// Whether MultiZap draws the window's title bar itself: on Windows and
/// Linux when Settings > Appearance > Custom title bar is on
/// (fastframe-titlebar), or in a layout test's preview of it.
pub fn drawn_titlebar(ctx: &egui::Context) -> bool {
    #[cfg(any(test, feature = "demo"))]
    if ctx.data(|data| {
        data.get_temp::<fastframe_titlebar::Footprint>(titlebar_preview_id())
            .is_some()
    }) {
        return true;
    }
    let _ = ctx;
    fastframe_titlebar::enabled()
}

/// Whether MultiZap draws a title bar of its own across the window's top, with
/// the caption buttons at its corners: Windows and Linux with Settings >
/// Appearance > Custom title bar on. Everything else starts under it.
pub fn drawn_bar(ctx: &egui::Context) -> bool {
    drawn_titlebar(ctx) && !macos_chrome(ctx)
}

/// Whether the headers run to the window's top edge and share it with the
/// window's buttons: macOS's hidden title bar. Under the bar MultiZap draws
/// on Windows and Linux they start below it instead.
pub fn chrome_in_headers(ctx: &egui::Context) -> bool {
    macos_chrome(ctx)
}

/// The room the caption buttons MultiZap draws take at each end of the top
/// edge, in the bar [`TITLEBAR_HEIGHT`] tall. Zero on macOS (the traffic
/// lights are [`traffic_light_inset`]), under the desktop's own title bar,
/// and in full screen.
pub fn caption_footprint(ctx: &egui::Context) -> fastframe_titlebar::Footprint {
    #[cfg(any(test, feature = "demo"))]
    if let Some(preview) =
        ctx.data(|data| data.get_temp::<fastframe_titlebar::Footprint>(titlebar_preview_id()))
    {
        let fullscreen = ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
        return if fullscreen {
            fastframe_titlebar::Footprint::default()
        } else {
            preview
        };
    }
    if cfg!(target_os = "macos") {
        return fastframe_titlebar::Footprint::default();
    }
    fastframe_titlebar::footprint(ctx, TITLEBAR_HEIGHT)
}

/// How far below the window's top the middle of the caption buttons
/// MultiZap draws stands, for what shares their row and should stand level
/// with them. fastframe-titlebar's geometry: GNOME's round buttons are 28
/// points tall and 14 down from the top; Windows' fill the caption row below
/// its 5-point resize border, which a maximized window has not.
pub fn caption_middle(ctx: &egui::Context) -> f32 {
    if cfg!(any(target_os = "linux", target_os = "freebsd")) {
        14.0 + 28.0 / 2.0
    } else {
        let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
        let border = if maximized { 0.0 } else { 5.0 };
        (border + caption_footprint(ctx).height) / 2.0
    }
}

#[cfg(any(test, feature = "demo"))]
fn titlebar_preview_id() -> egui::Id {
    egui::Id::unique("titlebar-preview")
}

/// Lays the window out around drawn caption buttons taking `footprint`, for
/// layout tests. The buttons themselves follow the process-wide choice
/// (`fastframe_titlebar::set_enabled`), which tests running side by side
/// must not change, so only the room they take is previewed here; the demo
/// binary's `--demo-titlebar` makes the choice for real.
#[cfg(any(test, feature = "demo"))]
pub fn preview_titlebar(ctx: &egui::Context, footprint: fastframe_titlebar::Footprint) {
    ctx.data_mut(|data| data.insert_temp(titlebar_preview_id(), footprint));
}

/// Traffic-light strip used only while linking, before the chat header exists.
pub fn titlebar_inset(ctx: &egui::Context) -> f32 {
    if macos_chrome(ctx) && !ctx.input(|input| input.viewport().fullscreen.unwrap_or(false)) {
        28.0 / ctx.zoom_factor()
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A face of one's own leads every weight of the interface, with Inter
    /// behind it for the glyphs it lacks; timers stay in Inter's figures.
    #[test]
    fn a_face_of_ones_own_leads_the_interface_and_timers_stay_inter() {
        use fastframe_fonts::Weight;
        let local = fastframe_fonts::LocalFont::from_bytes(fastframe_fonts::INTER.to_vec(), 0)
            .expect("Inter is a face the interface can draw with");
        let fonts = font_definitions(fastframe_fonts::Primary::Inter, Some(local));
        for weight in Weight::ALL {
            let family = &fonts.families[&weight.family()];
            assert_eq!(family[0], format!("fastframe-local-{}", weight.name()));
            assert!(family.len() > 1, "Inter stays behind it");
            let tabular = &fonts.families[&tabular_family(weight)];
            assert_eq!(tabular[0], format!("multizap-tabular-{}", weight.name()));
        }
        let plain = font_definitions(fastframe_fonts::Primary::Inter, None);
        assert!(
            Weight::ALL
                .iter()
                .all(|weight| !plain.families[&weight.family()][0].starts_with("fastframe-local"))
        );
    }

    /// Timers count in Inter's tabular figures whatever face draws the
    /// rest, and fall back like the interface text of their weight.
    #[test]
    fn timers_count_in_figures_of_one_width() {
        use fastframe_fonts::Weight;
        let mut fonts = fastframe_fonts::FontSetup::default().definitions();
        add_tabular(&mut fonts);
        for weight in Weight::ALL {
            let family = &fonts.families[&tabular_family(weight)];
            assert_eq!(family[0], format!("multizap-tabular-{}", weight.name()));
            assert_eq!(family[1..], fonts.families[&weight.family()][..]);
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let widths: Vec<f32> = ["0:00", "1:11", "8:48"]
            .into_iter()
            .map(|time| {
                ctx.fonts_mut(|fonts| {
                    fonts
                        .layout_no_wrap(
                            time.into(),
                            tabular(Weight::Medium, 14.0),
                            egui::Color32::WHITE,
                        )
                        .size()
                        .x
                })
            })
            .collect();
        ctx.tex_manager().write().take_delta().clear();
        assert!(
            widths.iter().all(|width| (width - widths[0]).abs() < 0.01),
            "{widths:?}"
        );
    }

    #[test]
    fn raised_surfaces_get_a_lit_edge_and_a_denser_shadow() {
        let preset = |name: &str| {
            crate::theme::presets()
                .find(|theme| theme.filename == name)
                .unwrap()
                .palette
        };
        // A mid-dark custom palette follows too.
        let mut mid = Palette::dark();
        mid.chat = Color32::from_rgb(0x3a, 0x3f, 0x4b);
        mid.bubble_in = Color32::from_rgb(0x4c, 0x52, 0x60);
        let palettes = [
            Palette::dark(),
            preset("Catppuccin.json"),
            mid,
            Palette::light(),
            preset("Catppuccin Latte.json"),
        ];
        let luminance = |color: Color32| contrast(color, Color32::BLACK);
        for palette in palettes {
            for fill in [palette.bubble_in, palette.bubble_out, palette.panel] {
                let edge = palette.raised_edge(fill);
                // Lighter than the surface, or the same where it is white.
                assert!(
                    luminance(edge) > luminance(fill) || fill == Color32::WHITE,
                    "{fill:?} -> {edge:?}"
                );
                if palette.dark {
                    // Close to a bubble: a hint, not an outline.
                    if fill != palette.panel {
                        let lift = contrast(edge, palette.chat) / contrast(fill, palette.chat);
                        assert!(lift > 1.05 && lift < 1.6, "{fill:?} -> {edge:?}: {lift}");
                    }
                } else {
                    // Toward white, never toward the dark text.
                    assert_eq!(edge, fill.lerp_to_gamma(Color32::WHITE, LIGHT_EDGE_TINT));
                }
            }
            // The same lift in every theme, as heavy as the light theme's.
            let shadow = palette.bubble_shadow();
            assert_eq!((shadow.offset, shadow.blur), ([0, 2], 6));
            assert_eq!(
                shadow.color,
                Palette::light().bubble_shadow().color,
                "{:?}",
                palette.shadow
            );
        }
    }

    /// The palette decides the theme, and the desktop's rendering its text
    /// options: linear coverage in both themes on Linux, as GTK draws it.
    #[test]
    fn text_follows_the_desktop_rendering_in_both_themes() {
        let rendering = text_rendering();
        for palette in [Palette::dark(), Palette::light()] {
            let ctx = egui::Context::default();
            apply(&ctx, &palette);
            let options = ctx.global_style().visuals.text_options;
            assert_eq!(
                options.color_transfer_function,
                rendering.color_transfer_function(palette.dark),
                "dark: {}",
                palette.dark
            );
            assert_eq!(options.subpixel_binning, rendering.subpixel_positioning);
            #[cfg(target_os = "linux")]
            assert_eq!(
                options.color_transfer_function,
                egui::epaint::FontColorTransferFunction::Off
            );
        }
    }

    fn assert_readable(name: &str, pairs: &[(&str, Color32, Color32)], target: f32) {
        for (what, color, background) in pairs {
            let ratio = contrast(*color, *background);
            assert!(
                ratio >= target,
                "{name}: {what} is {ratio:.2}:1, needs {target}:1"
            );
        }
    }

    /// Secondary and dim carry real content: previews, times, numbers,
    /// hints. They must reach WCAG AA wherever the built-in themes put them.
    #[test]
    fn built_in_text_colours_reach_aa() {
        for (name, p) in [
            ("dark", Palette::dark()),
            ("light", Palette::light()),
            ("messages", Palette::messages()),
            ("messages light", Palette::messages_light()),
        ] {
            let mut pairs = Vec::new();
            for (surface, background) in [
                ("window", p.window),
                ("panel", p.panel),
                ("surface", p.surface),
                ("menu", p.overlay),
            ] {
                pairs.push((
                    "secondary on ".to_owned() + surface,
                    p.secondary,
                    background,
                ));
                pairs.push(("dim on ".to_owned() + surface, p.dim, background));
            }
            // The Messages palettes take the Mac's system blue as their
            // accent, with white labels on it, exactly as macOS draws its
            // own controls; Apple accepts under 4.5:1 there, so they are
            // checked against Apple's colours in `messages_accent_is_apples`
            // instead. Their text colours above still reach AA.
            if p.bubbles != BubbleStyle::Messages {
                pairs.push(("accent text on panel".into(), p.accent, p.panel));
                pairs.push(("button label on accent".into(), p.on_accent, p.accent));
            }
            let pairs: Vec<_> = pairs
                .iter()
                .map(|(what, color, background)| (what.as_str(), *color, *background))
                .collect();
            assert_readable(name, &pairs, 4.5);
        }
        let light = Palette::light();
        assert_readable(
            "light",
            &[
                ("secondary on chat", light.secondary, light.chat),
                ("dim on chat", light.dim, light.chat),
            ],
            4.5,
        );
        // MultiZap's own palettes keep them readable on the hovered and
        // selected rows too; the Messages palettes take Apple's greys.
        for (name, p) in [("dark", Palette::dark()), ("light", Palette::light())] {
            assert_readable(
                name,
                &[
                    ("secondary on hover", p.secondary, p.surface_hover),
                    ("dim on hover", p.dim, p.surface_hover),
                    ("secondary on selected", p.secondary, p.surface_active),
                    ("dim on selected", p.dim, p.surface_active),
                ],
                4.5,
            );
        }
    }

    /// Initials and the group icon are white on the avatar's colour, at the
    /// size of large text: 3:1 on every hue, in either palette.
    #[test]
    fn avatar_initials_read_on_every_hue() {
        for palette in [Palette::dark(), Palette::light()] {
            for hue in 0..360 {
                let ratio = contrast(Color32::WHITE, palette.avatar(hue as f32));
                assert!(
                    ratio >= 3.0,
                    "dark {}, hue {hue}: {ratio:.2}:1",
                    palette.dark
                );
            }
        }
    }

    /// Links in others' Messages bubbles reach WCAG AA, as does their
    /// secondary text.
    #[test]
    fn links_read_on_messages_bubbles() {
        for palette in [Palette::messages(), Palette::messages_light()] {
            let fill = palette.bubble_in;
            let inside = palette.on_bubble(false);
            for (what, color) in [("link", inside.link), ("secondary", inside.secondary)] {
                let ratio = contrast(color, fill);
                assert!(ratio >= 4.5, "dark {}, {what}: {ratio:.2}:1", palette.dark);
            }
        }
    }

    /// The Messages palettes' accent is the Mac's system blue
    /// (`NSColor.systemBlue`, macOS 27: `#0088FF` in Aqua, `#0091FF` in
    /// Dark Aqua), with white on it, as macOS draws its controls.
    #[test]
    fn messages_accent_is_apples() {
        let light = Palette::messages_light();
        assert_eq!(light.accent, Color32::from_rgb(0x00, 0x88, 0xff));
        assert_eq!(light.on_accent, Color32::WHITE);
        let dark = Palette::messages();
        assert_eq!(dark.accent, Color32::from_rgb(0x00, 0x91, 0xff));
        assert_eq!(dark.on_accent, Color32::WHITE);
    }

    /// Your own Messages bubbles follow a default Mac exactly rather than
    /// WCAG: iMessage blue with white text, links and ticks on it, which
    /// Apple accepts at under 4.5:1 (about 1.9:1 at the light gradient's
    /// cyan top). Their colours are Apple's, and everything on them is
    /// white, the most any colour reaches on that blue.
    #[test]
    fn own_messages_bubbles_follow_apple() {
        for (palette, blue) in [
            (Palette::messages(), MESSAGES_BLUE_DARK),
            (Palette::messages_light(), MESSAGES_BLUE_LIGHT),
        ] {
            assert_eq!(palette.bubble_out_gradient(), Some((blue[0], blue[1])));
            let inside = palette.on_bubble(true);
            let white = |c: Color32| {
                contrast(c, palette.bubble_out)
                    >= contrast(Color32::WHITE, palette.bubble_out) * 0.9
            };
            assert!(white(inside.text), "dark {}: text", palette.dark);
            assert!(white(inside.link), "dark {}: link", palette.dark);
            assert_eq!(inside.accent, Color32::WHITE);
        }
    }

    /// The bubble style never comes from a stored palette, so a cached or
    /// edited one cannot turn a custom theme into the Messages style.
    #[test]
    fn stored_palettes_keep_rounded_bubbles() {
        let mut stored = serde_json::to_value(Palette::messages()).unwrap();
        stored["bubbles"] = "messages".into();
        let palette: Palette = serde_json::from_value(stored).unwrap();
        assert_eq!(palette.bubbles, BubbleStyle::Rounded);
    }

    /// Bubble contents stay readable for every palette, custom ones included.
    #[test]
    fn bubble_text_is_readable_in_every_palette() {
        let palettes = [
            ("dark", Palette::dark()),
            ("light", Palette::light()),
            ("messages", Palette::messages()),
            ("messages light", Palette::messages_light()),
        ]
        .into_iter()
        .map(|(name, palette)| (name.to_owned(), palette))
        .chain(presets().map(|theme| (theme.filename.clone(), theme.palette)));
        for (name, palette) in palettes {
            for own in [false, true] {
                // Your own Messages bubbles are Apple's white on iMessage
                // blue: see `own_messages_bubbles_follow_apple`.
                if own && palette.bubbles == BubbleStyle::Messages {
                    continue;
                }
                let fill = if own {
                    palette.bubble_out
                } else {
                    palette.bubble_in
                };
                let bubble = palette.on_bubble(own);
                let name = format!("{name}, {} bubble", if own { "own" } else { "their" });
                assert_readable(
                    &name,
                    &[
                        ("text", bubble.text, fill),
                        ("secondary", bubble.secondary, fill),
                        ("dim", bubble.dim, fill),
                    ],
                    4.5,
                );
                assert_readable(&name, &[("read ticks", bubble.read, fill)], 3.0);
            }
        }
    }

    /// WCAG contrast ratio between two opaque colours.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |color: Color32| {
            let linear = egui::Rgba::from(color);
            0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b()
        };
        let (light, dark) = {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b), a.min(b))
        };
        (light + 0.05) / (dark + 0.05)
    }

    #[test]
    fn spotifast_palettes_also_colour_the_conversation() {
        // The shared palettes only: MultiZap's own Prisma sets a chat colour
        // of its own.
        let themes: Vec<_> = fastframe_theme::presets::themes::<Palette>().collect();
        assert_eq!(themes.len(), 12);
        for theme in themes {
            let palette = theme.palette;
            assert_eq!(palette.chat, palette.window);
            assert_eq!(
                palette.bubble_in,
                palette.surface.lerp_to_gamma(palette.text, 0.05)
            );
            assert_ne!(palette.bubble_out, palette.bubble_in);
            assert_eq!(palette.link, palette.accent);
            // Bubbles stand out from the chat more than surfaces do, and
            // their text stays readable.
            let name = &theme.filename;
            assert!(
                contrast(palette.bubble_in, palette.chat) > contrast(palette.surface, palette.chat),
                "{name}: incoming bubbles stand out"
            );
            assert!(
                contrast(palette.bubble_out, palette.chat) > 1.35,
                "{name}: outgoing bubbles stand out"
            );
            for bubble in [palette.bubble_in, palette.bubble_out] {
                assert!(
                    contrast(palette.text, bubble) >= 4.5,
                    "{name}: text on {bubble:?} is readable"
                );
            }
            assert_eq!(
                palette.dark,
                !matches!(
                    theme.filename.as_str(),
                    "Alucard.json" | "Catppuccin Latte.json" | "Rose Pine Dawn.json"
                )
            );
        }
    }

    #[test]
    fn rose_pine_dawn_hovered_primary_buttons_keep_readable_content() {
        let palette = presets()
            .find(|theme| theme.filename == "Rose Pine Dawn.json")
            .unwrap()
            .palette;
        let ratio = contrast(palette.on_accent, palette.accent_hover);
        assert!(ratio >= 4.5, "hover contrast is only {ratio:.2}:1");
    }

    /// Every colour MultiZap has can be set by name, including the chat
    /// colours Spotifast's palettes lack; explicit ones win over derived ones.
    #[test]
    fn palette_files_set_every_colour_and_keep_explicit_chat_colours() {
        let palette: Palette = fastframe_theme::parse_palette(
            r##"{"base":"light","colors":{"window":"#101010","accent":"#203040","chat":"#010203","bubble_out":"#040506","shadow":"#00000080"}}"##,
        )
        .unwrap();
        assert!(!palette.dark);
        assert_eq!(palette.chat, Color32::from_rgb(1, 2, 3));
        assert_eq!(palette.bubble_out, Color32::from_rgb(4, 5, 6));
        assert_eq!(palette.link, Color32::from_rgb(0x20, 0x30, 0x40));
        assert_eq!(palette.shadow, Color32::from_black_alpha(128));
        assert_eq!(palette.panel, Palette::light().panel);
        for name in [
            "window",
            "panel",
            "surface",
            "surface_hover",
            "surface_active",
            "outline",
            "text",
            "secondary",
            "dim",
            "accent",
            "accent_hover",
            "on_accent",
            "danger",
            "warning",
            "overlay",
            "shadow",
            "chat",
            "bubble_in",
            "bubble_out",
            "link",
            "read",
        ] {
            let mut palette = Palette::dark();
            assert!(
                fastframe_theme::Palette::set(&mut palette, name, Color32::RED),
                "{name}"
            );
        }
        assert!(
            fastframe_theme::parse_palette::<Palette>(r##"{"colors":{"typo":"#ffffff"}}"##)
                .is_err()
        );
    }

    /// MultiZap's Omarchy template adds the chat colours to the base ones and
    /// renders as Omarchy's own renderer does.
    #[test]
    fn the_omarchy_template_renders_like_omarchy_in_light_and_dark_themes() {
        const TEMPLATE: &str = include_str!("../contrib/omarchy/multizap.json.tpl");
        for (colors, expected) in [
            (
                include_str!("../tests/fixtures/omarchy/catppuccin.tsv"),
                include_str!("../tests/fixtures/omarchy/catppuccin.json"),
            ),
            (
                include_str!("../tests/fixtures/omarchy/catppuccin-latte.tsv"),
                include_str!("../tests/fixtures/omarchy/catppuccin-latte.json"),
            ),
        ] {
            let actual =
                fastframe_theme::omarchy::render_seed::<Palette>(TEMPLATE, colors).unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
                serde_json::from_str::<serde_json::Value>(expected).unwrap()
            );
        }
        assert_eq!(DESKTOP_THEMES.omarchy_template, TEMPLATE);
        // A copy of the current template is never taken for an outdated one.
        assert!(
            !DESKTOP_THEMES
                .omarchy_previous_templates
                .contains(&TEMPLATE)
        );
    }

    /// The hook packages install must be the one fastframe-theme describes.
    /// A Windows checkout may turn its line endings into CRLF.
    #[test]
    fn the_shipped_omarchy_hook_has_not_drifted() {
        assert_eq!(
            include_str!("../contrib/omarchy/multizap-theme").replace("\r\n", "\n"),
            fastframe_theme::omarchy::hook_script("multizap")
        );
    }

    /// The colours `derive` completes, and the colours they follow.
    const DERIVED_INTERFACE: [&str; 7] = [
        "accent_hover",
        "on_accent",
        "surface_hover",
        "surface_active",
        "outline",
        "secondary",
        "dim",
    ];

    /// A file that is only an accent colour gets a hover of that accent and
    /// a colour on it that reads, not Indigo's violet and its ink.
    #[test]
    fn a_file_with_only_an_accent_derives_its_hover_and_the_colour_on_it() {
        for (base, accent) in [
            ("dark", "#ffd166"),
            ("dark", "#1d3f8f"),
            ("light", "#0a7d3b"),
            ("light", "#ffe08a"),
        ] {
            let palette: Palette = fastframe_theme::parse_palette(&format!(
                r#"{{"base":"{base}","colors":{{"accent":"{accent}"}}}}"#
            ))
            .unwrap();
            let start = if base == "dark" {
                Palette::dark()
            } else {
                Palette::light()
            };
            assert_eq!(
                palette.accent_hover,
                palette.accent.lerp_to_gamma(palette.text, ACCENT_HOVER_MIX)
            );
            assert_ne!(palette.accent_hover, start.accent_hover);
            // The window or the text, whichever reads better on the accent.
            assert!(palette.on_accent == palette.window || palette.on_accent == palette.text);
            let ratio = super::contrast(palette.on_accent, palette.accent);
            assert!(
                ratio >= super::contrast(palette.window, palette.accent)
                    && ratio >= super::contrast(palette.text, palette.accent),
                "{base} {accent}"
            );
            assert!(ratio >= 4.5, "{base} {accent}: {ratio:.2}:1");
            // Nothing else moves: the rest is the base's.
            assert_eq!(palette.surface_hover, start.surface_hover);
            assert_eq!(palette.secondary, start.secondary);
        }
    }

    /// A file with a surface and no hover or selection gets both from it.
    #[test]
    fn a_file_with_only_a_surface_derives_hover_and_selection() {
        let palette: Palette =
            fastframe_theme::parse_palette(r##"{"colors":{"surface":"#203a2c"}}"##).unwrap();
        assert_eq!(
            palette.surface_hover,
            palette
                .surface
                .lerp_to_gamma(palette.text, SURFACE_HOVER_MIX)
        );
        assert_eq!(
            palette.surface_active,
            palette
                .surface
                .lerp_to_gamma(palette.text, SURFACE_ACTIVE_MIX)
        );
        assert_ne!(palette.surface_hover, Palette::dark().surface_hover);
        // Lighter step by step toward the light text.
        let lift = |color| super::contrast(color, Color32::BLACK);
        assert!(lift(palette.surface) < lift(palette.surface_hover));
        assert!(lift(palette.surface_hover) < lift(palette.surface_active));
        // Given ones are kept.
        let given: Palette = fastframe_theme::parse_palette(
            r##"{"colors":{"surface":"#203a2c","surface_hover":"#010101"}}"##,
        )
        .unwrap();
        assert_eq!(given.surface_hover, Color32::from_rgb(1, 1, 1));
        assert_eq!(given.surface_active, palette.surface_active);
    }

    /// A new panel brings its own outline.
    #[test]
    fn a_file_with_a_panel_derives_its_outline() {
        let palette: Palette =
            fastframe_theme::parse_palette(r##"{"base":"light","colors":{"panel":"#fdf6e3"}}"##)
                .unwrap();
        assert_eq!(
            palette.outline,
            palette.panel.lerp_to_gamma(palette.text, OUTLINE_MIX)
        );
    }

    /// Secondary and dim text that follow a new text, panel or window colour
    /// read at 4.5:1 on the panel, the window and the surface, however close
    /// the colours given are.
    #[test]
    fn derived_secondary_and_dim_text_stay_readable() {
        for colors in [
            r##""text":"#c0c0c0""##,
            r##""panel":"#3a3f4b""##,
            r##""window":"#4a4f5b""##,
            r##""text":"#9aa0a6","panel":"#2b2b2b","window":"#202020""##,
        ]
        .into_iter()
        .flat_map(|colors| [("dark", colors), ("light", colors)])
        {
            let (base, colors) = colors;
            let palette: Palette = fastframe_theme::parse_palette(&format!(
                r#"{{"base":"{base}","colors":{{{colors}}}}}"#
            ))
            .unwrap();
            for (what, color) in [("secondary", palette.secondary), ("dim", palette.dim)] {
                for background in [palette.panel, palette.window, palette.surface] {
                    let ratio = super::contrast(color, background);
                    // Only the text itself may fall short, when even it does.
                    assert!(
                        ratio >= 4.5 || color == palette.text,
                        "{base} {colors}: {what} is {ratio:.2}:1 on {background:?}"
                    );
                }
            }
        }
        // Softer than the text where the colours allow it.
        let palette: Palette =
            fastframe_theme::parse_palette(r##"{"colors":{"text":"#f0f0f0"}}"##).unwrap();
        assert_ne!(palette.secondary, palette.text);
        assert_ne!(palette.dim, palette.secondary);
    }

    /// The shared palettes and MultiZap's Omarchy template give every colour
    /// `derive` would otherwise complete, so they look as they always did.
    #[test]
    fn shared_palettes_and_the_omarchy_template_give_every_derived_colour() {
        let names = |json: &str| -> Vec<String> {
            let value: serde_json::Value = serde_json::from_str(json).unwrap();
            value["colors"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect()
        };
        let files = fastframe_theme::presets::FILES
            .iter()
            .map(|(name, json)| (*name, *json))
            .chain([(
                "omarchy template",
                include_str!("../contrib/omarchy/multizap.json.tpl"),
            )]);
        for (file, json) in files {
            let given = names(json);
            for name in DERIVED_INTERFACE {
                assert!(given.iter().any(|g| g == name), "{file} lacks {name}");
            }
        }
    }

    #[test]
    fn readable_on_leaves_a_readable_colour_alone() {
        let light = Palette::light();
        assert_eq!(
            readable_on(light.bubble_in, light.secondary, light.text, 4.5),
            light.secondary
        );
    }

    /// Every palette MultiZap draws: its own, Messages, and the shared ones.
    fn every_palette() -> Vec<(String, Palette)> {
        [
            ("dark", Palette::dark()),
            ("light", Palette::light()),
            ("messages", Palette::messages()),
            ("messages light", Palette::messages_light()),
        ]
        .into_iter()
        .map(|(name, palette)| (name.to_owned(), palette))
        .chain(presets().map(|theme| (theme.filename.clone(), theme.palette)))
        .collect()
    }

    /// Links take the accent, so an accent too close to the panels and the
    /// chat to read as text is moved toward the text until links read at
    /// 4.5:1 on every one of them, while an accent that already reads stays
    /// as picked.
    #[test]
    fn a_picked_accent_keeps_links_readable() {
        let pale = Color32::from_rgb(0xf5, 0xe6, 0x63);
        let light = Palette::light().with_own_colors(Some(pale), None, None);
        for background in [light.panel, light.window, light.chat, light.surface] {
            assert!(contrast(light.link, background) >= 4.5);
        }
        assert_ne!(light.link, pale, "a pale yellow on white cannot be a link");
        assert_eq!(light.accent, pale, "the accent itself is not touched");
        let blue = Color32::from_rgb(0x8a, 0xb4, 0xf8);
        let dark = Palette::dark().with_own_colors(Some(blue), None, None);
        assert_eq!(dark.link, blue, "an accent that reads is left alone");
    }

    /// An accent of one's own derives what a palette file with only that
    /// accent derives, so it reads as the theme would have chosen it; your
    /// own bubbles follow it unless they have a colour of their own.
    #[test]
    fn an_accent_of_ones_own_derives_what_follows_it_as_a_file_would() {
        let accent = Color32::from_rgb(0xe0, 0x5a, 0x2b);
        for (base, name) in [(Palette::dark(), "dark"), (Palette::light(), "light")] {
            let file = format!(r##"{{"base":"{name}","colors":{{"accent":"#e05a2b"}}}}"##);
            let read: Palette = fastframe_theme::parse_palette(&file).unwrap();
            let painted = base.with_own_colors(Some(accent), None, None);
            // A file's link is its accent as it stands; a colour picked by
            // hand is moved toward the text only until links read, so the
            // link is the one thing that may differ.
            assert_eq!(
                painted,
                Palette {
                    chosen_bubbles: ChosenBubbles {
                        incoming: false,
                        outgoing: true,
                    },
                    link: painted.link,
                    ..read
                },
                "{name}"
            );
            for background in [painted.panel, painted.window, painted.chat, painted.surface] {
                assert!(contrast(painted.link, background) >= 4.5, "{name}: link");
            }
            assert_eq!(painted.read, accent);
            assert_eq!(
                painted.accent_hover,
                accent.lerp_to_gamma(base.text, ACCENT_HOVER_MIX)
            );
            assert!(contrast(painted.on_accent, accent) >= 3.0, "{name}");
            assert_ne!(painted.bubble_out, base.bubble_out);
            assert!(contrast(painted.text, painted.bubble_out) >= 4.5, "{name}");

            let own = Color32::from_rgb(0x20, 0x60, 0x40);
            let both = base.with_own_colors(Some(accent), Some(own), None);
            assert_eq!(both.bubble_out, own, "a bubble colour of its own stays");
            assert_eq!(both.bubble_in, base.bubble_in);
        }
        for (name, palette) in every_palette() {
            assert_eq!(palette.with_own_colors(None, None, None), palette, "{name}");
        }
    }

    /// The text on a bubble of the reader's own colour is the palette's while
    /// it reads at 4.5:1, else white or near-black, whichever reads better;
    /// what sits beside it follows it as far as it can.
    #[test]
    fn text_reads_on_bubbles_of_ones_own_colour() {
        let fills = [
            Color32::from_rgb(0xfe, 0xf9, 0xc3),
            Color32::WHITE,
            Color32::from_rgb(0x77, 0x77, 0x77),
            Color32::from_rgb(0x1f, 0x6f, 0xeb),
            Color32::from_rgb(0x00, 0x5c, 0x4b),
            Color32::from_rgb(0xf8, 0x71, 0x71),
            Color32::from_rgb(0x12, 0x12, 0x12),
        ];
        let best = |fill: Color32| contrast(Color32::WHITE, fill).max(contrast(INK, fill));
        for (name, palette) in every_palette() {
            for fill in fills {
                for own in [false, true] {
                    let painted = if own {
                        palette.with_own_colors(None, Some(fill), None)
                    } else {
                        palette.with_own_colors(None, None, Some(fill))
                    };
                    let inside = painted.on_bubble(own);
                    let at = |color: Color32| contrast(color, fill);
                    let case = format!("{name}, {fill:?}, own {own}");
                    if at(palette.text) >= 4.5 {
                        assert_eq!(inside.text, palette.text, "{case}");
                    } else {
                        assert!((at(inside.text) - best(fill)).abs() < 0.01, "{case}");
                    }
                    let reach = |target: f32| target.min(at(inside.text)) - 0.01;
                    for (what, color) in [
                        ("secondary", inside.secondary),
                        ("dim", inside.dim),
                        ("link", inside.link),
                    ] {
                        assert!(at(color) >= reach(4.5), "{case}: {what}");
                    }
                    assert!(at(inside.read) >= reach(3.0), "{case}: read ticks");
                    if best(fill) >= 7.0 {
                        assert!(at(inside.text) >= 4.5, "{case}");
                    }
                }
            }
        }
    }

    /// The palettes keep what they draw on their own bubbles: the text and
    /// the links that read on them are left as they are.
    #[test]
    fn palettes_keep_the_text_and_links_on_their_own_bubbles() {
        for (name, palette) in every_palette() {
            for own in [false, true] {
                if own && palette.white_on_own_bubbles() {
                    continue;
                }
                let inside = palette.on_bubble(own);
                assert_eq!(inside.text, palette.text, "{name}, own {own}");
                assert_eq!(inside.link, palette.link, "{name}, own {own}: link");
            }
        }
    }

    /// A colour of one's own over Messages' blue replaces it, flat and with
    /// readable text rather than Apple's white; others' bubbles leave the blue
    /// alone.
    #[test]
    fn a_colour_of_ones_own_replaces_messages_blue() {
        let yellow = Color32::from_rgb(0xfe, 0xf9, 0xc3);
        for palette in [Palette::messages(), Palette::messages_light()] {
            assert!(palette.white_on_own_bubbles());
            let theirs = palette.with_own_colors(None, None, Some(yellow));
            assert!(theirs.white_on_own_bubbles());
            assert!(theirs.bubble_out_gradient().is_some());

            let ours = palette.with_own_colors(None, Some(yellow), None);
            assert_eq!(ours.bubbles, BubbleStyle::Messages, "the shape stays");
            assert!(!ours.white_on_own_bubbles());
            assert_eq!(ours.bubble_out_gradient(), None);
            let inside = ours.on_bubble(true);
            assert!(contrast(inside.text, yellow) >= 4.5);
            assert_eq!(inside.accent, ours.accent);
        }
    }

    #[test]
    fn hsl_hits_the_primaries() {
        assert_eq!(hsl(0.0, 1.0, 0.5), Color32::from_rgb(255, 0, 0));
        assert_eq!(hsl(120.0, 1.0, 0.5), Color32::from_rgb(0, 255, 0));
        assert_eq!(hsl(240.0, 1.0, 0.5), Color32::from_rgb(0, 0, 255));
    }

    fn prisma_theme() -> CustomTheme {
        presets()
            .find(|theme| theme.filename == PRISMA)
            .expect("Prisma ships")
    }

    /// Prisma's file names every colour the editor offers, each as its own
    /// value, on the dark base, and nothing a palette file cannot hold.
    #[test]
    fn prisma_names_every_colour_the_editor_offers() {
        let file: serde_json::Value = serde_json::from_str(OWN_PALETTES[0].1).unwrap();
        assert_eq!(file["base"], "dark");
        let colors = file["colors"].as_object().unwrap();
        let named: std::collections::BTreeSet<&str> = colors.keys().map(String::as_str).collect();
        let offered: std::collections::BTreeSet<&str> = crate::theme_editor::COLORS
            .iter()
            .map(|color| color.name)
            .collect();
        assert_eq!(named, offered);
        assert_eq!(file.as_object().unwrap().len(), 2, "only base and colors");
        let palette = prisma_theme().palette;
        assert!(palette.dark);
        assert_eq!(palette.window, Color32::BLACK);
        assert_eq!(palette.accent, Color32::from_rgb(0xf5, 0xf5, 0xf7));
        assert_eq!(palette.on_accent, Color32::from_rgb(0x09, 0x09, 0x0b));
        assert_eq!(palette.bubble_out, Color32::from_rgb(0x29, 0x28, 0x3e));
    }

    /// The shared palettes all stay, with Prisma once among them, in the
    /// catalogue's filename order.
    #[test]
    fn prisma_joins_the_shared_palettes_in_filename_order() {
        let names: Vec<String> = presets().map(|theme| theme.filename).collect();
        assert_eq!(
            names.len(),
            fastframe_theme::presets::FILES.len() + OWN_PALETTES.len()
        );
        for (shared, _) in fastframe_theme::presets::FILES {
            assert!(names.iter().any(|name| name == shared), "{shared}");
        }
        assert_eq!(names.iter().filter(|name| *name == PRISMA).count(), 1);
        assert!(names.windows(2).all(|pair| pair[0] < pair[1]), "{names:?}");
    }

    /// Only Prisma's own colours bring its artwork: no other palette, and no
    /// copy of Prisma with a colour changed. Quick colours over it keep it.
    #[test]
    fn only_prismas_colours_bring_its_artwork() {
        let prisma = prisma_theme().palette;
        assert_eq!(prisma.signature, Signature::Plain, "never from the file");
        assert_eq!(prisma.with_signature().signature, Signature::Prisma);
        for (name, palette) in every_palette() {
            let expected = if name == PRISMA {
                Signature::Prisma
            } else {
                Signature::Plain
            };
            assert_eq!(palette.with_signature().signature, expected, "{name}");
        }
        let mut edited = prisma;
        edited.surface = Color32::from_rgb(0x18, 0x18, 0x1b);
        assert_eq!(edited.with_signature().signature, Signature::Plain);
        let painted = prisma.with_signature().with_own_colors(
            Some(Color32::from_rgb(0x7c, 0x8c, 0xff)),
            None,
            None,
        );
        assert_eq!(painted.signature, Signature::Prisma);
    }

    /// Prisma's near-white accent is the one pale accent MultiZap ships:
    /// marks on it and words on its danger colour turn dark and read, and
    /// every other palette keeps its white ones.
    #[test]
    fn marks_on_a_pale_accent_turn_dark_and_read() {
        for (name, palette) in every_palette() {
            assert_eq!(palette.pale_accent(), name == PRISMA, "{name}");
            if palette.pale_accent() {
                let mark = palette.mark_on_accent();
                assert_eq!(mark, palette.on_accent);
                assert!(contrast(mark, palette.accent) >= 4.5, "{name}");
                let ink = palette.on_danger();
                assert!(contrast(ink, palette.danger) >= 4.5, "{name}");
            } else {
                assert_eq!(palette.mark_on_accent(), Color32::WHITE, "{name}");
                assert_eq!(palette.on_danger(), Color32::WHITE, "{name}");
            }
        }
    }

    /// Selected text, drawn in Prisma's accent over its wash, reads at 4.5:1
    /// on everything it can be selected over.
    #[test]
    fn selected_text_reads_in_prisma() {
        let palette = prisma_theme().palette;
        let ctx = egui::Context::default();
        apply(&ctx, &palette);
        let selection = ctx.global_style().visuals.selection;
        assert_eq!(selection.stroke.color, palette.accent);
        let wash = selection.bg_fill;
        for background in [
            palette.bubble_out,
            palette.bubble_in,
            palette.surface,
            palette.panel,
            palette.overlay,
            palette.chat,
        ] {
            // The wash is premultiplied: it lays its own colour over what
            // shows through the rest.
            let keep = 1.0 - f32::from(wash.a()) / 255.0;
            let over =
                |under: u8, own: u8| (f32::from(under) * keep + f32::from(own)).round() as u8;
            let behind = Color32::from_rgb(
                over(background.r(), wash.r()),
                over(background.g(), wash.g()),
                over(background.b(), wash.b()),
            );
            let ratio = contrast(selection.stroke.color, behind);
            assert!(ratio >= 4.5, "{background:?}: {ratio:.2}");
        }
    }

    /// Prisma goes into the themes folder as an ordinary file the first time,
    /// and one the person deletes is not written again.
    #[test]
    fn prisma_is_installed_once_and_stays_deleted() {
        let root = tempfile::tempdir().unwrap();
        let themes = root.path().join("themes");
        install_own_palettes(&themes).unwrap();
        let file = themes.join(PRISMA);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), OWN_PALETTES[0].1);
        let record = std::fs::read_to_string(themes.join(OWN_INSTALLED)).unwrap();
        assert_eq!(record, format!("{PRISMA}\n"));
        std::fs::remove_file(&file).unwrap();
        install_own_palettes(&themes).unwrap();
        assert!(!file.exists(), "a deleted palette stays deleted");
        let leftovers: Vec<_> = std::fs::read_dir(&themes)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    /// A Prisma.json of the person's own is never overwritten: one painting
    /// other colours gets MultiZap's beside it, and a copy of MultiZap's,
    /// however it is written, is taken as it.
    #[test]
    fn a_persons_own_prisma_is_never_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let themes = root.path().join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let theirs = r##"{"base":"dark","colors":{"accent":"#ff8800"}}"##;
        std::fs::write(themes.join(PRISMA), theirs).unwrap();
        install_own_palettes(&themes).unwrap();
        assert_eq!(
            std::fs::read_to_string(themes.join(PRISMA)).unwrap(),
            theirs
        );
        let beside = themes.join("Prisma (MultiZap).json");
        assert_eq!(std::fs::read_to_string(&beside).unwrap(), OWN_PALETTES[0].1);

        let root = tempfile::tempdir().unwrap();
        let themes = root.path().join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        // The same colours as the editor writes them: other order and case.
        let copy = crate::theme_editor::Draft::from_palette(
            &prisma_theme().palette,
            "Prisma".into(),
            None,
        )
        .to_json();
        assert_ne!(copy, OWN_PALETTES[0].1);
        std::fs::write(themes.join(PRISMA), &copy).unwrap();
        install_own_palettes(&themes).unwrap();
        assert_eq!(std::fs::read_to_string(themes.join(PRISMA)).unwrap(), copy);
        assert!(!themes.join("Prisma (MultiZap).json").exists());
    }

    /// Files of the person's are left as they are, even ones named as a
    /// temporary file of a palette might once have been, and with both
    /// Prisma's names taken the palette counts as offered all the same.
    #[test]
    fn the_install_touches_no_file_of_the_persons() {
        let root = tempfile::tempdir().unwrap();
        let themes = root.path().join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let files = [
            (PRISMA, r##"{"base":"dark","colors":{"accent":"#ff8800"}}"##),
            ("Prisma (MultiZap).json", "mine too"),
            (".Prisma.json.tmp", "a copy of mine"),
            (".Prisma (MultiZap).json.tmp", "another"),
        ];
        for (name, text) in files {
            std::fs::write(themes.join(name), text).unwrap();
        }
        install_own_palettes(&themes).unwrap();
        for (name, text) in files {
            assert_eq!(std::fs::read_to_string(themes.join(name)).unwrap(), text);
        }
        let record = std::fs::read_to_string(themes.join(OWN_INSTALLED)).unwrap();
        assert_eq!(record, format!("{PRISMA}\n"));
        let names: Vec<_> = std::fs::read_dir(&themes)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), files.len() + 1, "{names:?}");
    }

    /// A record that cannot be read may list palettes the person deleted
    /// since: nothing is written then, and nothing is left behind.
    #[test]
    fn an_unreadable_record_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let themes = root.path().join("themes");
        std::fs::create_dir_all(themes.join(OWN_INSTALLED)).unwrap();
        assert!(install_own_palettes(&themes).is_err());
        let names: Vec<_> = std::fs::read_dir(&themes)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, [OWN_INSTALLED]);
    }

    /// A link already called Prisma.json is the person's: nothing is written
    /// through it.
    #[cfg(unix)]
    #[test]
    fn nothing_is_written_through_a_link() {
        let root = tempfile::tempdir().unwrap();
        let themes = root.path().join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let elsewhere = root.path().join("elsewhere.json");
        std::os::unix::fs::symlink(&elsewhere, themes.join(PRISMA)).unwrap();
        install_own_palettes(&themes).unwrap();
        assert!(!elsewhere.exists());
        assert!(themes.join("Prisma (MultiZap).json").exists());
    }
}
