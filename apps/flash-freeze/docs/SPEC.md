# Flash Freeze product specification

## 1. Purpose

Flash Freeze is a local-first Vite, React and Rust/Tauri utility for FRC teams. It pulls immutable WPILOGs, maintains a searchable library and opens verified copies in AdvantageScope. A team can run it entirely offline. There is no storage service, Google API client, OAuth flow or service account.

## 2. Onboarding and access

Enter a descriptive display name, choose the team root with the native picker and configure a team number and controller. Each installation creates a persistent device ID. Folder access and external authentication belong to the operating system and provider. The team grants access only to trusted members. Author labels, uploader names and device IDs are descriptive and forgeable.

Use a local folder, mounted network drive or a synchronized directory. Google Drive requires the separately configured desktop client. OneDrive, Dropbox and other providers need to expose files through the filesystem and synchronize hidden directories. The same workspace marker must reach each laptop. Initialize once and wait before joining other devices. Do not point multiple independent teams at copies of the same marker.

## 3. Storage contract

The selected directory is the library root. Example layout

```text
2026/<64 lowercase SHA-256 digits>/akit_26-04-11_21-50-36_nccmp_q80.wpilog
2025/older-log.wpilog
.flash-freeze/workspace-v1
.flash-freeze/records/<SHA-256 of JSON bytes>.json
.flash-freeze/robots.txt    (optional legacy input)
```

The marker is a random 256-bit workspace identifier in lowercase hex. Confirm it before publishing. New content goes into a year folder selected from the filename or the original job creation year. Names are sanitized for the filesystem. SHA-256 over the exact file bytes is the only catalog identity. Two different logs with the same name cannot collide. Aliases or concurrent provider copies are one logical row. The representative is selected by original name, relative path and manifest digest in ascending order. This choice establishes display defaults only. Keep alternate manifests for retrieval. No log history, distributed lock, remote trash or provider-specific link is required.

Schema 1 JSON files are immutable and limited to 1 MiB. Each filename starts with the digest of the exact serialized bytes. A log manifest carries type, schema, SHA-256 ID, relative path, original name, size, import time and metadata including source, uploader, controller, parsed event and match, serial and mode durations. A manifest can be displayed before its file arrives. A file arriving first waits for its manifest. The normal scan never opens WPILOG files. The explicit legacy scan reads unindexed files in place and shares the results. See [migration](SETUP.md#3-migrate-an-existing-library) before running it on a pre-workspace library.

## 4. Revisions and merging

Each changed field creates one edit file with schema, unique ID, entity, field, author, device, operation, parent revision digests and payload. A normal edit uses a ULID as a nonce. Migration seeds use deterministic IDs for safe retries. A revision reference is the digest of the complete record. The entity is a log hash or the shared robots map. Each controller serial is an independent field of the latter.

1. Validate schema, digest, payload, path and operation. Ignore duplicate bytes. Retry incomplete files. Group edits by entity and field.
2. Start at revisions without parents. Activate a revision only after **all** parents for that entity and field are active. Leave missing dependencies pending. Never infer order from a clock, filename timestamp, notification or arrival sequence.
3. A scalar set consumes the heads visible in the editor's original snapshot. Unrelated fields survive. Identical values on multiple heads agree. Distinct concurrent values retain all versions and trigger a review banner. Until review, the lowest revision digest supplies a stable preview. Choosing a version creates a resolution referencing the entire reviewed head set. Reject stale resolution choices. A later unseen branch can reopen a conflict.
4. Tag keys use normalized lowercase text. Each add has its own revision. A removal consumes only observed adds. A concurrent unseen add survives. Display at most one spelling per key.
5. Apply the same rules to robot names, including clearing a serial mapping. Never rewrite the legacy robots file.

The same valid record set produces the same rows, tag membership, robot names and conflicts regardless of delivery order. The append-only contract requires retaining the complete record directory. Manual edits, deletion, malicious writers and provider data loss are outside this guarantee.

## 5. Publication and recovery

All pull and import routes stage bytes locally and journal transfers. Pause and resume restart a copy from staging. Retry transient filesystem failures with bounded backoff. A crash during copying or verification returns the job to the queue. Write a unique temporary file in the destination directory, flush, verify, publish without replacing an existing file, and recheck the final hash. If an existing file differs, retain both the staged source and destination for inspection. Only report a verified workspace copy after publishing the manifest. Ignore abandoned temporary files. Retain local staging even on cancellation.

Local metadata changes are committed together in the journal and projected immediately. Publish pending records automatically. Mark them delivered only after reading back the workspace bytes. A verified write says nothing about cloud replication. The robot interface has no delete operation. Never infer that robot storage may be reclaimed.

## 6. Catalog and reconciliation

Keep a separate SQLite catalog, journal, cache and staging tree for every workspace on each laptop. The journal holds immutable records, pending publication flags, the pull ledger and jobs. Dirty entities are replayed after a crash. Removing only the catalog while closed permits reconstruction from the journal. A new machine needs only synchronized records to rebuild shared state. Switching roots suspends the inactive library's pending work.

Watch the records directory with Rust notify, coalesce bursts, and reconcile periodically even without notifications. Default interval is 15 seconds, configurable from 2 to 3600 seconds. Refresh workspace performs the same local check immediately. List record names, read unseen digests and update affected rows. Retry after disconnects without recreating a missing mount. A provider can delay or reorder any files. Flash Freeze never attempts to force cloud sync.

## 7. Robot and import sources

Preserve the separate roboRIO and Systemcore SFTP profiles, platform USB addresses, team static addresses, user overrides, temporary-name filtering and growing-file checks. Compare size and modification information only to avoid repeated pulls and unstable sources. They confer no catalog identity or metadata authority. Also accept USB, folder, drag-and-drop and Driver Station sources. Continue parsing WPILib and AdvantageKit filenames and extracting Driver Station mode durations and serials from WPILOGs.

## 8. User interface

Follow the [YETI Guidebook design](../DESIGN.md). Keep the navigation rail, status bar, virtualized catalog, detail drawer, robot view, settings and queue. Display local save, pending transfer, copying, verification, retry and failure distinctly. Show the last workspace error. Review competing edits with their author and value. Use the original filename for display and local export where possible. Open and Reveal fetch a verified local copy on demand. Prefer configured AdvantageScope, then installed candidates and the OS association. Preserve signed updater support independently of workspace access.

## 9. Performance and validation

Target under 50 ms for a filter over 10,000 rows and under one second for reopening an indexed catalog. Stream large transfers in bounded chunks. Measure the synthetic catalog and a 70 MiB local transfer with the benchmark. Provider latency, filesystem hydration, actual UI startup and robot throughput require separate checks. See [testing](TESTING.md).
