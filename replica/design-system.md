# Kilat macOS Design System (Apple HIG Native)

## 1. Visual Direction
Kilat feels like a first-party macOS productivity & messaging app (Messages + Mail + Raycast minimalism):
- **Zero Electron chrome:** Native `NavigationSplitView`, translucent `.ultraThinMaterial` sidebar, hairline 1px dividers, system `SF Pro` typography, and `SF Symbols`.
- **Automatic Light & Dark Mode:** Driven by semantic macOS system surfaces (`windowBackgroundColor`, `controlBackgroundColor`) and WCAG AA-verified accents.

## 2. Color Roles & WCAG Contrast Verification
| Role | Light Mode | Dark Mode | Foreground / Contrast |
| --- | --- | --- | --- |
| **Brand Accent (`kilatAccent`)** | `#0A5CC0` | `#4DA3FF` | White `#FFFFFF` on Light (`6.4:1` AA) / `#081426` on Dark (`8.1:1` AAA) |
| **Outgoing Bubble** | `#0A5CC0` | `#1C64C9` | `#FFFFFF` (`>= 5.8:1` AA) |
| **Incoming Bubble** | `#F2F4F7` | `#25282E` | `Color.primary` (`>= 11.5:1` AAA) |
| **E2EE Verified (`e2eeVerified`)** | `#137333` | `#34C759` | Semantic green (`>= 5.1:1` AA) |
| **Key Changed Warning (`keyWarning`)** | `#B06000` | `#FFB340` | Banner surface + high-contrast text (`>= 5.0:1` AA) |
| **Offline / Error (`statusDanger`)** | `#C5221F` | `#FF6961` | High-contrast alert (`>= 5.2:1` AA) |

## 3. Typography (`SF Pro`) & Spacing Scale
- **App Title / Onboarding:** `.system(size: 22, weight: .semibold)`
- **Header Title:** `.system(size: 14, weight: .semibold)`
- **Message Body:** `.system(size: 13.5, weight: .regular)` (`lineSpacing: 2`, `maxWidth: 540 pt`)
- **Sidebar Row Title:** `.system(size: 13, weight: .medium)`
- **Sidebar Preview / Metadata:** `.system(size: 12, weight: .regular)` (`Color.secondary`, 1 line)
- **Safety Number / Fingerprints:** `.system(size: 12.5, weight: .medium, design: .monospaced)`
- **Spacing Scale:** `4, 8, 12, 16, 20, 24 pt`
- **Corner Radii:** Message bubble `15 pt`, cards/modals `12 pt`, pills/badges `999 pt`

## 4. Keyboard-First Shortcuts
| Shortcut | Action |
| --- | --- |
| `Cmd + K` | Toggle Command Palette & Instant Offline FTS5 Search (`S08`) |
| `Cmd + N` | New 1-on-1 E2EE Chat or OpenMLS Group (`S05`) |
| `Cmd + F` | Focus In-Conversation Search (`S03`) |
| `Cmd + I` | Toggle Contact & E2EE Safety Number Inspector (`S04`) |
| `Cmd + Shift + L` | Lock Application Immediately (`S07` Touch ID / Password) |
| `Cmd + R` | Sync Offline Outbox & Relay Now |
