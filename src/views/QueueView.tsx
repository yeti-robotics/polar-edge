import { useCallback, useEffect, useRef, useState } from "react";
import { Ban, FolderInput, Pause, Play, RotateCcw, Snowflake, TriangleAlert, Usb, X } from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { api, errorText, Job, on, QueueEvent, Status, UsbVolume } from "../api";
import { Mascot } from "../components/Brand";
import { PageHeader } from "../components/PageHeader";
import { Swatch } from "../components/Swatch";
import type { ToastApi } from "../components/Toasts";
import { bytes, plural, sourceLabel, speed } from "../format";

const LIMITS = [
  { kbps: 0, label: "No limit" },
  { kbps: 5000, label: "5 MB/s" },
  { kbps: 2000, label: "2 MB/s" },
  { kbps: 1000, label: "1 MB/s" },
  { kbps: 500, label: "500 KB/s" },
  { kbps: 250, label: "250 KB/s" },
];

function stateText(j: Job, rate: number): string {
  switch (j.state) {
    case "queued":
      if (j.nextAttemptMs > Date.now()) return `Retrying in ${Math.ceil((j.nextAttemptMs - Date.now()) / 1000)}s`;
      return j.bytesSent > 0 ? "Waiting. Picks up where it left off." : "Waiting";
    case "uploading":
      return rate ? `Uploading  ${speed(rate)}` : "Uploading";
    case "verifying":
      return "Checking Drive's copy";
    case "done":
      return "Stored in Drive. Verified.";
    case "duplicate":
      return "Already in Drive. Skipped.";
    case "failed":
      return "Needs a look";
    case "paused":
      return "Paused. Picks up where it left off.";
    case "cancelled":
      return "Cancelled";
  }
}

export function QueueView({ status, toasts }: { status: Status; toasts: ToastApi }) {
  const [jobs, setJobs] = useState<Job[]>([]);
  const [progress, setProgress] = useState<Record<string, { sent: number; rate: number }>>({});
  const [freezing, setFreezing] = useState<Set<string>>(new Set());
  const [usb, setUsb] = useState<UsbVolume[]>([]);
  const [limit, setLimit] = useState<number | null>(null);
  const [parallel, setParallel] = useState<number | null>(null);
  const [, tick] = useState(0);
  const timers = useRef<number[]>([]);

  const reload = useCallback(() => {
    api.listJobs().then(setJobs).catch(() => {});
  }, []);

  useEffect(() => {
    reload();
    api.config().then((c) => {
      setLimit(c.bandwidthLimitKbps);
      setParallel(c.parallelUploads);
    });
    api.usbVolumes().then(setUsb).catch(() => {});
    const t = window.setInterval(() => tick((n) => n + 1), 1000);
    const un = on<QueueEvent>("queue-event", (e) => {
      if (e.type === "changed") {
        setJobs((js) => {
          const i = js.findIndex((j) => j.id === e.job.id);
          if (i < 0) return [e.job, ...js];
          const next = js.slice();
          next[i] = e.job;
          return next;
        });
      } else if (e.type === "progress") {
        setProgress((p) => ({ ...p, [e.jobId]: { sent: e.bytesSent, rate: e.bytesPerSec } }));
      } else if (e.type === "verified") {
        setFreezing((s) => new Set(s).add(e.jobId));
        const id = window.setTimeout(() => setFreezing((s) => {
          const n = new Set(s);
          n.delete(e.jobId);
          return n;
        }), 900);
        timers.current.push(id);
      }
    });
    return () => {
      window.clearInterval(t);
      timers.current.forEach((id) => window.clearTimeout(id));
      void un.then((f) => f());
    };
  }, [reload]);

  const act = async (fn: () => Promise<unknown>) => {
    try {
      await fn();
    } catch (e) {
      toasts.error(errorText(e));
    }
  };

  const importFrom = async (paths: string[], source: "usb" | "folder") => {
    try {
      const r = await api.importPaths(paths, source);
      toasts.done(
        (r.queued ? `${plural(r.queued, "log")} queued.${r.duplicates ? ` ${r.duplicates} already in Drive.` : ""}` : r.duplicates ? "Those logs are already in Drive." : "No .wpilog files found there.") +
          (r.skipped.length ? ` ${r.skipped.length} skipped: ${r.skipped[0]}.` : ""),
      );
    } catch (e) {
      toasts.error(errorText(e));
    }
  };

  const pickFolder = async () => {
    const picked = await openDialog({ directory: true, multiple: true, title: "Import logs from a folder" });
    if (picked) await importFrom(Array.isArray(picked) ? picked : [picked], "folder");
  };

  const active = jobs.filter((j) => !["done", "duplicate", "cancelled"].includes(j.state));
  const finished = jobs.filter((j) => ["done", "duplicate", "cancelled"].includes(j.state));
  const paused = status.queue.paused;

  return (
    <div className="page">
      <PageHeader
        title="Queue"
        meta={active.length ? <span className="num">{plural(active.length, "upload")} left, {bytes(status.queue.bytesLeft)}</span> : "Nothing waiting"}
        actions={
          <>
            <label className="inline-field">
              <span className="field__label">Limit</span>
              <select
                className="select"
                value={limit ?? 0}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  setLimit(v);
                  void act(() => api.setBandwidth(v));
                }}
              >
                {LIMITS.map((l) => (
                  <option key={l.kbps} value={l.kbps}>
                    {l.label}
                  </option>
                ))}
              </select>
            </label>
            <label className="inline-field">
              <span className="field__label">At once</span>
              <select
                className="select num"
                value={parallel ?? 2}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  setParallel(v);
                  void act(() => api.setParallel(v));
                }}
              >
                {[1, 2, 3, 4, 6, 8].map((n) => (
                  <option key={n} value={n}>
                    {n}
                  </option>
                ))}
              </select>
            </label>
            <button className="btn" onClick={() => act(paused ? api.resumeAll : api.pauseAll)}>
              {paused ? <Play size={16} aria-hidden="true" /> : <Pause size={16} aria-hidden="true" />}
              {paused ? "Resume all" : "Pause all"}
            </button>
          </>
        }
      />
      {paused && active.length > 0 && <div className="banner">Uploads paused. They pick up where they left off.</div>}
      <div className="page__body queue">
        <div className="sources btn-row">
          <button className="btn" onClick={pickFolder}>
            <FolderInput size={16} aria-hidden="true" /> Import a folder
          </button>
          {usb.map((v) => (
            <button key={v.path} className="btn" onClick={() => importFrom([v.path], "usb")}>
              <Usb size={16} aria-hidden="true" /> {v.name}: {plural(v.logCount, "log")}
            </button>
          ))}
          <span className="faint">Or drop .wpilog files anywhere on this window.</span>
        </div>

        {jobs.length === 0 ? (
          <div className="empty">
            <Mascot />
            <div className="empty__body">
              <h2 className="poster">
                Queue's <span className="poster__accent">clear</span>
              </h2>
              <p>Pulled and imported logs line up here, upload a few at a time, and freeze once Drive's checksum matches.</p>
            </div>
          </div>
        ) : (
          <>
            <ul className="jobs" aria-label="Uploads">
              {active.map((j) => (
                <JobRow key={j.id} job={j} live={progress[j.id]} freezing={false} onAct={act} />
              ))}
            </ul>
            {finished.length > 0 && (
              <>
                <div className="jobs__divider">
                  <h2 className="section-title">Done</h2>
                  <button className="btn btn--quiet btn--small" onClick={() => act(async () => { await api.clearFinished(); reload(); })}>
                    Clear finished
                  </button>
                </div>
                <ul className="jobs jobs--done" aria-label="Finished uploads">
                  {finished.slice(0, 200).map((j) => (
                    <JobRow key={j.id} job={j} live={progress[j.id]} freezing={freezing.has(j.id)} onAct={act} />
                  ))}
                </ul>
              </>
            )}
          </>
        )}
      </div>
    </div>
  );
}

