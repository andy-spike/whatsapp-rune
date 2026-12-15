# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

Impeccable has no Linux desktop platform; `web` is the closest design language (pointer, keyboard, resizable windows). The product itself is a native Linux desktop app (Wayland/X11), not a website and not iOS or Android. UI is built with Rune and `rune-kit` in Rust; there is no HTML, CSS, or web view.

## Users

Primary user is the developer, using it as a personal daily-driver WhatsApp client on their own Linux desktop (Omarchy/Hyprland). Later it is meant to ship publicly to other Linux desktop users, so personal shortcuts must not become assumptions that break other setups.

## Product Purpose

A WhatsApp client that runs natively on Linux, linked to the user's phone as a companion device. Users read and reply to chats, send media and voice notes, react, edit, forward, star, search history, and manage chats without opening a browser. Success means it replaces WhatsApp Web/Electron for daily use.

## Positioning

Native and lightweight: Rust, no Electron, no web view. Fast startup, low memory, and native desktop behavior are the reason to choose it over WhatsApp Web or Electron wrappers.

## Operating Context

- Runs all day beside other desktop apps, often in a tiling window manager, at window sizes from roughly 760x520 up to full screen.
- Linked from the phone via QR code or phone-number pairing code.
- Desktop integration: system tray (StatusNotifier), native notifications with quick reply, clipboard paste, file drag and drop, XDG data/cache paths.
- Keyboard shortcuts exist (`Ctrl+K` switcher, `Ctrl+F` in-chat search, `Ctrl+,` settings, `Ctrl+Shift+I` info, `Escape` closes topmost overlay).

## Capabilities and Constraints

- Surfaces: linking (QR / phone code), sidebar chat list with filters and search, chat timeline, composer (text, emoji, attachments with staged preview and caption, voice recording), info drawer, settings, quick switcher, context menus, toasts.
- Message features: replies, edits, revokes, reactions, stars, forwarded indicator, read receipts, typing presence, media and voice playback.
- Local storage and search: SQLite with FTS5; the UI thread never touches network or database.
- Light and dark themes exist (`chat-light`, `chat-dark` scenes).
- Headless verification: `--snap`, `--tree`, `--script`, `--scene` render demo scenes without connecting.
- Uses the unofficial `whatsapp-rust` protocol; not affiliated with WhatsApp or Meta.
- Voice notes record as WAV until an Opus encoder is added.

## Brand Commitments

- Name: whatsapp-rune. App icon and tray assets in `assets/`.
- Familiar layout, own identity: keep the patterns WhatsApp users already know (chat list sidebar, message bubbles, delivery ticks, reply/quote previews), but do not clone the official WhatsApp look or imply it is an official Meta product.

## Evidence on Hand

- Demo scenes with fixture data in `src/app` (list with `--list-scenes`).
- App icon: `assets/whatsapp-rune.svg`, `assets/whatsapp-rune-symbolic.svg`.
- No testimonials, user counts, benchmarks, or memory/startup measurements exist yet; do not invent them.

## Product Principles

1. Native first: behave like a well-made Linux desktop app, not a web page in a window.
2. Lightweight is a feature: avoid UI that costs frame time, memory, or startup for decoration.
3. Familiar, not copied: users should know how to use it instantly without it looking like a WhatsApp clone.
4. Never lose or misattribute a message: correctness of what was sent, read, and to whom beats visual flourish.
5. Personal now, public-ready: design for the developer's setup without hard-coding it.

## Accessibility & Inclusion

No product-specific standard confirmed yet. Undecided: keyboard-only coverage target, screen-reader support level, and text scaling requirements.
