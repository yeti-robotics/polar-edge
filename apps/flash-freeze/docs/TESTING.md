# Testing Flash Freeze

## Repeatable checks

Run from apps/flash-freeze after installing the [prerequisites](SETUP.md).

```sh
pnpm typecheck
pnpm test
pnpm build
pnpm check:rust
cargo run --locked --release --manifest-path src-tauri/Cargo.toml --example bench
pnpm build:desktop:unsigned
```

The frontend test script checks house copy and color contrast. The repository Biome configuration excludes this application. Rust checks include rustfmt, Clippy with warnings denied and tests across all targets, including the migration example. The benchmark measures a synthetic 10,000-row SQLite catalog and 70 MiB local transfer. It does not measure cloud sync or end-to-end startup.

The native smoke test drives the packaged React webview and IPC through search, keyboard navigation, tags, filters, bulk edits, robot selection, queue, robot names, legacy scanning and theme changes. It uses a local demo workspace, fake robots and separate test settings. Run the executable with FLASHFREEZE_SMOKE set to an absolute JSON output path. Expect exit code zero, ok true and all UI steps passing. See the Flash Freeze CI workflow for platform-specific bundle paths.

## Automated filesystem simulations

- Queue tests race two clients, collide filenames, check SHA-256, interrupt after final rename, remove the catalog and disconnect and remount the root. They also test pause, cancel, throttle, parallelism, both fake controllers and preservation of robot files.
- Sync tests deliver records between independent directories in deliberately different orders. They cover concurrent scalar edits, duplicate tag additions, observed removals, robot names, resolutions, missing parents, duplicate and partial files, manifests ahead of and behind logs, corrupt cache and workspace files, offline edits, missed notifications, wrong mounts, traversal and reconstruction.
- App tests cover workspace switching, restart offline and the native watcher. Unix-specific tests use read-only permissions and a temporary executable to verify the argument passed to an AdvantageScope-style launcher. The launcher test does not run AdvantageScope.
- Migration tests import a synthetic legacy SQLite catalog and mapping twice and check data preservation. The optional real-log test requires FF_SAMPLE_WPILOG and an explicit ignored-test run.

## Manual release checklist

1. Test clean installation and upgrade on Windows x64 and both Mac architectures. Check the native picker, display name, persistence, second root, changed drive letter, non-ASCII names and long paths. Verify that an old robot cleanup preference has no effect.
2. Test Google Drive for desktop, OneDrive, Dropbox and a NAS separately with two real laptops. Confirm hidden records, marker propagation, no-clobber publication, placeholder hydration, rename notifications and delayed delivery. Check provider sync status independently. An ordinary folder simulation cannot certify these behaviors.
3. Disconnect both machines. Edit separate fields, the same note and robot name, and overlapping tags. Reconnect in reverse order. Resolve on one laptop. Confirm agreement after restarting both and rebuilding a third catalog. Repeat with one read-only client. Verify retries and staged data after power loss or a full disk.
4. Pull from real roboRIO and Systemcore hardware. Confirm growing files are skipped, originals remain on the robot, USB imports work and Windows Driver Station offers are correct. Check a real AdvantageKit filename, serial and mode times.
5. Verify a streamed log stays online-only while browsing. Open in installed AdvantageScope and Reveal in Finder or Explorer. Test a damaged workspace copy without a cached fallback. Check stale cache repair and an offline open after caching.
6. Rehearse [migration](SETUP.md#3-migrate-an-existing-library) on a copy of a real library. Compare old notes, tags, corrections, names, attribution and unmatched files before retiring the API-based client. Never test destructive recovery on the only copy.
7. Check signed releases, installer launch, in-app updates and rollback on test machines. Keep all local journals and staged bytes through upgrades.
