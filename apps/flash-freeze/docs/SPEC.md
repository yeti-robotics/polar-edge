# Flash Freeze: Product Spec

Status: v1, 2026-12-04
Owner: Taran
Team: YETI Robotics (FRC Team 3506)
Supersedes: `claude/tidelogs-build-spec.md` and the TideLogs half of `claude/yeti-tooling-build-spec.md`. TideSim is not affected. Those two docs are left as they were.
Built from: ideas in the Permafrost repo (https://github.com/taran-duba/permafrost). New repo, not a fork.
Brand source: 3506 YETI Robotics Branding Guidelines (Figma, file key `qLARwNU6KgssxnQBBEyqa2`)

---

## 1. What changed (decisions from 2026-12-03 and 2026-12-04)

These override anything in the older TideLogs docs.

1. **Storage is Google Drive, not R2.** Drew asked to drop Cloudflare storage for Drive. YETI's Drive is Google Workspace, so logs live in a Workspace shared drive.
2. **TideLogs is replaced by Flash Freeze.** It is a desktop app in the style of Permafrost, built in Rust, not a Cloudflare Worker web app.
3. **Not a fork.** Flash Freeze is a new repo. Useful Permafrost folders get copied in and trimmed. Nothing SolidWorks-specific comes along.
4. **Every person signs in with their own Google account** (same model as Permafrost). There is no server, no Worker, no D1, no Better Auth, no Discord gate. Access to logs is controlled by membership in the shared drive.
5. **Pulling logs off the roboRIO over the network is in v1.** Logs then upload to Drive over wifi or any internet connection, through a queue that survives restarts and dropped connections.
6. **YETI branded UI**, following the Figma branding guidelines.
7. **The product name is Flash Freeze.**
8. **Both control systems are in v1.** A toggle switches between roboRIO (2026 and earlier robots) and Systemcore (the 2027 control system), because logs are stored differently on each.
9. **Builds for Windows, Apple Silicon Mac, and Intel Mac.** The programmers use both kinds of Mac.
10. **The Google Drive integration is tested.** Taran tested the Permafrost Drive integration against real Google Drive on 2026-12-04 and it works.

Things dropped as a result: Cloudflare, R2, Effect, Better Auth, the Polar Edge monorepo placement, and the Discord membership check. Drew approved the earlier plan on those terms, so he should hear about this change directly. See open questions.

---

## 2. Pitch

Flash Freeze gets robot logs off the robot (roboRIO or Systemcore) and into the team's shared Drive with one click, then makes every log on the team easy to find, share, and open in AdvantageScope.

Who uses it:
- **Drive team and pit crew**: plug in after a match, pull the new logs, done.
- **Programmers and controls**: find any log by event, match, date, or tag, and open it fast.
- **Mentors**: browse the same catalog and copy a link to a log.

---

## 3. Goals and non-goals

### Goals
- Pull `.wpilog` files from the roboRIO or Systemcore over ethernet or USB without taking the flash drive out of the robot.
- Upload to a Workspace shared drive reliably, even on slow or flaky event wifi.
- Browse, search, and filter every log instantly, with no waiting on the network.
- Download a log and open it in AdvantageScope in a couple of clicks.
- Look and feel like YETI made it.

### Non-goals for v1
- No in-app graphing or log parsing. AdvantageScope does that.
- No web app, no browser version.
- No Linux build. Windows is the main target (Driver Station laptops). macOS is also required, on both Apple Silicon and Intel, because the programmers use both kinds of Mac.
- No wireless pulling from the robot while it is on the competition field. The field radio firewall blocks it (see section 7).
- No telemetry, analytics, or accounts outside Google sign-in.
- No multi-team support.
- No deep links (`flashfreeze://`). Possible v1.1.

---

## 4. How it works, end to end

1. First run: sign in with Google, pick the team's shared drive folder, confirm team number 3506, and choose the control system (roboRIO or Systemcore).
2. Plug a laptop into the robot (ethernet or USB). Flash Freeze notices the robot and shows "3 new logs on the robot."
3. **Pull**: the app copies new `.wpilog` files from the robot to a local staging folder, checking each one.
4. **Upload**: files go to Drive in resumable chunks while the next file is still copying. The queue survives app restarts, crashes, and lost wifi.
5. Everyone else's app picks up the new logs from Drive's change feed and shows them in the catalog within seconds.
6. Anyone opens the catalog, finds a log, clicks Open. The file downloads (verified) and opens in AdvantageScope.

Other ways logs get in: import from a USB stick, watch the Driver Station log folder, or drag and drop files.

---

## 5. Features (v1)

Each feature has a "done when" line. These are the acceptance tests.

### 5.1 Sign in and setup
- Google sign-in with PKCE in the system browser, tokens in the OS keychain.
- Pick a shared drive or folder as the logs root. Only that folder is used.
- Team number field, prefilled with 3506.
- Control system toggle: **roboRIO** or **Systemcore**. It decides the addresses, login, and log folders used when pulling (see section 7).
- Done when: a new user goes from install to seeing the catalog in under two minutes with no config files.

### 5.2 Catalog
- Local SQLite index of every log in the Drive folder, kept fresh from Drive's change feed.
- Table with name, event, match, date, size, uploader, tags, status.
- Filters: event, match type (match or practice), control system, date range, tag, uploader. Free text search over name, tags, and notes.
- Sort by any column. Keyboard friendly.
- Done when: 10,000 indexed logs filter in under 50 ms and the app is usable within 1 second of launch, with the network off.

### 5.3 Pull from robot
- Connect to the robot over SSH/SFTP using the selected control system profile (roboRIO or Systemcore), the team number, or a manual address (see section 7).
- List logs in that profile's log folders, mark which are already pulled or already in Drive, preselect the new ones.
- Skip logs that are still being written, and skip temporary TBD leftovers by default (`FRC_TBD_` on roboRIO, and `WPILIB_TBD_` in the 2027 WPILib source). Toggle in settings.
- Copy to staging with size and checksum checks, then queue for upload.
- Optional, off by default: free up space on the robot after a log is verified in Drive.
- Done when: with a real roboRIO and with a real Systemcore, one click moves every new log from the robot into Drive with correct metadata, and running it again does nothing.

### 5.4 Other sources
- Import from a USB drive or any folder.
- Watch the Driver Station log folder and offer new files. Only offer this on a computer where the Driver Station runs, which today means Windows. The 2027 Driver Station also writes its logs in WPILog format, so check where it saves them and how they are named, and label them `driver_station` so they are never mixed up with robot logs.
- Drag and drop `.wpilog` files onto the window.
- All of them go through the same queue and the same duplicate check.
- Done when: the same file arriving by two routes is stored once.

### 5.5 Upload queue
- Resumable chunked uploads, a few files in parallel (configurable), automatic retry with backoff.
- Persisted job journal: kill the app mid-upload, reopen, and it resumes.
- Pause, resume, cancel, and a bandwidth limit for crowded venue wifi.
- Duplicate check by checksum: a file already in the catalog is skipped.
- After each upload, compare Drive's reported checksum with the local one. Mismatch means retry, never silently accept.
- Done when: killing the app or unplugging wifi during a 70 MB upload never loses or corrupts a log.

### 5.6 Open and download
- Download on demand to a local cache, staged then atomically renamed, checksum verified.
- **Open in AdvantageScope** (uses the file association, or a path set in settings). Reveal in folder.
- Done when: a log opens in AdvantageScope from the catalog in two clicks.

### 5.7 Tags, notes, share, delete
- Edit event, match, tags, and notes for any log you can edit in Drive.
- Auto-fill event and match from the filename when the FMS was connected (see section 8).
- Copy link: copies the Drive link. People in the shared drive can open it.
- Delete: moves to Drive trash, never permanent delete. The button only shows when Drive says the user may trash that file.
- Done when: a tag edited on one PC shows on another PC within one change-feed poll.

### 5.8 Updates and crash safety
- Signed in-app updates from GitHub Releases (same flow as Permafrost).
- Rotating log files and crash reports, same as Permafrost.
- Demo mode with an in-memory fake Drive and fake robots (a roboRIO and a Systemcore), so the app runs with no Google setup.
- Release builds for Windows x64, macOS Apple Silicon, and macOS Intel. Permafrost has no Intel Mac build yet, so CI must add one. One universal Mac installer or two separate Mac installers are both fine, as long as the in-app updater works on both kinds of Mac. The builder checks Tauri's current docs and GitHub's current macOS runners to pick the cleaner route.

---

## 6. Architecture

Stack: Tauri v2, Rust core, React 19 + Vite UI, SQLite (rusqlite, bundled), reqwest with rustls. Same stack as Permafrost on purpose.

Build targets: Windows x64, macOS Apple Silicon, and macOS Intel.

Rule from Permafrost that stays: the Rust core holds the logic and the UI is thin. The UI never waits on the network because it reads the local index.

### Reuse map: what to copy from Permafrost

Copy these into the new repo, rename the identifiers, and trim what Flash Freeze does not need. Permafrost is a read-only reference, so do not edit it.

| Permafrost path | Flash Freeze | Notes |
|---|---|---|
| `src-tauri/src/drive/` (`auth.rs`, `http.rs`, `fake.rs`, `mod.rs`) | Copy and adapt | Keep resumable chunked upload, OAuth, change feed, and the fake Drive. Add: read and write file `appProperties` and `description`, request `capabilities.canTrash`, `md5Checksum`. |
| `src-tauri/src/index/` | Copy and adapt | Swap the CAD file schema for the log schema below. Drop Windows path mapping. |
| `src-tauri/src/sync/crawl.rs` | Copy and adapt | Initial crawl and incremental change feed. |
| `src-tauri/src/sync/push.rs`, `lite/upload.rs`, journal | Study, then write a simpler version | Keep the crash-safe journal idea. No atomic multi-file changesets, no locks. |
| `src-tauri/src/lite/download.rs` | Copy and adapt | Staged, md5-checked, atomic swap download. |
| `src-tauri/src/error.rs`, `app/logging.rs`, `app/config.rs`, `app/demo.rs`, `app/smoke.rs` | Copy and adapt | |
| `tauri.conf.json`, updater wiring, `.github/workflows/release.yml`, `macos.yml`, `windows.yml` | Copy and adapt | Generate a new updater signing key. New bundle identifier. |
| `src/api.ts` pattern, `Toasts.tsx`, `Spinner.tsx` | Reuse the pattern | UI is redesigned from scratch for the brand. |

Do not bring over: `refs.rs`, `sidecar/` (SwRefs and all C#), `rename.rs`, `checkout.rs`, `team.rs` and locks, `sync/restore.rs` and history, `sync/remove.rs`, `names.rs` and Windows name mapping, `rename/`, the `lite` feature flag, and the marketing `website/` (a small site can come later).

### New modules
- `robot/`: robot profiles (roboRIO and Systemcore), discovery, and the SFTP client, behind a `LogSource` trait with a fake for each profile for tests.
- `sources/`: folder import, Driver Station folder watcher, USB import.
- `queue/`: job journal, scheduler, retry, throttle.
- `logmeta.rs`: filename parser and metadata model.
- `wpilog.rs`: streams a `.wpilog` for time per Driver Station mode and the controller serial number.
- `robotmap.rs`: serial number to robot name, stored in Drive as `.flash-freeze/robots.txt` in the logs folder.

### Data model (local SQLite cache of Drive)

Drive is the source of truth. The SQLite file is a rebuildable cache.

- `drive_file_id` (primary key), `name`, `size_bytes`, `md5`, `drive_created_time`, `modified_time`
- `log_time_utc` (parsed from the filename when possible)
- `kind`: `match`, `practice`, or `unknown`
- `event`, `match_label` (for example Q12)
- `tags` (list), `notes`
- `uploader_name`, `uploader_email`
- `can_trash` (from Drive capabilities)
- `controller`: `roborio`, `systemcore`, or `unknown`
- `source`: `robot`, `usb`, `folder`, `driver_station`, `manual`

Local only tables: `jobs` (queue journal), `pulled_ledger` (robot file name, control system, size, mtime, md5, so unchanged files are never copied twice), `settings`.

### Drive layout and metadata
- Logs live under the chosen root in one folder per year, for example `2027/`. The app never moves files after upload, so retagging an event does not touch the folder tree.
- File names are kept as the robot wrote them.
- Short fields (event, match, tags, source, control system) go in the file's `appProperties`. Notes go in the file `description`.
- The builder must check Google's current limits on `appProperties` (count and bytes per property) and on `description` length before choosing. If notes or tags can exceed them, fall back to a small JSON record per log inside a hidden `.flashfreeze/` folder at the root, as Permafrost does with `.permafrost/`.

---

## 7. Robot connection and control system profiles

Everything here comes from the WPILib docs and needs a real-robot test before anyone trusts it. The builder should verify details against current WPILib docs and AdvantageScope's own download code, not from memory. The Systemcore details come from 2027 docs and the alpha and beta testing repo, so they may still change before kickoff.

A **control system toggle** (roboRIO or Systemcore) selects a profile. Each profile holds its own addresses, login, log folders, and file naming, because logs are stored differently on each. The choice is saved in settings and shown in the Robot view. If connecting fails, the app may offer to try the other profile.

| | roboRIO (2026 and earlier) | Systemcore (2027) |
|---|---|---|
| Download method | SSH/SFTP, as WPILib's own downloader does | SSH/SFTP, as WPILib's DataLogTool does |
| Log folders | `/home/lvuser/logs`, or `/u/logs` when a USB stick is in the roboRIO | `/home/systemcore/logs`, or a folder named `logs` on an attached USB drive (check the exact USB mount path) |
| Login | whatever WPILib's downloader uses (verify) | `systemcore` for both username and password, per the WPILib 2027 docs |
| Addresses to try | `roboRIO-3506-FRC.local`, then the static address for team 3506, then the roboRIO USB address | `robot.local` first (confirmed by Taran), then the built-in Wi-Fi access point address `172.30.0.1`, then the USB address, which differs by computer: `172.28.0.1` on Windows and `172.29.0.1` on Linux and Mac (verify) |
| Temporary files | `FRC_TBD_*.wpilog` | `WPILIB_TBD_*.wpilog` in the 2027 WPILib source (verify) |
| Final file name | `FRC_yyyyMMdd_HHmmss[_event_match].wpilog` | probably the same pattern with a `WPILIB_` prefix (verify on a real log) |

Rules for both profiles:
- The user can always type an address by hand, and every value in the table is a default that the settings screen can override. The app picks the Systemcore USB address by operating system, which matters because the programmers use Macs.
- Never store robot credentials in the repo. Default logins from the WPILib docs may be prefilled in settings.
- Use a pure-Rust SSH/SFTP crate (for example `russh` with `russh-sftp`) so Windows builds do not need OpenSSL or libssh2. Check that the crate is maintained before committing to it.
- **Field limitation:** the downloader cannot connect wirelessly when the radio firewall is on, which is the case on the competition field. This is documented for the roboRIO downloader, so check whether Systemcore behaves the same. Pulling is for ethernet or USB tethering in the pits, or the Systemcore's own Wi-Fi access point in the shop. The app should say this plainly when it cannot connect, not show a generic error.
- Skip a file if it changed in the last few seconds (still being written). Skip temporary TBD files by default.
- Never delete anything on the robot unless the user turned that setting on, and only after Drive's checksum matches the local file.
- Test both profiles against a fake `LogSource` in CI. Real-robot testing is manual (see section 11).

---

## 8. Log filenames

When the Driver Station connects, the robot renames its log to `FRC_yyyyMMdd_HHmmss.wpilog` with a UTC timestamp. If the FMS is connected and provides a match number, the name becomes `FRC_yyyyMMdd_HHmmss_{event}_{match}.wpilog`.

Flash Freeze parses the name:
- Timestamp gives `log_time_utc`.
- An event and match part gives `kind = match`, plus `event` and `match_label`.
- No event or match part gives `kind = practice`.
- Anything that does not fit gives `kind = unknown` and the user can fill it in by hand.
- The control system is set from the profile used for the pull. For files that arrive by other routes, the prefix is only a hint (`FRC_` for roboRIO, `WPILIB_` for Systemcore) and the user can edit it.

The pattern above uses the `FRC_` prefix, which is the roboRIO era naming. The 2027 WPILib source uses a `WPILIB_` prefix for its temporary TBD files, so Systemcore logs probably use `WPILIB_` for final names too. The parser accepts both prefixes, and the builder checks a real Systemcore log to confirm the final pattern.

The parser must be forgiving (events can contain letters and numbers) and have tests built from real filenames for both control systems. The user can always edit the result.

---

## 9. Performance targets

Speed is a headline feature, so these are tested, not hoped for.

| Thing | Target |
|---|---|
| Launch to usable catalog (index already built) | under 1 s |
| Filter or search over 10,000 logs | under 50 ms |
| UI thread blocked by network or disk | never |
| Pull speed from the robot | limited by the cable, not the app |
| Upload speed | saturates the connection, with the next file copying while the current one uploads |
| Memory while moving a 70 MB log | flat, streamed in chunks, never the whole file in memory |

The builder should add a small benchmark (a script or Rust bench) and report the real numbers on a synthetic 10,000 row index and a 70 MB file against the fake Drive.

---

## 10. Security and privacy

- OAuth with PKCE. Tokens in the OS keychain. Never log tokens or file contents.
- The Google OAuth client id and secret are compiled in from CI secrets, or read from a gitignored `google-oauth.json` locally, exactly as Permafrost does. A desktop client secret is not truly secret, and PKCE covers it.
- Drive scope: Permafrost uses the full `drive` scope because it must see files other people uploaded. Flash Freeze needs the same for the same reason. The narrower `drive.file` scope only covers files the app created or opened for that user, so it will not show teammates' logs.
- Only the chosen logs folder is read or written.
- Delete means Drive trash, which can be undone.
- No telemetry. Crash reports stay on the user's computer unless they choose to send them.
- Logs can contain robot and strategy data. The shared drive's membership is the access control, so it should be set to team members only.

---

## 11. Testing

- Unit tests: filename parser, index queries, queue journal and resume, retry and backoff, duplicate detection, change feed handling, Drive error handling.
- Integration tests against the fake Drive and fake roboRIO: pull, upload, kill mid-upload, resume, duplicate arrival from two sources, tag edits syncing between two app instances.
- Smoke test in CI that launches the built app headless in demo mode, as Permafrost does.
- Manual test plan in `docs/TESTING.md`, to fill in with results:
  1. Real Google Workspace shared drive with two PCs signed in as different people.
  2. A real roboRIO, and a real Systemcore if one is available, over ethernet and over USB, with logs on internal storage and on a USB stick. Check each profile's log folders, login, addresses, and file names.
  3. A real 50 to 70 MB log uploaded on throttled and on interrupted wifi.
  4. A school or Workspace account (not a personal one) signing in, to confirm OAuth is allowed.
  5. AdvantageScope opening a downloaded log.
  6. The installer and the in-app update working on Windows, an Apple Silicon Mac, and an Intel Mac.

Status note: Taran tested the Permafrost Google Drive integration against real Drive on 2026-12-04 and it works. The new calls Flash Freeze adds (file `appProperties`, `description`, `capabilities.canTrash`, and checksum checks) still need their own check against real Drive, so test those early.

---

## 12. Brand and UI spec

Source: the 3506 YETI Robotics Branding Guidelines in Figma. This section is pinned: where it conflicts with a designer's taste, it wins.

> Update 2026-12-04: Taran chose a full redesign in the Guidebook direction (white pages, black lines, the guide's header, rounded cards, the seven-step swatch as the progress signature). `DESIGN.md` at the repo root now holds the visual rules and wins where it differs from 12.1 to 12.6 (no chamfer, neutral surfaces, theme follows the OS). The voice in 12.7 is unchanged.

### 12.1 Concept: a frozen frame

Flash Freeze is a pit tool. It should feel cold, crisp, and fast, like a logged moment held in ice. Dense and calm, so it is readable under bad lighting in the pits.

The one idea everything hangs on: **a log is a frame, and finishing an upload freezes it.**

Signature moves (use these, and not much else):
1. **Header motif from the guidelines.** Page titles use the left YETI Blue accent bar and the YETI Blue rule underneath, as in the guideline pages.
2. **Chamfered corner.** Primary buttons and cards get one clipped corner (a small `clip-path` bevel, like an ice facet). Everything else stays square or lightly rounded.
3. **The freeze.** When an upload finishes and is verified, the row's progress bar crystallizes: a quick left to right wipe in Light Ice Blue that settles into the "Stored" state. This is the only flashy motion in the app. It respects reduced-motion by switching to a plain state change.

### 12.2 Color

Use only the guideline palette. Names and values come straight from the Figma file. Use the hex values, because the guideline's printed RGB for Cerulean has a typo (it reads 23, 1, 178).

| Token | Name | Hex | Role |
|---|---|---|---|
| `--ff-prussian` | Dark Prussian Blue | `#164664` | Primary foundation: app chrome, headers, dark theme base |
| `--ff-teal` | Deep Teal | `#145378` | Primary foundation: panels, selected rows (dark theme) |
| `--ff-ocean` | Ocean Blue | `#146290` | Primary foundation: structural framing, light theme headings |
| `--ff-cerulean` | Cerulean | `#177AB2` | Focal accent: links and focus rings on light theme only (about 4.7 to 1 on white, but only about 2.1 to 1 on Dark Prussian Blue, so never on dark surfaces) |
| `--ff-cyan` | Bright Cyan | `#2599D2` | Focal accent: progress, active states |
| `--ff-yeti` | YETI Blue | `#54B6E5` | Focal accent: the brand color. Rules, key icons, primary action |
| `--ff-ice` | Light Ice Blue | `#8ACCEF` | Focal accent: highlights, the freeze wipe, text on dark |

Guideline rule to follow: the deepest tones carry the structure (frames, headers, steady elements). The brighter tones are reserved for intentional, targeted placement. So the UI is mostly deep blues with a small amount of bright blue pointing at what matters.

Rules:
- Surface steps beyond the seven colors (extra dark and light shades for backgrounds and borders) are **derived** by mixing Dark Prussian Blue with black for dark theme or with white for light theme. Put them in `tokens.css` under a "derived" comment. Never use them for the logo.
- Default theme is dark, because pits are dim. A designed light theme ships too. Follow the OS setting, with a manual switch.
- **Contrast:** YETI Blue is roughly 2.3 to 1 against white, so it must not be text on light backgrounds. Use it for fills, rules, and icons. On light backgrounds, text uses Dark Prussian Blue. On dark backgrounds, text uses white or Light Ice Blue. Check every text and background pair with a script: 4.5 to 1 for body text, 3 to 1 for large text and UI parts.
- The guidelines tie the red (#FIRST Empowered) and green (Go Green With YETI) palettes to specific campaigns. Default for v1: the app is blue only, and states are shown with icons and labels, not hue alone. If Taran approves it, success may use Kelly Green `#3F8506` and errors Crimson Red `#C61116`. This is an open question.

### 12.3 Type

- **Libre Franklin** is the main face. Extra Bold for headlines, Medium for body (from the social post guidelines), Bold for buttons and labels. Load it locally (fontsource, as Permafrost does), not from a CDN, because the app must work offline.
- **Space Grotesk** is the secondary face, for numbers, table figures, status chips, and small labels. Use tabular figures.
- **Space Mono** is the monospace face, for filenames, checksums, and addresses. It pairs naturally with Space Grotesk. Bundle it locally like the other fonts. This is a small functional extension, not in the guidelines. Easy to remove if Taran prefers. Permafrost bundles JetBrains Mono, so do not carry that over.
- **Moonhouse** appears in the guidelines but is not used in the UI. Default: leave it out unless Taran says otherwise.
- Sizes: 14 px base for the dense UI, 13 px for table rows, titles 20 to 28 px, one consistent scale. Tight tracking on big headlines.

### 12.4 Logo and assets

Rules from the guidelines, all enforced:
- Clear space around the logo equals the height of the "Y" in YETI. Nothing enters that zone.
- On white or light backgrounds, use the approved logo with YETI Blue `#54b6e5`.
- **On dark backgrounds, use the white logo version.** Since the default theme is dark, the white version is the main one in the app.
- Never stretch or distort it, never recolor it, never place it on a busy background without an overlay.
- Approved forms are the mascot alone and the YETI 3506 wordmark.
- **Do not redraw the mascot or the wordmark.** Use the files Taran supplies (see section 13). Where files are missing, use a plain text placeholder and flag it.
- App icon: the white mascot on Dark Prussian Blue, produced from the supplied asset. A Flash Freeze product mark (a small frost or ice facet next to the type) is allowed, but it must not touch the YETI logo's clear space or alter it.

### 12.5 Layout and screens

Desktop window, minimum 960 by 600. This is an operating tool, so clarity beats expression and density is done right.

- **Left rail**: Logs, Robot, Queue, Settings. Icons with labels. Queue shows a live count.
- **Top status bar**: Drive connection, robot connection with the active control system ("roboRIO found", "Systemcore found", or "No robot"), and upload state. Always visible.
- **Logs** (home): filter bar, then a dense table (40 px rows). Selecting a row opens a detail drawer on the right with tags, notes, uploader, checksum, and the actions Open, Copy link, Reveal, Delete. Empty state when the catalog is empty or a filter matches nothing.
- **Robot**: a control system toggle (**roboRIO** or **Systemcore**), the connection panel, list of logs on the robot with status chips (New, Already pulled, In Drive), and one primary button, **Pull new logs**. When no robot is found it explains the cable options for the selected profile and the field limitation.
- **Queue**: each job with progress, speed, retry state, pause and cancel, plus a global pause and bandwidth limit.
- **Settings**: Drive folder, team number, control system and its profile defaults, robot address, AdvantageScope path, staging and cache folders, auto-pull on connect, free up robot space, theme, updates, logs.
- **First run**: three steps, Sign in, Pick folder, Pick control system and check robot. Skippable where sensible.

States to design for every list: empty, loading (only for real network waits, since browsing is local), error, partial failure, and very long filenames and tag lists.

### 12.6 Components and details
- Real buttons, links, and labeled inputs, with designed hover, active, disabled, and focus-visible states. The focus ring is visibly designed: Cerulean on the light theme, YETI Blue or Light Ice Blue on the dark theme (Cerulean is too dim against the dark surfaces).
- Radii are consistent. The chamfer is the only unusual shape.
- Icons come from one set (lucide) at one stroke weight. No emoji.
- Tabular numbers for sizes, times, and counts.
- Keyboard: arrow keys move through the table, Enter opens, `/` focuses search, Esc closes the drawer.
- Motion: only `transform`, `opacity`, and `clip-path`. 150 to 300 ms. Custom easing, not the default `ease`. Full `prefers-reduced-motion` handling.

### 12.7 Voice

Per the social guidelines, the tone is energetic and community-driven, short and legible. For an operating tool that means plain and quick, with a little team spirit. No marketing speak.

Examples:
- "3 new logs on the robot. Pull them?"
- "Stored in Drive. Verified."
- "Can't reach the robot. On the field? The radio blocks this. Plug in over ethernet or USB in the pits."
- "Upload paused. It picks up where it left off."

No em dashes in any UI copy, docs, or code comments.

---

## 13. Before you run the build prompt

Do these first. Each one is a few minutes.

1. **Google Cloud project** (once ever): enable the Google Drive API, set up the OAuth consent screen, create a Desktop app OAuth client, and download its JSON. Follow Permafrost's `docs/SETUP.md`, which covers it step by step. Decide Internal or External consent (see open questions). Save the JSON as `src-tauri/google-oauth.json` in the new repo. It is gitignored.
2. **Shared drive**: someone with Workspace admin rights creates a shared drive for logs and adds team members as Content manager (or whichever role lets them add and trash files).
3. **Brand assets**: export from the Figma guidelines into `assets/brand/` in the new repo: the mascot (white and YETI Blue versions) and the YETI 3506 wordmark (white and standard versions), as SVG if possible. Do not redraw them. Optionally also export the guideline pages as reference PNGs.
4. **New repo**: create an empty `flash-freeze` repo (suggested under `taran-duba` for now, movable to the team org later) and clone it next to a clone of Permafrost, for example `~/dev/flash-freeze` and `~/dev/permafrost`.
5. **Spec in the repo**: save Part 1 of this document (everything above "Claude Code build prompt") as `docs/SPEC.md` in the new repo.
6. **Skill**: the UI step uses your `/senior-web-design` skill. If Claude Code does not have it installed, the prompt falls back to any senior visual design skill it finds.
7. Have a roboRIO and a laptop cable ready for the manual tests afterwards, and a Systemcore too if you can get one. Also line up one Apple Silicon Mac and one Intel Mac for testing the installers.

---

## 14. Risks

- **School or Workspace Google accounts may block third-party OAuth apps.** This could break sign-in for some students. Test one real account early.
- The new Drive calls Flash Freeze adds (`appProperties`, `description`, `canTrash`, checksums) have not been tested yet. The Permafrost Drive integration itself has been tested and works.
- roboRIO and Systemcore SSH details (addresses, login, folders, file names) come from docs and have not been tested on your robots. The Systemcore docs are 2027 alpha and beta material and may change before kickoff.
- Intel Mac support is new work, since Permafrost only builds for Apple Silicon. Mac builds are ad-hoc signed and not notarized unless someone sets up an Apple Developer account, so the first launch on each Mac needs right-click then Open.
- Drive API rate limits or quota errors on busy event days. Mitigate with backoff and the throttle.
- The unverified Google app screen and its 100 user cap if External. Fine for one team, but worth knowing.
- Event wifi is slow and unreliable. Mitigate with resumable uploads, the persisted queue, and the bandwidth limit.
- Time: DECA prep and the Jan 9 kickoff. Mitigate by using the Permafrost reuse and keeping v1 to the features above.
- Dropping the Cloudflare and monorepo plan changes what Drew approved.

---

## 15. Open questions

Defaults are in place so the build is not blocked.

1. Does Drew approve the move away from Cloudflare, Effect, and the Polar Edge monorepo? Default: tell him, and proceed.
2. Do students sign in with YETI Workspace accounts or personal Google accounts? If everyone is in the Workspace, an **Internal** consent screen skips Google verification and the 100 user cap. Default: External and published, like Permafrost.
3. Who is the Workspace admin for the shared drive?
4. May the UI use Kelly Green and Crimson Red for success and error, even though those palettes belong to campaigns? Default: blue only.
5. Moonhouse in the UI? Default: no.
6. Bundle identifier. Default suggestion: `org.yeti3506.flashfreeze`.
7. Repo home. Default: `taran-duba/flash-freeze`, moved to the team org later.
8. Should Flash Freeze later grow deep links, a small marketing site, and TideSim integration? Default: not in v1.
9. Systemcore facts to confirm on a real unit: the USB mount path, whether `robot.local` also resolves when several Systemcores are on one network, the final log file prefix, where the 2027 Driver Station saves its logs, and whether the competition field radio firewall blocks the Systemcore downloader. Default: use the values in section 7 and keep them all editable in settings.
10. Apple Developer account for signing and notarizing Mac builds? Default: no, ad-hoc signing like Permafrost.

---

## 16. Timeline

| When | Target |
|---|---|
| This week | Drew conversation, Google Cloud setup, shared drive, brand assets exported, run the build prompt |
| Next week | Windows, Apple Silicon Mac, and Intel Mac builds working, real Drive test with two PCs, school account test |
| Winter break | Real roboRIO test (and Systemcore if available), event wifi style throttle test, fixes, first signed release to the team |
| Late Dec to Jan 8 | Buffer and cleanup. No new features. Everyone signed in and a few real logs in Drive. |
| Jan 9 onward | Build season: use it for testing and driver practice |

---

## 17. Sources

- WPILib: On-Robot Telemetry Recording Into Data Logs, including log file naming and the FMS rename: https://docs.wpilib.org/en/stable/docs/software/telemetry/datalog.html
- WPILib: Downloading and Processing Data Logs, including SSH download, log folders, and the field firewall limit: https://docs.wpilib.org/en/stable/docs/software/telemetry/datalog-download.html
- WPILib 2027: Downloading and Processing Data Logs, including the Systemcore login and the DataLogTool: https://docs.wpilib.org/en/2027/docs/software/telemetry/datalog-download.html
- WPILib 2027 DataLogManager source, including the Systemcore log folder and the TBD file prefix: https://github.wpilib.org/allwpilib/docs/2027/java/src-html/org/wpilib/system/DataLogManager.html
- Systemcore alpha and beta testing repo, including addresses and the default login: https://github.com/wpilibsuite/SystemcoreTesting
- WPILib blog, The 2027 FIRST Driver Station (logs in WPILog format): https://wpilib.org/blog/the-2027-first-driver-station
- Permafrost repo: https://github.com/taran-duba/permafrost (README, `CLAUDE.md`, `docs/SETUP.md`, `src-tauri/src/drive/`)
- 3506 YETI Robotics Branding Guidelines (Figma): https://www.figma.com/design/qLARwNU6KgssxnQBBEyqa2/3506-YETI-Robotics-Branding-Guidelines