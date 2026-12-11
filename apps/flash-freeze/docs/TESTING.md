# Testing Flash Freeze

Two kinds of testing: the automated tests, which run on every push without a
Google account or a robot, and the manual plan below, which needs real
hardware. Fill in the results table at the bottom as you go.

## Automated tests (CI, every push)

Run them yourself with:

```
$ cargo test --manifest-path src-tauri/Cargo.toml
$ cargo run --release --manifest-path src-tauri/Cargo.toml --example bench
$ pnpm typecheck && pnpm contrast && pnpm copy-check
```

| Area | What is covered | Where |
|---|---|---|
| Filename parser | `FRC_` and `WPILIB_` names, practice and match logs, events with letters and numbers, the 2026 unknown match type (`NCWAK__4`), 2027 rotated segments (`Q123.2`), TBD files, junk names | `src-tauri/src/logmeta.rs` |
| Catalog queries | filters, free text, sort by every column, paging, facets | `src-tauri/src/index/query.rs` |
| Change feed | full crawl, incremental polls, trashed logs leaving, scope changes, Drive errors recovering on the next poll | `src-tauri/src/sync/crawl.rs` |
| Metadata | patches only what changed, tags split to fit Drive's 124 byte limit, a tag edit on one PC showing on another after one poll | `src-tauri/src/logmeta.rs`, `src-tauri/src/sync/mod.rs` |
| Inside the log | time disabled, auto, teleop and test (AdvantageKit and `DS:` names), the serial number, a log cut off mid-record, a reused entry id, junk files; checked by hand against a real 39 MB AdvantageKit log: `FF_SAMPLE_WPILOG=<file> cargo test real_log -- --ignored --nocapture` | `src-tauri/src/wpilog.rs` |
| Robot names | the `.flash-freeze/robots.txt` file made and shared between PCs, one file edited not duplicated, a view-only user told why they can't save, lenient reading of hand-edited lines | `src-tauri/src/robotmap.rs`, `src-tauri/src/sync/robots.rs` |
| Scan existing logs | reads logs already in Drive, saves to Drive properties, deletes what it downloaded, skips logs you can't edit, stops on request; new uploads carry their times and serial | `src-tauri/src/sync/scan.rs`, `src-tauri/src/queue/tests.rs` |
| Trash | hidden and refused unless Drive says `canTrash` | `src-tauri/src/sync/mod.rs` |
| Upload queue | crash mid-upload then resume (stored once, byte for byte), wifi drop then resume from Drive's offset, checksum mismatch never accepted, server errors with backoff, permanent errors stop, expired session, lost create response, pause, resume, cancel, parallel limit, bandwidth limit | `src-tauri/src/queue/tests.rs` |
| Journal | survives the app being killed and reopened | `src-tauri/src/queue/journal.rs` |
| Retry | backoff doubles and caps at 64 s | `src-tauri/src/queue/backoff.rs` |
| Duplicates | same file from USB and the Driver Station folder is stored once | `src-tauri/src/sources/mod.rs` |
| Robot | pull from a fake roboRIO and a fake Systemcore, each with its own login and folders; status chips; still-being-written and TBD skips; running it twice does nothing; free robot space only after verification and never for a changed file | `src-tauri/src/queue/tests.rs`, `src-tauri/src/robot/` |
| Downloads | staged, md5 checked, retried, a damaged cache copy replaced | `src-tauri/src/download.rs` |
| Smoke test | the built app, headless in demo mode, on Windows, Apple Silicon, and Intel Mac: catalog speed, both robots, uploads verified, a download verified, the duplicate check, and the UI clicking through every screen | `src-tauri/src/app/smoke.rs`, `src/smokeDriver.ts` |
| Contrast | every text and background pair in both themes | `scripts/contrast.mjs` |

### Benchmark (SPEC.md section 9)

Measured on an Apple Silicon Mac, release build, 2026-12-04:

| Thing | Target | Measured |
|---|---|---|
| Open the catalog and show the first page (launch path) | under 1 s | 4.6 ms |
| Filter or search over 10,000 logs | under 50 ms | 2.0 to 4.3 ms median, 4.8 ms worst |
| Filter menus (facets) over 10,000 logs | | 5.7 ms |
| Memory while moving a 70 MB log | flat | 0.3 MB growth |
| Checksum and copy a 70 MB log to staging | limited by the disk | 255 ms (288 MB/s) |
| Upload and verify a 70 MB log (fake Drive, no network) | the app is never the bottleneck | 102 ms (722 MB/s) |

