# Flash Freeze

Robot logs, frozen in Drive. A desktop app for YETI Robotics (FRC Team 3506)
that pulls `.wpilog` files off the roboRIO or the 2027 Systemcore, uploads
them to the team's Google Workspace shared drive, and makes every log on the
team easy to find, share, and open in AdvantageScope.

- **Pull:** plug into the robot over ethernet or USB and press Pull new logs.
  A toggle picks roboRIO or Systemcore, which have different addresses,
  logins, and log folders.
- **Upload:** resumable, checksum-verified, a few at a time, with a journal
  that survives crashes and dropped wifi. The same log twice is stored once.
- **Find:** a local catalog of every log, kept fresh from Drive's change
  feed. Filtering 10,000 logs takes a few milliseconds and never waits on
  the network.
- **Open:** two clicks to AdvantageScope. Tags, notes, event, and match are
  shared with the whole team.

Access control is shared drive membership. There is no server.

## Try it

Install the [desktop prerequisites](docs/SETUP.md#1-tools-for-building-developers-only),
then run these commands from the Polar Edge root:

```sh
pnpm install
pnpm --filter flash-freeze demo
```

Demo mode runs against a fake shared drive and a fake roboRIO and Systemcore,
so no Google setup is needed.

## Develop

From the Polar Edge root:

```sh
pnpm turbo run build test typecheck --filter=flash-freeze
pnpm --filter flash-freeze test:rust
pnpm --filter flash-freeze build:desktop:unsigned
```

Turbo checks the TypeScript frontend, copy, and contrast. The Rust tests and
desktop installers require the native toolchain on macOS or Windows. The
cached unsigned installers are under
`apps/flash-freeze/src-tauri/target/unsigned/release/bundle/`. Turbo keys them
by platform, architecture, and Rust toolchain. The cached builds support demo
mode. macOS CI applies an ad-hoc signature to a temporary copy for smoke
testing. To build locally with your Google OAuth configuration, use `pnpm --filter flash-freeze build:desktop`.

From this directory, run the Rust benchmark with
`cargo run --locked --release --manifest-path src-tauri/Cargo.toml --example bench`.

## Source history

Polar Edge retains the original Flash Freeze commits under the
`flash-freeze-source-import` tag with their original commit IDs and paths.

```sh
git fetch origin tag flash-freeze-source-import
git log flash-freeze-source-import
git log --follow flash-freeze-source-import -- src-tauri/src/logmeta.rs
```

Run the history commands from the Polar Edge root.

## Layout

- `src-tauri/src/`: the Rust core, which holds the logic
  - `drive/`: Google Drive client, OAuth with PKCE, the fake Drive, upload throttle
  - `index/`: the SQLite catalog (a rebuildable cache of Drive)
  - `sync/`: the crawl and change feed, metadata edits, trash
  - `logmeta.rs`: the WPILib filename parser and log metadata
  - `wpilog.rs`: reads Driver Station mode times and the controller serial number out of a log
  - `robotmap.rs`: the serial number to robot name list, kept in Drive as `.flash-freeze/robots.txt`
  - `queue/`: the upload journal, runner, and retry
  - `robot/`: roboRIO and Systemcore profiles, SFTP, fake robots, the pull flow
  - `sources/`: folder and USB import, the Driver Station watcher
  - `download.rs`: staged, verified downloads
  - `app/`: Tauri commands, background loops, demo mode, smoke test
- `src/`: the React UI (thin: it reads the local catalog)
- `docs/SPEC.md`: the product spec
- `docs/SETUP.md`: one-time setup (Google Cloud, shared drive, signing key, secrets, releases)
- `docs/TESTING.md`: automated test coverage, benchmark results, and the manual test plan

Built from ideas and code in Permafrost; not a fork.
