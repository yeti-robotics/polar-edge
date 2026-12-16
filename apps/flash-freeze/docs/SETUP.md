# Flash Freeze setup

## Use an installed copy

1. Pick an existing team folder or create an empty one. Give only trusted teammates access to it. For Google Drive, install and configure **Google Drive for desktop** and mount the team folder first. OneDrive, Dropbox, network shares and ordinary local directories also work.
2. Have one person initialize the folder. Enter a display name, choose **Choose workspace**, and select the library root itself. Flash Freeze checks the folder, creates the hidden `.flash-freeze` directory and verifies a test write. Keep this directory available offline if the provider supports it. Wait for `.flash-freeze/workspace-v1` and `records/` to propagate before other laptops join. Avoid independently initializing disconnected copies.
3. Select the team number and controller. Other laptops choose the same synchronized root. Records populate the catalog automatically. **Refresh workspace** in Logs checks the folder immediately. External providers control cloud delivery and permissions.
4. In Settings, change the reconciliation interval (default 15 seconds) or choose **Change workspace or name**. Pause active log transfers and finish any pull or scan first. Select the original folder again to resume its queue. Changing libraries disables automatic pulls. Check the team and controller before enabling them again. Display names are labels anyone can enter. Each installation generates its own device ID.
5. Keep staging and cache on local storage outside all team roots. Back up staged logs before managing disk space. Clearing finished jobs removes history only. Verify independent backups before doing any manual cleanup on a robot.

## 1. Tools for building (developers only)

Skip this if you only download installers from GitHub Releases.

1. Install the Node.js version listed in Polar Edge's [`.nvmrc`](../../../.nvmrc).
2. Install pnpm:
   ```
   $ npm install -g pnpm@12.15.0
   ```
3. Install Rust from https://rustup.rs and accept the defaults.
4. Platform extras:
   - **Mac:** `xcode-select --install`
   - **Windows:** "Desktop development with C++" from the Visual Studio Build
     Tools installer. WebView2 is already on Windows 10 and 11.
5. Get the code and try the demo (no Google setup needed):
   ```
   $ git clone https://github.com/yeti-robotics/polar-edge.git
   $ cd polar-edge
   $ pnpm install
   $ pnpm --filter flash-freeze demo
   ```

## 2. Local data and recovery

Settings are in `config.json` below `~/Library/Application Support/org.yeti3506.flashfreeze` on macOS or `%APPDATA%\org.yeti3506.flashfreeze` on Windows. Local library data lives under `workspaces/<workspace-v1 value>/`. Never synchronize this app data directory.

- `catalog.sqlite` is the derived view. To rebuild, quit the app, back up the entire local directory, then move only `catalog.sqlite` and its matching `-wal` and `-shm` aside. Reopen and refresh.
- **Never discard `catalog.journal.sqlite`, its sidecars or staging.** They hold pending work, local records, transfer history and the pull ledger. A new laptop can reconstruct published data from the shared directory. It cannot reconstruct another laptop's unpublished work.
- A disconnected folder leaves the local catalog available. Reconnect the same mount or select its moved location. A missing or different marker blocks publication. Restore write access to resume publication. A checksum conflict needs inspection. Preserve both copies before repairing a damaged file.
- Copy limits apply to Flash Freeze writes. Provider bandwidth and cloud completion are outside the app. Cloud placeholders may require connectivity to open. Keep the workspace path short on Windows.

## 3. Migrate an existing library

Use one migration laptop. Keep the old version and its credentials available until the team has checked the result. Freeze edits on other laptops. Back up the shared tree, including hidden files, and each laptop's app data. Do not put the SQLite backup in the workspace.

1. In the last API-based release, sign in using the original OAuth client, open the correct folder, finish uploads and run Sync now. Check the log count, tags, notes and mappings. If the catalog is stale, stop and recover it with the original client. Private app properties are unavailable through the filesystem. A new client cannot reliably recover them. The export captures the fields the old app indexed, including descriptions as notes, tag slots as tags, corrected fields, source, times, serial and uploader. Preserve a separate original-client export for unknown properties, missing records or raw values the old catalog normalized. Keep any unresolved jobs and their staging for manual import.
2. Quit the old app. Locate `libraries/<Drive folder ID>/index.sqlite` in the old app data directory. Make a consistent export with the SQLite CLI, substituting absolute local paths. Keep it private because the old database can contain upload session URLs and personal information.

   ```sh
   sqlite3 "/path/to/index.sqlite" ".backup '/path/to/legacy-backup.sqlite'"
   sqlite3 "/path/to/legacy-backup.sqlite" "PRAGMA integrity_check; SELECT COUNT(*) FROM logs;"
   ```

3. Make the existing WPILOG tree and `.flash-freeze/robots.txt` available locally through the provider. Confirm that all expected serials and names are present. For a full offline migration hydrate the files on this laptop first. The importer reads existing logs in place. It writes only workspace metadata. From `apps/flash-freeze`, with both versions closed, run

   ```sh
   cargo run --locked --release --manifest-path src-tauri/Cargo.toml --example migrate -- "/path/to/legacy-backup.sqlite" "/path/to/team-folder"
   ```

