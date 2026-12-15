# Flash Freeze landing: Guidebook, at web scale

The app's `apps/flash-freeze/DESIGN.md` is binding here: tokens, Libre Franklin
caps titles with the 5 px YETI Blue bar, borderless tonal layers, one YETI Blue
element per region, the logo used as-is (white plate on dark), no em dashes.
This file only records what the landing page adds.

## Purpose

Public homepage, privacy policy, and terms for Google OAuth verification.
Flash Freeze is open source for any FRC team, so copy speaks to "your team",
not to YETI members.

## Additions

- **Type.** Fluid poster 44 to 104 px (`--text-poster`), section titles 30 to 48 px
  (`--text-h2`), body 17 px. Sizes live in `src/styles/tokens.css`.
- **Moments.** (1) The hero uploads sheet: the swatch strip fills as bytes go
  out, then "Stored in Drive. Verified." (2) The mascot, large, in the closing
  card and on the 404.
- **Signature.** The seven-step swatch strip, only where something moves: the
  hero upload and the How it works step counter.
- **Title page circles.** Three translucent YETI Blue circles behind the hero
  sheet, drifting at different speeds with scroll (CSS scroll timeline; static
  where unsupported).
- **Theme.** Follows `prefers-color-scheme`; no toggle.

## Motion

- Easing `cubic-bezier(0.22, 0.9, 0.24, 1)` everywhere. Feedback 150 ms, reveals
  640 ms, title wipes 900 ms, swatch stagger 40 ms.
- Hero lines rise once on load, 70 ms apart. Section titles wipe in left to
  right with `clip-path`; blocks rise 16 px once. Nothing loops or pulses.
- Only transform, opacity, and clip-path. Reduced motion shows everything at once.

## Don't

- Don't add analytics, cookies, or third-party scripts: the privacy policy says
  the site has none.
- Don't change the policies' claims without checking the app's code
  (`src-tauri/src/drive/auth.rs` scopes, keychain storage, no telemetry).
