import { ConflictReview } from "./components/ConflictReview";
import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { Download } from "lucide-react";
import { api, errorText, on, PullReport, QueueEvent, Status } from "./api";
import { Rail, View } from "./components/Rail";
import { StatusBar } from "./components/StatusBar";
import { Toasts, useToasts } from "./components/Toasts";
import { plural } from "./format";
import { useUpdater } from "./updater";
import { FirstRun } from "./views/FirstRun";
import { LogsView } from "./views/LogsView";
import { QueueView } from "./views/QueueView";
import { RobotView } from "./views/RobotView";
import { SettingsView } from "./views/SettingsView";

const views: View[] = ["logs", "robot", "queue", "settings"];

/** The smoke driver clicks through the app once per run, however often the ready effect re-runs. */
let smokeDriverStarted = false;

function useTheme(theme: Status["theme"] | undefined) {
  useEffect(() => {
    const root = document.documentElement;
    const media = window.matchMedia("(prefers-color-scheme: light)");
    const apply = () => {
      root.dataset.theme = theme === "light" || (theme === "system" && media.matches) ? "light" : "dark";
    };
    apply();
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [theme]);
}

export default function App() {
  const [status, setStatus] = useState<Status | null>(null);
  const [view, setView] = useState<View>("logs");
  const [dropping, setDropping] = useState(false);
  const [uploadRate, setUploadRate] = useState(0);
  const rates = useRef<Record<string, { rate: number; at: number }>>({});
  const toasts = useToasts();
  const updater = useUpdater(!!status && !status.demo);
  const refreshTimer = useRef<number | null>(null);

  const refresh = useCallback(() => {
    api.status().then(setStatus).catch(() => {});
  }, []);
  // Many events arrive in bursts (a queue of uploads); coalesce status reads.
  const refreshSoon = useCallback(() => {
    if (refreshTimer.current != null) return;
    refreshTimer.current = window.setTimeout(() => {
      refreshTimer.current = null;
      refresh();
    }, 120);
  }, [refresh]);

  useTheme(status?.theme);

  useEffect(() => {
    refresh();
    const uns = [
      on("status-changed", refreshSoon),
      on("robot-status", refreshSoon),
      on("sync-state", refreshSoon),
      on("catalog-changed", refreshSoon),
      on<QueueEvent>("queue-event", (e) => {
        if (e.type === "progress") {
          rates.current[e.jobId] = { rate: e.bytesPerSec, at: Date.now() };
        } else {
          if (e.type === "changed" && e.job.state !== "uploading") delete rates.current[e.job.id];
          refreshSoon();
        }
      }),
      on<PullReport>("pull-done", (r) => {
        refreshSoon();
        const skipped = r.skipped.length ? ` ${r.skipped.length} skipped: ${r.skipped[0]}${r.skipped.length > 1 ? ", and more" : ""}.` : "";
        if (r.copied === 0 && r.skipped.length === 0) toasts.info("Nothing new on the robot.");
        else if (r.copied === 0) toasts.error(`Nothing pulled.${skipped}`);
        else toasts.done(`${plural(r.copied, "log")} off the robot.${r.duplicates ? ` ${r.duplicates} already queued or verified.` : ""}${r.queued ? " Saved locally." : ""}${skipped}`);
      }),
      on<string>("pull-error", (e) => {
        refreshSoon();
        toasts.error(e);
      }),
      on<string[]>("ds-offer", (paths) =>
        toasts.info(`${plural(paths.length, "new Driver Station log")}. Import ${paths.length === 1 ? "it" : "them"}?`, {
          label: "Upload",
          run: () =>
            api
              .importPaths(paths, "driver_station")
              .then((r) => toasts.done(r.queued ? `${plural(r.queued, "log")} queued.` : "Already queued or verified."))
              .catch((e) => toasts.error(errorText(e))),
        }),
      ),
    ];
    const t = window.setInterval(() => {
      const now = Date.now();
      const live = Object.values(rates.current).filter((r) => now - r.at < 2500);
      setUploadRate(live.reduce((s, r) => s + r.rate, 0));
    }, 500);
    const poll = window.setInterval(refresh, 5000);
    return () => {
      uns.forEach((u) => void u.then((f) => f()));
      window.clearInterval(t);
      window.clearInterval(poll);
    };
  }, [refresh, refreshSoon, toasts]);

  // Tell Rust the UI is up; in a CI smoke run, click through the screens.
  useEffect(() => {
    api
      .frontendReady()
      .then((smoke) => {
        // `toasts` changes whenever one appears, which re-runs this effect: start the driver once.
        if (smoke) {
          if (!smokeDriverStarted) {
            smokeDriverStarted = true;
            void import("./smokeDriver").then((m) => m.runSmokeUi(setView));
          }
        } else
          api.takeNewCrashReport().then((p) => {
            if (p) toasts.info("Flash Freeze closed unexpectedly last time. A crash report is in the app logs.", { label: "Open logs", run: () => void api.openLogsFolder() });
          });
      })
      .catch(() => {});
  }, [toasts]);

  // Drag and drop .wpilog files (or folders) anywhere on the window.
  useEffect(() => {
    const un = getCurrentWebview().onDragDropEvent((e) => {
      const p = e.payload;
      if (p.type === "enter" || p.type === "over") setDropping(true);
      else if (p.type === "leave") setDropping(false);
      else if (p.type === "drop") {
        setDropping(false);
        if (!p.paths.length) return;
        api
          .importPaths(p.paths, "manual")
          .then((r) => {
            if (r.queued) toasts.done(`${plural(r.queued, "log")} queued for the workspace.${r.duplicates ? ` ${r.duplicates} already there.` : ""}`);
            else if (r.duplicates) toasts.info("Already queued or verified.");
            else toasts.info("No .wpilog files in that drop.");
          })
          .catch((err) => toasts.error(errorText(err)));
      }
    });
    return () => void un.then((f) => f());
  }, [toasts]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && /^[1-4]$/.test(e.key)) {
        e.preventDefault();
        setView(views[Number(e.key) - 1]);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  if (!status) return null;

  if (!status.libraryOpen || !status.firstRunDone) {
    return (
      <>
        <FirstRun status={status} toasts={toasts} />
        <Toasts state={toasts} />
      </>
    );
  }

  const queueCount = status.queue.active + status.queue.waiting + status.queue.failed;
  return (
    <div className="shell">
      <Rail view={view} onView={setView} queueCount={queueCount} robotNew={status.robot.newCount ?? 0} demo={status.demo} version={status.version} who={status.displayName} />
      <StatusBar status={status} uploadRate={uploadRate} onView={setView} />
      <main className="main" key={status.folderId + status.displayName}>
        <ConflictReview toasts={toasts} />
        {updater.version && view !== "settings" && (
          <div className="banner">
            <Download size={16} aria-hidden="true" /> Flash Freeze {updater.version} is ready.
            <button className="link" onClick={() => setView("settings")}>
              Install it from Settings
            </button>
          </div>
        )}
        {view === "logs" && <LogsView toasts={toasts} onView={setView} />}
        {view === "robot" && <RobotView status={status.robot} toasts={toasts} />}
        {view === "queue" && <QueueView status={status} toasts={toasts} />}
        {view === "settings" && <SettingsView status={status} toasts={toasts} updater={updater} />}
      </main>
      {dropping && (
        <div className="drop" aria-hidden="true">
          <div className="drop__card">
            <strong className="section-title">Drop to import</strong>
            <span className="muted">.wpilog files or folders. The same log twice is stored once.</span>
          </div>
        </div>
      )}
      <Toasts state={toasts} />
    </div>
  );
}
