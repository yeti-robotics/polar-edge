# Flash Freeze design: Guidebook

Source of truth for the UI. Built from the 3506 YETI Robotics Branding
Guidelines (Figma `qLARwNU6KgssxnQBBEyqa2`, pages Logo Specifics, Colors,
YETI Blue, Social Media Posts, Space Grotesk, Title Page). Where this file and
SPEC.md section 12 differ, this file wins (Taran chose the Guidebook direction
on 2026-12-04, replacing the dark navy and chamfer look).

## Direction

- **Product.** Flash Freeze moves robot logs off the roboRIO or Systemcore into
  the team's workspace and finds any of them fast, for YETI's drive team,
  programmers, and mentors.
- **Character.** Bold, friendly, matter-of-fact.
- **World.** The team's own printed branding guide: white pages, black Extra
  Bold caps titles with a YETI Blue bar and rule, and stepped seven-tone blue
  swatches, laid out as matte sheets on a desk. A binder on the pit table.
- **Moments.** (1) The upload row: progress is the seven-step YETI Blue swatch
  strip, and when the workspace copy passes verification the strip fills left to right,
  deepest to lightest (the freeze). (2) The mascot, large, on the first-run
  screens and in empty states, the way the guide's title page uses the logo.
- **Signature.** The seven-step swatch strip (Dark Prussian Blue to Light Ice
  Blue). It appears only where something is moving or measured: upload
  progress, pull progress, and the first-run step counter.

## Color and layering

**No borders, outlines, or boxes.** Hierarchy comes from borderless tonal
layering (matte sheets on a desk, panels on sheets), generous padding and
whitespace, the type scale, and alignment. The only line is a 1 px divider at
6% (`rgba(0,0,0,0.06)`, or white at 6% in dark), used only where scanning needs
it: table rows, fact lists, and the finished-uploads list. Keyboard focus rings
stay, because they are a state, not a box.

| Token | Light | Dark | Use |
|---|---|---|---|
| `--paper` | `#eef0f3` | `#0e0f11` | the desk: app background, status strip |
| `--card` | `#ffffff` | `#18191c` | sheets: rail, table, drawer, cards |
| `--card-2` | `#f6f7f9` | `#1f2124` | panels on sheets, table header band, finished uploads |
| `--fill` / `--fill-hover` | 5% / 9% ink | 6% / 10% white | fields, tonal buttons, segmented track |
| `--hairline` | 6% black | 6% white | the only divider |
| `--ink` | `#111111` | `#f5f6f7` | primary text |
| `--ink-2` | `#4b5259` | `#b9bec4` | secondary text |
| `--ink-3` | `#61676e` | `#8f959c` | muted text and placeholders (4.5:1 everywhere) |
| `--accent` | `#54b6e5` YETI Blue | `#54b6e5` | header bar and rule, primary fill, selection marker |
| `--accent-ink` | `#146290` Ocean Blue | `#54b6e5` | accent text at body size, links |
| `--accent-display` | `#177ab2` Cerulean | `#54b6e5` | the accent word in large headlines |
| `--selected` | `#e3f1f9` | `#1c2b35` | the selected row |
| `--toast-bg` | `#111111` | `#f5f6f7` | toasts are solid inverse chips |

The seven guideline blues (`--b1` to `--b7`: `#164664 #145378 #146290 #177ab2
#2599d2 #54b6e5 #8accef`) appear together only in the swatch strip. States are
shown with markers plus words, never color alone. The campaign reds and greens
are not used.

## Type

- **Libre Franklin.** Page titles 30 px Extra Bold (800), all caps, tracking
  -0.01em (the guide's header). Poster headlines 34 px 800 caps. Section titles
  17 px Bold (700). Body 14 px Medium (500). Labels 12 px SemiBold (600),
  sentence case. Buttons 14 px Bold (700).
- **Space Grotesk.** Numbers, sizes, times, counts: tabular figures.
- **Space Mono.** Filenames, checksums, addresses, paths.
- All bundled locally. No Moonhouse.

## Shape and space

- 4 px grid. Page padding 32, card padding 20 to 24, rail 16.
- Radii: controls 10, cards 14, tags 6, the drawer 16 (nested radius = outer
  minus padding, never under 4). No chamfers.
- Cards: `--card` on `--paper`, 32 px padding, no outline and no shadow.
  Panels inside cards: `--card-2`, 24 px padding.
- Rows: 40 px in the log table, 72 px for active uploads, 60 px for finished ones.

## Components

- **Header (guide motif).** 5 px YETI Blue bar, caps title, meta in Space
  Grotesk, actions right; a 5 px rounded YETI Blue rule underneath.
- **Primary button.** YETI Blue fill, ink label, radius 10, trailing arrow in
  its own white rounded chip (the guide's arrow button). No outline.
- **Secondary button.** `--fill` tone. **Quiet button:** transparent, `--fill`
  on hover.
- **Fields.** Matte `--fill` wells, 40 px tall, custom select chevron.
- **Segmented control.** A `--fill` pill track; the chosen side is solid ink.
- **Swatch strip.** Seven equal rounded segments, 8 px tall, 3 px gaps. Empty
  segments are `--hairline`; filled ones take `--b1` to `--b7` in order.
- **Logo.** The supplied lockup (`assets/brand/yeti-logo.png`) is used as-is,
  scaled only. On dark backgrounds it sits on a white rounded plate, because
  the file has no white version and the logo must never be recolored. Clear
  space around it equals the height of the Y.
- **Mascot.** `assets/brand/yeti-mascot.png`, as-is, 120 to 200 px, only on
  first run and empty states.
- **Title page circles.** Overlapping translucent YETI Blue circles (no
  outlines), from the guide's title page; first run only.

## Motion

- Easing `cubic-bezier(0.22, 0.9, 0.24, 1)` for everything; 150 ms feedback,
  220 ms enter, 40 ms stagger in the freeze.
- Only transform, opacity, and clip-path. Hover is a color or fill change.
- The freeze: segments fill one after another (7 by 40 ms), then the label
  changes to "Workspace copy verified." With reduced motion, the strip fills
  at once.

## Do and don't

- Do keep chrome quiet: one YETI Blue element per region.
- Do write copy short and specific, in the team's voice.
- Don't draw borders, outlines, or boxes, and never black lines. Use tone,
  space, and type instead.
- Don't tint surfaces blue, add glows, gradients, or shadows on cards.
- Don't use uppercase anywhere but page titles and poster headlines.
- Don't redraw, recolor, or stretch the logo or mascot.
- Don't put YETI Blue text on light backgrounds.