CI prints the same numbers for every platform in the "Benchmark" step.

---

## Manual test plan

Do these in order. Each one says what you need, what to do, and what you
should see. Write the result in the table at the end (pass, fail, or notes).

### 1. Two PCs on a real shared drive

**Need:** two computers, two Google accounts that are members of the shared
drive (one Content manager, one Contributor), a build with sign-in built in.

1. On PC A, install, sign in, pick the shared drive, choose roboRIO.
2. On PC B, do the same with the other account.
3. On PC A, drag a `.wpilog` onto the window. Watch it upload and freeze in
   the Queue.
4. On PC B, within about 10 seconds (one change-feed poll), the log appears
   in Logs without pressing anything.
5. On PC B, open the log's details, add the tag `test`, type a note, save.
6. On PC A, within one poll, the tag and note show up.
7. On PC B (Contributor), the **Move to Drive trash** button is not shown.
   On PC A (Content manager), it is. Trash the log from PC A; it disappears
   on both PCs and is in the shared drive's trash on drive.google.com.
8. Drag the **same** file onto PC B. The Queue says "Already in Drive.
   Skipped." and Drive has one copy.

**Also check** (these Drive features had not been tested against real Drive
when this was written): the file's `appProperties` (open the file in the
Drive API Explorer, or check that tags survive a restart), the note saved in
the file's description, `canTrash` per role, and that Drive's md5 matched
(the job reaches "Stored in Drive. Verified." instead of retrying).

### 2. A real roboRIO and a real Systemcore

**Need:** a robot with a recent program that logs with `DataLogManager`, a
laptop, an ethernet cable, a USB cable (USB-B for the roboRIO), a USB stick.

For **each** control system, and for **each** cable:

1. Set the toggle on the Robot screen to the right control system.
2. Plug in. Within a few seconds the status bar says "roboRIO found" (or
   "Systemcore found") and the Robot screen lists the logs.
3. Check the chips: logs you never pulled say **New**; the log the running
   program is writing says **Still being written**; `FRC_TBD_` or
   `WPILIB_TBD_` files say **Temporary file**.
4. Press **Pull new logs**. Logs copy, then upload while the next copies.
5. Press **Check again**. Nothing is New. Pull again: nothing happens.
6. Put a USB stick in the robot, run the program, and repeat: logs on the
   stick (`/u/logs`) are found too.
7. Unplug and choose the wrong control system on purpose: the app says it
   can't reach the robot and suggests flipping the switch.
8. Turn on **Free up robot space** in Settings, pull, wait for the freeze,
   and pull again: verified logs are gone from the robot, and only those.

**Write down what you see for these facts.** They come from WPILib docs,
SystemcoreTesting, and AdvantageScope's source, not from a real robot:

| Fact | Default in the app | What the robot actually does |
|---|---|---|
| roboRIO login | `lvuser`, blank password (password, then "none", then keyboard-interactive auth are tried) | |
| roboRIO addresses | `roboRIO-3506-FRC.local`, `10.35.6.2`, `172.22.11.2` (USB) | |
| roboRIO log folders | `/u/logs` (USB stick), `/home/lvuser/logs` | |
| Systemcore login | `systemcore` / `systemcore` | |
| Systemcore addresses | `robot.local`, `172.30.0.1` (its Wi-Fi), USB `172.26.0.1` (Windows) or `172.27.0.1` (Mac). One 2027 doc says `172.28.0.1` / `172.29.0.1` instead; both are tried | |
| Systemcore log folders | `/home/systemcore/logs`, `/u/logs`, `/U/logs` (the USB mount path is unconfirmed) | |
| Systemcore final file name | `WPILIB_yyyyMMdd_HHmmss[_event_match].wpilog` (from the 2027 source) | |
| Does `robot.local` resolve with several Systemcores on one network? | | |
| Does the field radio firewall block the Systemcore downloader? | assumed yes, like the roboRIO | |
| SSH host keys | any key is accepted (robots are reimaged often) | |

If a default is wrong, change it in **Settings > Team and robot**, then tell
whoever maintains the app so the default in `src-tauri/src/robot/profiles.rs`
can be fixed.

### 3. A big log on bad wifi

**Need:** a 50 to 70 MB log, a way to slow or cut the network (macOS Network
Link Conditioner, a phone hotspot, or just pulling the wifi).

