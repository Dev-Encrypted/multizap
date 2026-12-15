---
title: Making a theme
description: Write a JSON palette to colour MultiZap your way.
nav_order: 5
---

## Where themes live

A theme is a small JSON file in the `themes` folder beside `settings.json`:

| Platform | Themes folder |
| --- | --- |
| Linux | `~/.config/multizap/themes/` |
| macOS | `~/Library/Application Support/io.github.dev-encrypted.multizap/themes/` |
| Windows | `%APPDATA%\dev-encrypted\multizap\config\themes\` |

The quickest way there is **Settings → Appearance → Open themes folder**,
which creates the folder if needed. Each file shows up in the Theme picker
under its name: `gruvbox.json` becomes **Gruvbox**.

The built-in palettes (Catppuccin, Nord, Rose Pine, and the others in the
picker) are there too, as ordinary files written the first time MultiZap
starts: read them, change them, or start from one. They are yours after that:
MultiZap never rewrites them, and one you delete stays deleted.

## Prisma

**Prisma** is MultiZap's own dark palette among them: black and smoked
graphite, near-white buttons with dark icons, light blue links, and your own
messages in graphite with a breath of violet. While no chat is open, its
welcome stands on a card of smoked glass where pale light passes behind the
logo and parts into blue, cyan, lavender, pink and peach.

Choose it in **Settings → Appearance → Theme**, or as the **Dark theme** of
**Follow system**. **Accent colour**, **Your messages** and **Their
messages** paint over it as over any theme, and choosing another theme and
coming back keeps them.

It is written into the themes folder as `Prisma.json`, an ordinary file like
the others: copy it, change it in the editor, or delete it. A `Prisma.json`
you made yourself before stays as it is, and MultiZap's goes beside it as
`Prisma (MultiZap).json`. The glass card belongs to Prisma's own colours: a
copy with any of them changed is a theme of its own, with the plain welcome.

## Making one in MultiZap

**Settings → Appearance → Customize…** opens the theme editor, starting from
the theme you use now. Change the name, the base (dark or light), or start
again from MultiZap's own palettes or any theme in the picker. Each colour has
a swatch that opens a colour picker and a field for its hex value; colours
MultiZap can work out for you say **Automatic** until you set them, and a
button sets them back. The whole window shows your changes as you make them,
and a preview beside the controls shows a chat, two messages, a button and a
warning in them. A pair of colours that is hard to read (text on a panel, the
colour on a button, a link in a message) is marked, with its contrast and the
least it needs.

To change only the accent or the bubbles, **Accent colour**, **Your messages**
and **Their messages** under **Settings → Appearance** paint them over any
theme without a file, kept apart for light and dark. The editor starts from
what the window shows, those colours included, and saving the theme takes
them into its file.

**Save** writes the theme into the themes folder under its name, as an
ordinary file you can share or change by hand, and selects it. Saving over
another theme of that name asks first. **Copy JSON** copies the file instead,
and **Delete theme…** removes the file the editor started from. Leaving the
editor keeps what you changed for the next time you open it, marked as
unsaved; **Discard** drops it.

## A first theme

Save this as `themes/gruvbox.json`:

```json
{
  "base": "dark",
  "colors": {
    "window": "#282828",
    "panel": "#1d2021",
    "surface": "#32302f",
    "text": "#ebdbb2",
    "accent": "#b8bb26"
  }
}
```

`base` is `dark` (the default) or `light`. Every colour you leave out comes
from that base, so a theme can be as short as one accent colour. Colours are
`#RRGGBB`, or `#RRGGBBAA` with transparency.

## Colours

| Name | What it colours |
| --- | --- |
| `window` | The window's background |
| `panel` | The chat list and Settings |
| `surface` | Fields, cards, and menus |
| `surface_hover` | A surface under the pointer |
| `surface_active` | The selected chat |
| `outline` | Borders and dividers |
| `text` | Main text |
| `secondary` | Less important text, such as previews and times |
| `dim` | Hints and placeholders |
| `accent` | Buttons, selection, and highlights |
| `accent_hover` | An accent control under the pointer |
| `on_accent` | Text and icons on the accent colour |
| `danger` | Destructive actions and errors |
| `warning` | Warnings |
| `overlay` | Dialogs and floating cards |
| `shadow` | Shadows |
| `chat` | The conversation background, and the **Theme** wallpaper |
| `bubble_in` | Messages from others |
| `bubble_out` | Your messages |
| `link` | Links in messages |
| `read` | The ticks of read messages |

## Colours MultiZap works out

A colour a theme leaves out is worked out from the ones it sets, so a short
theme stays consistent:

| Colour | Worked out from |
| --- | --- |
| `accent_hover` | `accent`, a little toward `text` |
| `on_accent` | `window` or `text`, whichever reads better on `accent` |
| `surface_hover` and `surface_active` | `surface`, a little and a little more toward `text` |
| `outline` | `panel`, a little toward `text` |
| `secondary` and `dim` | `text`, toward `panel`, kept at 4.5:1 or more on `panel`, `window` and `surface` |
| `chat` | `window` |
| `bubble_in` | `surface`, a touch toward `text` |
| `bubble_out` | `surface` tinted with `accent`, keeping `text` readable on it |
| `link` and `read` | `accent` |
| `overlay` | `panel` |

A colour is only worked out when the theme does not set it and sets what it
comes from; the rest come from the base. That is why Spotifast palettes,
which set the sixteen interface colours, work as they are, and why a theme
can be a single accent colour.

## A theme for light mode and one for dark

With **Theme** set to **Follow system**, two more rows appear: **Light
theme** and **Dark theme**. Each offers MultiZap's own palette and the themes
built on that base, so MultiZap switches between your two as the system
changes between light and dark. Choosing another theme in **Theme** keeps the
pair for when you come back to **Follow system**. On Omarchy, Follow system
uses the desktop's colours instead, and the two rows are not shown.

## Trying it out

On Linux, MultiZap notices a new or changed file by itself. On macOS and
Windows, run `multizap reload-themes` after saving; it refreshes the list and
the selected theme without restarting, and never opens a stopped app.

A file with a mistake is skipped, and its reason is in the log. MultiZap keeps
the last palette that worked, so a broken or deleted file never resets your
appearance.

On Omarchy, **Follow system** already uses your current Omarchy colours, and
MultiZap follows each theme change as it happens.
Elsewhere on Linux it takes the light or dark preference your desktop
publishes through its settings portal (GNOME, KDE, and Flatpak), and
switches as soon as you change it.