function JobRow({ job: j, live, freezing, onAct }: { job: Job; live?: { sent: number; rate: number }; freezing: boolean; onAct: (fn: () => Promise<unknown>) => void }) {
  const sent = j.state === "done" ? j.size : Math.max(j.bytesSent, live?.sent ?? 0);
  const frac = j.size ? Math.min(1, sent / j.size) : j.state === "done" ? 1 : 0;
  const rate = j.state === "uploading" ? live?.rate ?? 0 : 0;
  const done = j.state === "done";
  const cls = done ? (freezing ? "is-freezing" : "is-frozen") : "";
  return (
    <li className={`job job--${j.state} ${cls}`}>
      <div className="job__main">
        <span className="job__name mono" title={j.name}>
          {j.name}
        </span>
        <span className="job__meta faint">
          {sourceLabel(j.meta.source)}
          {j.meta.event ? `, ${j.meta.event}${j.meta.matchLabel ? ` ${j.meta.matchLabel}` : ""}` : ""}
        </span>
      </div>
      <div className="job__bar">
        {j.state !== "duplicate" && j.state !== "cancelled" && <Swatch value={frac} label={`${j.name} progress`} />}
        <span className="job__state">
          {done && <Snowflake size={14} aria-hidden="true" />}
          {j.state === "failed" && <TriangleAlert size={14} aria-hidden="true" />}
          {j.state === "duplicate" && <Ban size={14} aria-hidden="true" />}
          <span className="num">{stateText(j, rate)}</span>
        </span>
        {j.error && j.state !== "done" && <span className="job__error">{j.error}</span>}
      </div>
      <span className="job__size num">{j.state === "uploading" || j.state === "queued" || j.state === "paused" ? `${bytes(sent)} of ${bytes(j.size)}` : bytes(j.size)}</span>
      <div className="job__actions">
        {(j.state === "queued" || j.state === "uploading") && (
          <button className="btn btn--quiet btn--icon btn--small" aria-label={`Pause ${j.name}`} title="Pause" onClick={() => onAct(() => api.pauseJob(j.id))}>
            <Pause size={14} aria-hidden="true" />
          </button>
        )}
        {(j.state === "paused" || j.state === "failed") && (
          <button className="btn btn--quiet btn--icon btn--small" aria-label={`${j.state === "failed" ? "Retry" : "Resume"} ${j.name}`} title={j.state === "failed" ? "Retry" : "Resume"} onClick={() => onAct(() => api.resumeJob(j.id))}>
            {j.state === "failed" ? <RotateCcw size={14} aria-hidden="true" /> : <Play size={14} aria-hidden="true" />}
          </button>
        )}
        {!["done", "duplicate", "cancelled"].includes(j.state) && (
          <button className="btn btn--quiet btn--icon btn--small" aria-label={`Cancel ${j.name}`} title="Cancel" onClick={() => onAct(() => api.cancelJob(j.id))}>
            <X size={14} aria-hidden="true" />
          </button>
        )}
      </div>
    </li>
  );
}