1. Set **Limit** in the Queue to 500 KB/s. Drop the log in. It uploads at
   about that speed.
2. Halfway, turn wifi off. The job says it is retrying with a countdown.
   Turn wifi on. It continues from where Drive stopped, not from zero.
3. Halfway through another upload, quit Flash Freeze (or kill it from Task
   Manager or Activity Monitor). Reopen it. The job continues and finishes.
4. In both cases the job ends with "Stored in Drive. Verified." and Drive has
   exactly one copy. Download it from Drive and compare checksums if you want
   to be sure (`md5` on Mac, `certutil -hashfile <file> MD5` on Windows).

### 4. A school or Workspace account

**Need:** a student's real school or YETI Workspace Google account.

1. Sign in with it. If the school blocks third-party apps, Google shows an
   "access blocked" page. Write down the exact message.
2. If blocked, the Workspace admin may need to allow the app (by its OAuth
   client id) in the Admin console, or the team switches to an Internal
   consent screen (see SETUP.md section 2).

### 5. AdvantageScope

**Need:** AdvantageScope installed (WPILib's installer or the standalone app).

1. In Logs, click a log, then **Open in AdvantageScope**. AdvantageScope
   opens with the log. That is two clicks.
2. Also try double-click on a row, and Enter on a selected row.
3. Write down where AdvantageScope was installed. Flash Freeze looks in
   `/Applications`, `~/Applications`, and `~/wpilib/<year>/advantagescope/` on
   Mac, and `C:\Users\Public\wpilib\<year>\advantagescope\` and
   `%LOCALAPPDATA%\Programs\AdvantageScope\` on Windows. These are best
   guesses. If it isn't found, set the path in Settings.
4. Open one of the demo logs too: they are small real WPILogs with a
   `/Battery/Voltage` signal, written from the WPILib DataLog spec.

### 6. Installers and in-app updates

**Need:** a Windows PC, an Apple Silicon Mac, an Intel Mac, and two tagged
releases that use the same updater feed and signing key.

1. Install the older build from GitHub Releases on each computer. On Macs,
   right-click, Open the first time.
2. Publish a newer `flash-freeze-vX.Y.Z` release from Polar Edge. Verify the
   `latest.json` on `flash-freeze-updates` has
   `darwin-aarch64`, `darwin-x86_64`, and `windows-x86_64` entries.
3. On each computer, **Settings > Check for updates**, then install. The app
   restarts on the new version (Settings shows the version).
4. On the Intel Mac, confirm the app is the Intel build: Activity Monitor's
   Kind column says "Intel", not "Apple".

### 7. Driver Station folder (Windows, where the Driver Station runs)

1. With the Driver Station installed, use its "Upload WPILogs" feature, or
   copy a `.wpilog` into `C:\Users\Public\Documents\FRC\Log Files\WPILogs`.
2. Within about 20 seconds Flash Freeze offers the new log. Upload it. In
   Logs it says it came from the Driver Station.
3. With the 2027 Driver Station, check where it really saves logs (the docs
   say `Public Documents\firstds` on Windows, `~/.firstds` elsewhere) and how
   it names them. Write it down.

---

## Results

| # | Test | Computer(s) | Date | Who | Result | Notes |
|---|---|---|---|---|---|---|
| 1 | Two PCs, shared drive, tags, trash, duplicates | | | | | |
| 1a | appProperties, description, canTrash, md5 against real Drive | | | | | |
| 2a | roboRIO over ethernet | | | | | |
| 2b | roboRIO over USB | | | | | |
| 2c | roboRIO with a USB stick | | | | | |
| 2d | Systemcore over ethernet | | | | | |
| 2e | Systemcore over USB | | | | | |
| 2f | Systemcore over its Wi-Fi | | | | | |
| 2g | Systemcore with a USB drive | | | | | |
| 2h | Free up robot space | | | | | |
| 3a | Bandwidth limit | | | | | |
| 3b | Wifi cut mid-upload | | | | | |
| 3c | App killed mid-upload | | | | | |
| 4 | School or Workspace account sign-in | | | | | |
| 5 | Open in AdvantageScope (two clicks) | | | | | |
| 6a | Install and update, Windows | | | | | |
| 6b | Install and update, Apple Silicon Mac | | | | | |
| 6c | Install and update, Intel Mac | | | | | |
| 7 | Driver Station folder | | | | | |
