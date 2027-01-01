---
name: macos-hig-ui
description: >-
  Native macOS SwiftUI design and UX guidelines for Kilat: clean Apple HIG
  layout, translucent vibrancy sidebar, SF Pro typography, SF Symbols, Light/Dark
  mode, keyboard-first shortcuts (Cmd+K, Cmd+F, Cmd+Shift+L), and WCAG contrast.
  Use when designing or building any SwiftUI view or design token for Kilat.
---

# macos-hig-ui

Makes Kilat feel indistinguishable from a first-party Apple macOS app while
staying lightweight and fast.

## Visual & Layout Principles

- **Window & Split View:** Use `NavigationSplitView` with collapsible sidebar
  (`260–320 pt`), translucent material (`.ultraThinMaterial` / sidebar list
  style), and clean hairline dividers — no heavy drop shadows or cluttered chrome.
- **Typography:** System `SF Pro` only (no bundled web fonts). Respect Dynamic
  Type sizing where sensible; keep message line length readable (`maxWidth: 520–620`).
- **Icons:** Use `SF Symbols` consistently (e.g., `lock.fill`, `checkmark.shield`,
  `magnifyingglass`, `paperclip`, `arrow.up.circle.fill`).
- **Color Roles:** Use semantic SwiftUI colors (`Color.primary`, `.secondary`,
  `.accentColor`, window background materials) so Light and Dark Mode look
  native automatically. Verify all custom accents pass WCAG AA contrast (`>= 4.5:1`).
- **Message Bubbles:** Clean subtle radius (`14–16 pt`), generous padding
  (`8–10 pt` vertical, `12–14 pt` horizontal), subtle tint for outgoing messages
  and neutral surface for incoming, clear status indicators (`queued`, `sent`,
  `delivered`, `read`).

## Performance & Keyboard UX

- Use `LazyVStack` / virtualized lists for chat timelines so 10k+ messages scroll
  at 60–120 fps.
- Support standard macOS shortcuts:
  - `Cmd + K`: Command Palette / Quick Switcher
  - `Cmd + F`: Search in active conversation (FTS5)
  - `Cmd + N`: New chat
  - `Cmd + Shift + L`: Lock app immediately
  - `Cmd + I`: Toggle contact & E2EE info inspector
- Always design all states: **empty**, **loading**, **filled**, **offline**,
  **key-changed warning**, and **error**.
- Add accessibility labels on icon-only buttons (`lock.fill`, send, attach).