4. The tool targets the 0.2.1 schema. It matches name, size and legacy MD5, computes SHA-256 and reads WPILOG metadata. It skips hidden folders and searches up to three folder levels. Missing, ambiguous, malformed or changed inputs need review. Correct them from backups and rerun. Deterministic initial revisions make retries safe. Do not edit `robots.txt` after migration. The Robots settings now publish per-serial changes.
5. Open the root on a fresh installation, refresh, and compare distinct hashes, notes, tags, controller corrections, uploader labels and robot names with the export. Resolve any conflicting versions. Index remaining untracked files through **Settings > Scan existing logs**. This explicit action may hydrate every unindexed legacy log on that laptop. For a library with only a mapping and no old catalog, enter the mapping in Robots before retiring the text file.
6. Confirm recovery on a second machine before retiring the old app. Revoke obsolete OAuth access and remove old client secrets and saved keychain entries through the relevant administrator and OS tools. Flash Freeze no longer reads them. The new app does not import old resumable upload sessions. Reimport any unsent staged WPILOGs through the normal picker.

## 4. The updater signing key

In-app updates are signed, so the app only installs updates you built. The
public half of the key is already in `src-tauri/tauri.conf.json`. The private
half was generated on Taran's Mac during the build:

- Private key: `~/.tauri/flash-freeze.key`
- Its password: `~/.tauri/flash-freeze.password`

Add both to the repo as secrets:

```
$ gh secret set TAURI_SIGNING_PRIVATE_KEY --repo yeti-robotics/polar-edge < ~/.tauri/flash-freeze.key
$ gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD --repo yeti-robotics/polar-edge < ~/.tauri/flash-freeze.password
```

**Back up both files** somewhere safe (a password manager is ideal). If the
key is lost, installed copies can't update themselves and everyone has to
reinstall by hand.

To make a fresh key instead (for example if the old one leaked):

```
$ pnpm tauri signer generate -w ~/.tauri/flash-freeze.key
```

Then paste the contents of `~/.tauri/flash-freeze.key.pub` into `plugins.updater.pubkey`
in `src-tauri/tauri.conf.json`, commit, and update both secrets. Copies
installed with the old key need one manual reinstall.

## 6. Continuous integration

The **Flash Freeze CI** workflow checks relevant pull requests and pushes. It
runs the native tests, builds installers, and smoke tests the app on Windows x64,
Apple Silicon, and Intel macOS. The regular Polar Edge checks build and typecheck
the frontend and check contrast and copy through Turbo.

## 7. Releasing a new version

1. Bump the version in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`,
   and `package.json`. Refresh the root package entry in `src-tauri/Cargo.lock`
   after changing the Cargo version.
2. Merge the version bump to Polar Edge's `main`, then tag that commit and push
   the tag. For example:
   ```sh
   $ git tag flash-freeze-v0.3.0
   $ git push origin flash-freeze-v0.3.0
   ```
3. **Flash Freeze Release** builds and signs all three installers, publishes
   the release, and updates the `flash-freeze-updates` release asset
   `latest.json`. The app uses this fixed feed so it can find Flash Freeze
   updates alongside other Polar Edge releases.
4. Installed copies on the new feed can update from **Settings > Check for
   updates**.

### Move existing installations to the Polar Edge feed

After the first Polar Edge release, use the same updater signing key and choose
a version newer than the last standalone release. With access to both repos,
download the new signed manifest and replace the `latest.json` asset on the
standalone repo's current latest release. For the standalone `v0.2.1` release:

```sh
$ gh release download flash-freeze-updates --repo yeti-robotics/polar-edge --pattern latest.json
$ gh release upload v0.2.1 latest.json --repo yeti-robotics/flash-freeze --clobber
```

That one update installs a build configured to read the Polar Edge feed.
Keep the old release available for users who have yet to update. If the
original signing key is unavailable, those users need to install the new build
manually.

What people download:

- **Windows:** `Flash Freeze_<version>_x64-setup.exe`
- **Apple Silicon Mac** (M1 and newer): `Flash Freeze_<version>_aarch64.dmg`
- **Intel Mac:** `Flash Freeze_<version>_x64.dmg`

Mac builds are ad-hoc signed, not notarized. The first time on each Mac: right-click the app, choose
**Open**, then **Open** again. After that it opens normally.

The first tagged release is also the first real test of `scripts/latest-json.mjs`,
which picks each platform's signed file by name. If it can't find exactly one
signed file per platform, it stops with the list of asset names, so the
release stays a draft and nothing half-done reaches the updater.


## Runtime flags

`FLASHFREEZE_DEMO=1` starts the fake robot demo. Each session keeps its own folder under local app data in demo/. Check for imported files before removing old demo folders. `FLASHFREEZE_SMOKE=/absolute/path/result.json` runs the native smoke test and exits. `FLASHFREEZE_SMOKE_HOLD_SECS` optionally keeps the smoke window open for a screenshot. No storage secrets are needed.
