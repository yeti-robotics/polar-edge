# Flash Freeze setup

This is the one-time setup for YETI Robotics (FRC Team 3506). You need it once
per team, not once per student. Students only install the app and sign in.

You will need:

- A Google Workspace account that can create Google Cloud projects (the YETI
  Workspace, or any account that can).
- Someone with admin rights to create a shared drive.
- Permission to add secrets to `yeti-robotics/polar-edge` for signed releases.
- A Mac or Windows PC to build on, if you want to build locally.

Every command below is meant to be copied and pasted. Lines that start with
`$` are typed into a terminal (Terminal on Mac, PowerShell on Windows); leave
out the `$`. App file paths are relative to `apps/flash-freeze`.

---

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

## 2. Google Cloud: the OAuth client

Flash Freeze signs each person in with their own Google account. Google needs
an "OAuth client" so it knows which app is asking. It is the same process as
Permafrost (see Permafrost's `docs/SETUP.md` if you have done it before).

1. Go to https://console.cloud.google.com and create a project named
   `Flash Freeze` (top bar, project picker, **New project**).
2. **APIs & Services > Library**: search for **Google Drive API** and click
   **Enable**.
3. **APIs & Services > OAuth consent screen** (Google now calls it
   **Google Auth Platform**):
   - **User type**: pick **Internal** if every student signs in with a YETI
     Workspace account. Internal skips Google's review and the 100 user cap.
     Pick **External** if anyone uses a personal Gmail account. (This is open
     question 2 in SPEC.md section 15. External, unpublished apps show an
     "unverified app" screen and are capped at 100 users, which is fine for one team.)
   - App name `Flash Freeze`, support email, developer email.
   - **Scopes / Data access**: add `.../auth/drive`, `openid`, and `email`.
     Flash Freeze needs the full Drive scope because it must see logs other
     people uploaded; the narrower `drive.file` scope would hide them.
   - If External and still in testing, add each student under **Test users**,
     or publish the app.
4. **APIs & Services > Credentials > Create credentials > OAuth client ID**:
   - Application type: **Desktop app**. Name: `Flash Freeze desktop`.
   - Click **Download JSON**.
5. For local builds, save that file as `src-tauri/google-oauth.json`. It is
   gitignored. Never commit it.
6. For GitHub builds, add two repo secrets. Open the JSON, copy `client_id`
   and `client_secret`, and run (with the GitHub CLI signed in):
   ```
   $ gh secret set FLASHFREEZE_GOOGLE_CLIENT_ID --repo yeti-robotics/polar-edge
   $ gh secret set FLASHFREEZE_GOOGLE_CLIENT_SECRET --repo yeti-robotics/polar-edge
   ```
   Each command asks you to paste the value. A desktop client secret is not
   truly secret (PKCE protects the sign-in), but it still stays out of the repo.

The signed release workflow requires both secrets. Development and pull request
builds can exercise the demo without them.

## 3. The shared drive

1. A Workspace admin opens https://drive.google.com, **Shared drives > New**,
   and names it something like `YETI Robot Logs`.
2. **Manage members**: add team members.
   - **Content manager** can add, edit, and move logs to the trash. Give this
     to anyone who should be able to delete a bad log.
   - **Contributor** can add logs and edit tags and notes, but cannot trash.
   - **Viewer** can browse and open logs only.

   Flash Freeze reads each person's real permissions from Drive
   (`capabilities.canTrash`), so the Delete button only shows when Drive allows it.
3. Keep membership to team members and mentors. Logs can hold strategy data,
   and shared drive membership is the only access control.
4. On first run, each person picks this shared drive (or a folder inside it).
   Flash Freeze makes one folder per year inside it, like `2027/`.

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

## 5. Brand assets

The YETI logo files were not in the repo when Flash Freeze was built, so the
app shows a plain text placeholder ("YETI 3506") and the app icon is the Flash
Freeze ice facet. To use the real logo:

1. Export from the Figma branding guidelines into `assets/brand/`, as SVG,
   without redrawing anything:
   - `yeti-wordmark-white.svg` (the YETI 3506 wordmark, white version)
   - `yeti-wordmark.svg` (standard version with YETI Blue `#54b6e5`)
   - `yeti-mascot-white.svg` and `yeti-mascot.svg`
   - `app-icon.png`: 1024 by 1024, the white mascot on Dark Prussian Blue `#164664`
2. In `src/components/Brand.tsx`, replace the text inside `YetiLogoSlot` with
   an `<img>` of `yeti-wordmark-white.svg`, keeping the clear space (padding
   equal to the height of the Y) that the placeholder already reserves.
3. Make the app icons from the PNG:
   ```
   $ pnpm tauri icon assets/brand/app-icon.png -o src-tauri/icons
   ```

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

Mac builds are ad-hoc signed, not notarized (no Apple Developer account, see
SPEC.md section 15). The first time on each Mac: right-click the app, choose
**Open**, then **Open** again. After that it opens normally.

The first tagged release is also the first real test of `scripts/latest-json.mjs`,
which picks each platform's signed file by name. If it can't find exactly one
signed file per platform, it stops with the list of asset names, so the
release stays a draft and nothing half-done reaches the updater.

### Intel Mac builds after August 2027

GitHub says `macos-15-intel` is its last Intel macOS runner, deprecated from
August 2027. When it goes away, change the Intel jobs in `flash-freeze-ci.yml` and
`flash-freeze-release.yml` to `runs-on: macos-latest` with the argument
`--target x86_64-apple-darwin` (and `rustup target add x86_64-apple-darwin`).
That is Tauri's documented cross-compile route. The smoke test can't run an
Intel build on an Apple Silicon runner, so test Intel builds on a real Intel
Mac from then on.

## 8. Environment variables

| Variable | What it does |
|---|---|
| `FLASHFREEZE_DEMO=1` | Start in demo mode (fake Drive, fake roboRIO and Systemcore). `pnpm demo` sets it. |
| `FLASHFREEZE_SMOKE=<file.json>` | Run the headless smoke test and write results there (CI). |
| `FLASHFREEZE_SMOKE_HOLD_SECS` | Keep the smoke test window open this long for a screenshot. |
| `FLASHFREEZE_SMOKE_REQUIRE_SIGNIN=1` | Fail the smoke test if no Google client is built in. |
| `FLASHFREEZE_GOOGLE_CLIENT_ID` / `_SECRET` | Build time: bake in the Google client (CI secrets). |
| `RUST_LOG` | Log detail, for example `RUST_LOG=flashfreeze_lib=debug`. |

## 9. Where things are on each computer

| | Windows | Mac |
|---|---|---|
| Settings | `%APPDATA%\org.yeti3506.flashfreeze\config.json` | `~/Library/Application Support/org.yeti3506.flashfreeze/config.json` |
| Catalog, staging, downloads | `%APPDATA%\org.yeti3506.flashfreeze\libraries\<folder id>\` | `~/Library/Application Support/org.yeti3506.flashfreeze/libraries/<folder id>/` |
| App logs and crash reports | `%LOCALAPPDATA%\org.yeti3506.flashfreeze\logs\` | `~/Library/Logs/org.yeti3506.flashfreeze/` |
| Google sign-in | Windows Credential Manager, `flash-freeze` | Keychain, `flash-freeze` |

The catalog is a cache. Deleting its folder is safe: the next sync rebuilds it
from Drive. Don't delete it while uploads are queued, though: the upload
journal lives in the same file.
