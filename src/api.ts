// Typed wrappers around the Rust commands in src-tauri/src/app/. The UI never
// calls `invoke` directly, so a renamed command fails the typecheck here.
import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";

export type Controller = "roborio" | "systemcore" | "unknown";
export type Kind = "match" | "practice" | "unknown";
export type Source = "robot" | "usb" | "folder" | "driver_station" | "manual";
export type JobState = "queued" | "uploading" | "verifying" | "done" | "duplicate" | "failed" | "paused" | "cancelled";
export type RobotFileStatus = "new" | "pulled" | "in_drive" | "writing" | "temp";
export type SortKey = "time" | "name" | "event" | "match" | "size" | "uploader" | "kind";

export interface RobotStatus {
  controller: Controller;
  state: "searching" | "found" | "none" | "error";
  address: string | null;
  newCount: number | null;
  total: number | null;
  message: string | null;
  pulling: boolean;
}

export interface SyncStatus {
  syncing: boolean;
  lastOk: string | null;
  lastError: string | null;
}

export interface QueueSummary {
  waiting: number;
  active: number;
  failed: number;
  paused: boolean;
  bytesLeft: number;
}

export interface Status {
  version: string;
  signInAvailable: boolean;
  account: string | null;
  accountName: string | null;
  signInExpired: boolean;
  restoring: boolean;
  demo: boolean;
  libraryOpen: boolean;
  folderId: string | null;
  folderName: string | null;
  sharedDrive: boolean;
  /** The folders in use right now (the Settings overrides only apply when the logs folder next opens). */
  stagingDir: string | null;
  cacheDir: string | null;
  logCount: number;
  teamNumber: number;
  controller: Controller;
  firstRunDone: boolean;
  theme: "system" | "dark" | "light";
  sync: SyncStatus;
  robot: RobotStatus;
  queue: QueueSummary;
}

export interface LogRow {
  id: string;
  name: string;
  sizeBytes: number;
  md5: string | null;
  createdTime: string;
  logTimeUtc: string | null;
  sortTime: string;
  kind: Kind;
  event: string | null;
  matchLabel: string | null;
  tags: string[];
  notes: string;
  uploaderName: string | null;
  uploaderEmail: string | null;
  canTrash: boolean;
  canEdit: boolean;
  controller: Controller;
  source: Source;
  webLink: string | null;
}

export interface LogFilter {
  text?: string;
  event?: string;
  kind?: string;
  controller?: string;
  tag?: string;
  uploader?: string;
  dateFrom?: string;
  dateTo?: string;
  sort?: SortKey;
  desc?: boolean;
  limit?: number;
  offset?: number;
}

export interface QueryResult {
  total: number;
  rows: LogRow[];
  catalogSize: number;
  elapsedUs: number;
}

export interface Facet {
  value: string;
  count: number;
}

export interface Facets {
  events: Facet[];
  tags: Facet[];
  uploaders: Facet[];
}

export interface MetaEdit {
  kind: Kind;
  event: string | null;
  matchLabel: string | null;
  tags: string[];
  notes: string;
  controller: Controller;
}

export interface LogMeta {
  logTimeUtc: string | null;
  kind: Kind;
  event: string | null;
  matchLabel: string | null;
  tags: string[];
  notes: string;
  controller: Controller;
  source: Source;
}

export interface Job {
  id: string;
  name: string;
  size: number;
  md5: string;
  meta: LogMeta;
  state: JobState;
  attempts: number;
  nextAttemptMs: number;
  bytesSent: number;
  driveFileId: string | null;
  duplicateOf: string | null;
  error: string | null;
  createdAt: string;
  finishedAt: string | null;
}

export type QueueEvent =
  | { type: "changed"; job: Job }
  | { type: "progress"; jobId: string; bytesSent: number; size: number; bytesPerSec: number }
  | { type: "verified"; jobId: string; driveFileId: string };

export interface RobotLog {
  path: string;
  name: string;
  dir: string;
  size: number;
  mtime: number;
  status: RobotFileStatus;
  selected: boolean;
}

export interface Profile {
  controller: Controller;
  addresses: string[];
  username: string;
  /** "" when blank, "set" when a password exists (never the password itself). */
  password: string;
  logDirs: string[];
}

export interface ProfileOverride {
  address: string | null;
  username: string | null;
  password: string | null;
  logDirs: string[];
}

