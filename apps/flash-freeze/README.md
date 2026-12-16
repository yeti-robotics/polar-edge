# Flash Freeze

A Vite, React and Rust/Tauri desktop utility for collecting FRC robot logs and opening them in AdvantageScope. Pull from a roboRIO or Systemcore, import from USB or a folder, or accept Driver Station logs. Search, filter, tag and annotate them from a local SQLite catalog.

Choose a **team workspace** in the native folder picker. A local folder works offline. Use a mounted NAS or a folder synchronized by Google Drive for desktop, OneDrive or Dropbox to share with teammates. Install and configure the provider separately. Flash Freeze needs no Google client, cloud project, service account or hosted backend.

**Upgrading from the Drive API version?** [Export the old catalog first](docs/SETUP.md#3-migrate-an-existing-library). A filesystem copy alone omits private file properties and descriptions.

## Start

Install the [build prerequisites](docs/SETUP.md#1-tools-for-building-developers-only). From the Polar Edge root run

```sh
pnpm install
pnpm --filter flash-freeze demo
pnpm --filter flash-freeze tauri dev
```

The demo uses a separate filesystem workspace and two fake robots. For a real team, enter a display name, choose the library root, and set your team number and controller. See [setup](docs/SETUP.md) for joining and switching libraries.

## What is shared

- New logs use `YEAR/SHA256/original-name.wpilog`. The catalog shows one entry per hash. Existing year folders can be indexed in place.
- Keep the entire hidden `.flash-freeze` directory synchronized. Its small manifests and immutable edit records let other laptops browse without opening every log. Review conflicting versions in the banner.
- Each laptop keeps its own catalog, transfer journal, staging and cache. A verified workspace copy confirms only local filesystem bytes. Check your provider separately. Flash Freeze never deletes logs from the robot. Staging is retained, including cancelled and duplicate copies, so plan for disk usage.

## Development

See the [product specification](docs/SPEC.md), [Guidebook design rules](DESIGN.md) and [test plan](docs/TESTING.md). The Rust core lives in `src-tauri/src`. The `sync` module owns workspace files, revision replay and explicit legacy scans. The `index` and `queue` modules own SQLite queries and transfers. Robot profiles, SFTP, import sources, parsers and the verified cache remain separate. React calls the commands in `app` through `src/api.ts`.

## Source history

Polar Edge retains the original Flash Freeze commits under the
`flash-freeze-source-import` tag with their original commit IDs and paths.

```sh
git fetch origin tag flash-freeze-source-import
git log flash-freeze-source-import
git log --follow flash-freeze-source-import -- src-tauri/src/logmeta.rs
```

Run the history commands from the Polar Edge root.
