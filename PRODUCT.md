# Product

## Users and purpose

MultiZap serves people reading and sending WhatsApp messages on Linux, macOS,
and Windows. It is a small native companion client built with Rust and egui.
The conversation is the primary workspace, with chats beside it and a composer
below it.

## Product character

Native, familiar, restrained. Preserve the existing interface, fonts, local
themes, and platform behaviour. WhatsApp Web is the supplied reference for
interactive message anatomy: media, readable text, message metadata, then
separated action rows.

## Design principles

- Keep messages readable and the composer immediately available.
- Use existing shared controls and theme colours consistently.
- Make working actions and unavailable actions distinguishable. Reply buttons
  send immediately, lists open dialogs with grouped choices, and copy-code actions stay local.
  Carousels keep independent cards in a horizontal strip. Poll results disclose
  known voters and vote times, preserving incomplete-history notices.
  Disable only unsupported actions or replies blocked by connection, chat
  permissions, or an in-flight send.
- Preserve selection, copying, emoji, links, and narrow-window usability.
- Validate screenshots with synthetic offline content only.

## Boundaries and accessibility

No browser engine, hosted backend, telemetry, or MultiZap-operated account system.
WhatsApp only: no other networks or protocols (Matrix, Signal, Telegram) and no bridges to them.
No automation: no bots, and no interface for other programs to send, react, mark
read, delete or otherwise act on WhatsApp, and no scheduled, bulk or automatic
replies. The one program interface is `multizap mcp`, a local read-and-draft MCP
server for an AI client the person connects: off by default, local only, behind a
token, and per account and per chat. It reads the local archive and writes a draft
into the message box; nothing it does reaches WhatsApp, and sending stays the
person's own click. The built-in AI, also off by default and allowed per account
and per chat, sends one chat's loaded messages to the language-model provider the
person chose (Anthropic, an OpenAI-compatible endpoint or Google Gemini, with
their own key) only when they ask for a summary, a suggested reply, the open
questions or a translation; it has no tools and sends nothing to WhatsApp.
Several WhatsApp accounts may be linked locally. Current feature limitations
are not permanent exclusions; see the product boundaries in [AGENTS.md](AGENTS.md#product-boundaries).
Avoid decorative dashboards and extra nested cards inside message bubbles.
Retain keyboard operation, zoom, text selection, and light and dark themes.
No additional accessibility certification target is specified by the project.