export interface AppConfig {
  folderId: string | null;
  folderName: string | null;
  teamNumber: number;
  controller: Controller;
  roborio: ProfileOverride;
  systemcore: ProfileOverride;
  advantagescopePath: string | null;
  stagingDir: string | null;
  cacheDir: string | null;
  autoPull: boolean;
  freeRobotSpace: boolean;
  skipTemp: boolean;
  parallelUploads: number;
  bandwidthLimitKbps: number;
  theme: "system" | "dark" | "light";
  watchDriverStation: boolean;
  firstRunDone: boolean;
}

export interface Location {
  id: string;
  name: string;
  kind: "shared_drive" | "my_drive" | "shared_with_me";
}

export interface BrowseFolder {
  id: string;
  name: string;
}

export interface ImportReport {
  queued: number;
  duplicates: number;
  skipped: string[];
}

export interface PullReport {
  copied: number;
  queued: number;
  duplicates: number;
  skipped: string[];
  freed: number;
}

export interface PullProgress {
  name: string;
  bytes: number;
  size: number;
  index: number;
  total: number;
}

export interface UsbVolume {
  path: string;
  name: string;
  logCount: number;
}

export interface CrawlStats {
  upserted: number;
  removed: number;
  full: boolean;
}

/** The message from a failed command (Rust errors arrive as strings). */
export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}

export const api = {
  status: () => invoke<Status>("get_status"),
  config: () => invoke<AppConfig>("get_config"),
  saveConfig: (config: AppConfig) => invoke<void>("save_config", { config }),
  finishFirstRun: (teamNumber: number, controller: Controller) => invoke<void>("finish_first_run", { teamNumber, controller }),
  signIn: () => invoke<void>("sign_in"),
  signOut: () => invoke<void>("sign_out"),
  startDemo: () => invoke<void>("start_demo"),
  browseLocations: () => invoke<Location[]>("browse_locations"),
  browseFolders: (parentId: string) => invoke<BrowseFolder[]>("browse_folders", { parentId }),
  chooseFolder: (input: string) => invoke<void>("choose_folder", { input }),
  queryLogs: (filter: LogFilter) => invoke<QueryResult>("query_logs", { filter }),
  facets: () => invoke<Facets>("catalog_facets"),
  getLog: (id: string) => invoke<LogRow | null>("get_log", { id }),
  editLog: (id: string, edit: MetaEdit) => invoke<LogRow>("edit_log", { id, edit }),
  trashLog: (id: string) => invoke<void>("trash_log", { id }),
  openLog: (id: string) => invoke<{ path: string; with: "advantagescope" | "default_app" }>("open_log", { id }),
  revealLog: (id: string) => invoke<string>("reveal_log", { id }),
  syncNow: () => invoke<CrawlStats>("sync_now"),
  openLogsFolder: () => invoke<void>("open_logs_folder"),
  takeNewCrashReport: () => invoke<string | null>("take_new_crash_report"),
  frontendReady: () => invoke<boolean>("frontend_ready"),
  smokeReport: (steps: { name: string; ok: boolean; detail?: string }[]) => invoke<void>("smoke_report", { steps }),
  robotStatus: () => invoke<RobotStatus>("robot_status"),
  robotProfile: (controller?: Controller) => invoke<Profile>("robot_profile", { controller }),
  setController: (controller: Controller) => invoke<RobotStatus>("set_controller", { controller }),
  scanRobot: (refresh: boolean) => invoke<RobotLog[]>("scan_robot", { refresh }),
  pullRobot: (paths?: string[]) => invoke<void>("pull_robot", { paths }),
  listJobs: () => invoke<Job[]>("list_jobs"),
  pauseAll: () => invoke<void>("pause_all"),
  resumeAll: () => invoke<void>("resume_all"),
  pauseJob: (id: string) => invoke<Job>("pause_job", { id }),
  resumeJob: (id: string) => invoke<Job>("resume_job", { id }),
  cancelJob: (id: string) => invoke<Job>("cancel_job", { id }),
  clearFinished: () => invoke<number>("clear_finished"),
  setBandwidth: (kbps: number) => invoke<void>("set_bandwidth", { kbps }),
  setParallel: (n: number) => invoke<void>("set_parallel", { n }),
  importPaths: (paths: string[], source: Source) => invoke<ImportReport>("import_paths", { paths, source }),
  usbVolumes: () => invoke<UsbVolume[]>("usb_volumes"),
  dsFolders: () => invoke<string[]>("ds_folders"),
};

export type AppEvent =
  | "status-changed"
  | "catalog-changed"
  | "sync-state"
  | "queue-event"
  | "robot-status"
  | "robot-files"
  | "pull-progress"
  | "pull-done"
  | "pull-error"
  | "ds-offer";

export function on<T>(event: AppEvent, handler: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(event, (e) => handler(e.payload));
}
