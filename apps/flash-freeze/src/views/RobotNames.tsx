import { useCallback, useEffect, useRef, useState } from "react";
import { Plus, X } from "lucide-react";
import { api, errorText, on, RobotEntry, ScanInfo } from "../api";
import { Primary } from "../components/Primary";
import { Swatch } from "../components/Swatch";
import type { ToastApi } from "../components/Toasts";
import { plural } from "../format";

/** One line of the names list. `found` rows came from the logs and have no name yet. */
interface Row extends RobotEntry {
  /** Logs in the catalog that carry this serial. */
  logs: number;
  found: boolean;
}

const toEntries = (rows: Row[]): RobotEntry[] =>
  // A serial seen in the logs but never named isn't an entry: it stays out of the file.
  rows.filter((r) => !(r.found && !r.name.trim())).map(({ serial, name }) => ({ serial, name }));

/**
 * Which robot a controller serial number is. Saved to Drive (`.flash-freeze/robots.txt`
 * inside the logs folder), not to this computer, so the whole team sees the same names.
 */
export function RobotNamesCard({ toasts, libraryOpen }: { toasts: ToastApi; libraryOpen: boolean }) {
  const [rows, setRows] = useState<Row[] | null>(null);
  const [saved, setSaved] = useState("");
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const load = useCallback(async () => {
    if (!libraryOpen) return;
    try {
      const [map, facets] = await Promise.all([api.robotMap(true), api.facets()]);
      const counts = new Map(facets.serials.map((f) => [f.value, f.count]));
      const named: Row[] = map.robots.map((r) => ({ ...r, logs: counts.get(r.serial) ?? 0, found: false }));
      const unnamed: Row[] = facets.serials
        .filter((f) => !map.robots.some((r) => r.serial === f.value))
        .map((f) => ({ serial: f.value, name: "", logs: f.count, found: true }));
      const all = [...named, ...unnamed];
      setRows(all);
      setSaved(JSON.stringify(toEntries(all)));
      setLoadError(null);
    } catch (e) {
      setLoadError(errorText(e));
    }
  }, [libraryOpen]);

  useEffect(() => {
    void load();
  }, [load]);

  const dirty = rows !== null && JSON.stringify(toEntries(rows)) !== saved;
  // New robots turn up as logs are scanned or uploaded. Pick them up, but never over unsaved typing.
  const dirtyRef = useRef(false);
  dirtyRef.current = dirty;
  useEffect(() => {
    const un = on("catalog-changed", () => {
      if (!dirtyRef.current) void load();
    });
    return () => void un.then((f) => f());
  }, [load]);

  if (!libraryOpen) return null;

  const edit = (i: number, patch: Partial<Row>) => setRows((rs) => rs && rs.map((r, j) => (j === i ? { ...r, ...patch } : r)));

  const save = async () => {
    if (!rows) return;
    setSaving(true);
    try {
      const map = await api.saveRobotMap(toEntries(rows));
      toasts.done(`Robot names saved to Drive. ${plural(map.robots.length, "robot")} named.`);
      await load();
    } catch (e) {
      toasts.error(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="card settings__section" aria-label="Robots">
      <h2 className="section-title">Robots</h2>
      <p className="faint">
        Each roboRIO or Systemcore logs its serial number. Name them here and the Logs list shows which robot a log came from. The names are kept in Drive, in
        <span className="mono"> .flash-freeze/robots.txt</span> inside the logs folder, so everyone on the team sees the same ones.
      </p>
      {loadError && <p className="notice">Couldn't read the robot names: {loadError}</p>}
      {rows && rows.length === 0 && <p className="faint">No serial numbers yet. They appear here once logs that record one are uploaded or scanned.</p>}
      {rows && rows.length > 0 && (
        <div className="robots" role="group" aria-label="Robot names">
          <div className="robots__head" aria-hidden="true">
            <span>Serial number</span>
            <span>Robot name</span>
            <span />
          </div>
          {rows.map((r, i) => (
            <div className="robots__row" key={i}>
              <label className="field">
                <span className="sr-only">Serial number</span>
                <input
                  className="input mono"
                  value={r.serial}
                  readOnly={r.found}
                  placeholder="03260A73"
                  spellCheck={false}
                  onChange={(e) => edit(i, { serial: e.target.value })}
                />
                {r.logs > 0 && <span className="field__hint num">{plural(r.logs, "log")}</span>}
              </label>
              <label className="field">
                <span className="sr-only">Name for {r.serial || "this robot"}</span>
                <input
                  className="input"
                  value={r.name}
                  maxLength={40}
                  placeholder={r.found ? "Name this robot" : "Hopper"}
                  onChange={(e) => edit(i, { name: e.target.value })}
                />
              </label>
              {r.found ? (
                <span />
              ) : (
                <button
                  className="btn btn--quiet btn--icon"
                  aria-label={`Remove ${r.name || r.serial || "this robot"}`}
                  onClick={() => setRows((rs) => rs && rs.filter((_, j) => j !== i))}
                >
                  <X size={16} aria-hidden="true" />
                </button>
              )}
            </div>
          ))}
        </div>
      )}
      <div className="btn-row">
        <button className="btn" onClick={() => setRows((rs) => [...(rs ?? []), { serial: "", name: "", logs: 0, found: false }])}>
          <Plus size={16} aria-hidden="true" /> Add a robot
        </button>
        <Primary small disabled={!dirty || saving} onClick={() => void save()}>
          {saving ? "Saving" : "Save robot names"}
        </Primary>
      </div>
    </section>
  );
}

/**
 * Logs are read for their Driver Station mode times and serial number as they
 * upload. This reads the ones that were already in Drive.
 */
export function ReadLogsCard({ toasts, libraryOpen }: { toasts: ToastApi; libraryOpen: boolean }) {
  const [info, setInfo] = useState<ScanInfo | null>(null);
  const refresh = useCallback(() => {
    api.scanStatus().then(setInfo).catch(() => {});
  }, []);

  useEffect(() => {
    if (libraryOpen) refresh();
  }, [libraryOpen, refresh]);
  useEffect(() => {
    const un = on<Omit<ScanInfo, "unread">>("scan-state", (s) => {
      setInfo((prev) => ({ unread: { readable: 0, locked: 0 }, ...prev, ...s }));
      if (!s.running) refresh(); // the unread counts changed
    });
    return () => void un.then((f) => f());
  }, [refresh]);

  if (!libraryOpen || !info) return null;
  const { running, total, done, failed, unread } = info;
  const fraction = total ? (done + failed) / total : 0;

  const start = async () => {
    try {
      await api.startScan();
      setInfo({ ...info, running: true, total: unread.readable, done: 0, failed: 0, current: null, lastError: null });
    } catch (e) {
      toasts.error(errorText(e));
    }
  };

  return (
    <section className="card settings__section" aria-label="Read existing logs">
      <h2 className="section-title">Driver Station times and robots</h2>
      <p className="faint">
        New logs are read as they upload: how long the robot sat disabled, drove in auto, teleop or test, and which robot it was. Logs that were already in Drive
        before that need reading once. Each is downloaded, read, and the results saved to Drive for the whole team. Nothing is kept on this computer.
      </p>
      {running ? (
        <div className="pull-progress">
          <div className="pull-progress__label">
            <span className="mono">{info.current ?? "Starting"}</span>
            <span className="num faint">
              {done + failed} of {total}
            </span>
          </div>
          <Swatch value={fraction} label="Reading logs" />
        </div>
      ) : unread.readable > 0 ? (
        <p>
          <span className="num">{unread.readable.toLocaleString()}</span> {unread.readable === 1 ? "log hasn't" : "logs haven't"} been read yet.
        </p>
      ) : (
        <p>Every log you can edit has been read.</p>
      )}
      {!running && unread.locked > 0 && (
        <p className="faint">
          {plural(unread.locked, "more log")} can't be read from here because Drive doesn't let you edit {unread.locked === 1 ? "it" : "them"}. Someone with edit access can.
        </p>
      )}
      {failed > 0 && (
        <p className="notice">
          {plural(failed, "log")} couldn't be read{info.lastError ? `: ${info.lastError}` : ""}. Scanning again tries them again.
        </p>
      )}
      {!running && info.lastError && failed === 0 && <p className="notice">The scan stopped: {info.lastError}</p>}
      <div className="btn-row">
        {running ? (
          <button className="btn" onClick={() => void api.stopScan()}>
            Stop
          </button>
        ) : (
          <Primary small disabled={unread.readable === 0} onClick={() => void start()}>
            {unread.readable > 0 ? `Scan ${plural(unread.readable, "existing log")}` : "Scan existing logs"}
          </Primary>
        )}
      </div>
    </section>
  );
}
