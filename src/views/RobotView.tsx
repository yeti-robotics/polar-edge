import { useCallback, useEffect, useState } from "react";
import { Cable, Download, RefreshCw, TriangleAlert, Usb, Wifi } from "lucide-react";
import { api, Controller, errorText, on, Profile, PullProgress, RobotLog, RobotStatus } from "../api";
import { Mascot } from "../components/Brand";
import { PageHeader } from "../components/PageHeader";
import { Primary } from "../components/Primary";
import { Spinner } from "../components/Spinner";
import { Swatch } from "../components/Swatch";
import type { ToastApi } from "../components/Toasts";
import { bytes, controllerLabel, plural } from "../format";

const stateLabel: Record<RobotLog["status"], string> = {
  new: "New",
  pulled: "Already pulled",
  in_drive: "In Drive",
  writing: "Still being written",
  temp: "Temporary file",
};

function Cables({ controller }: { controller: Controller }) {
  const sc = controller === "systemcore";
  return (
    <div className="cables">
      <div className="cable edge">
        <strong>
          <Cable size={16} aria-hidden="true" /> Ethernet
        </strong>
        <span>From this laptop to the {sc ? "Systemcore" : "radio or roboRIO"}. Works in the pits.</span>
      </div>
      <div className="cable edge">
        <strong>
          <Usb size={16} aria-hidden="true" /> USB
        </strong>
        <span>{sc ? "USB-C from this laptop to the Systemcore." : "USB-B from this laptop to the roboRIO."}</span>
      </div>
      {sc && (
        <div className="cable edge">
          <strong>
            <Wifi size={16} aria-hidden="true" /> Its own Wi-Fi
          </strong>
          <span>In the shop, join the Systemcore's access point.</span>
        </div>
      )}
    </div>
  );
}

export function RobotView({ status, toasts }: { status: RobotStatus; toasts: ToastApi }) {
  const [files, setFiles] = useState<RobotLog[]>([]);
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [profile, setProfile] = useState<Profile | null>(null);
  const [scanning, setScanning] = useState(false);
  const [progress, setProgress] = useState<PullProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const ctl = controllerLabel(status.controller);

  const refreshList = useCallback(async (scan: boolean) => {
    if (scan) setScanning(true);
    try {
      const list = await api.scanRobot(scan);
      setFiles(list);
      setChosen(new Set(list.filter((l) => l.selected).map((l) => l.path)));
      setError(null);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setScanning(false);
    }
  }, []);

  useEffect(() => {
    void refreshList(false);
    const uns = [
      on("robot-files", () => void refreshList(false)),
      on<PullProgress>("pull-progress", setProgress),
      on("pull-done", () => setProgress(null)),
      on("pull-error", () => setProgress(null)),
    ];
    return () => uns.forEach((u) => void u.then((f) => f()));
  }, [refreshList]);

  useEffect(() => {
    api.robotProfile(status.controller).then(setProfile).catch(() => setProfile(null));
  }, [status.controller]);

  const toggle = async (c: Controller) => {
    if (c === status.controller) return;
    setFiles([]);
    try {
      await api.setController(c);
    } catch (e) {
      toasts.error(errorText(e));
    }
  };

  const pull = async () => {
    try {
      const all = files.filter((f) => f.status === "new").map((f) => f.path);
      const pick = [...chosen];
      await api.pullRobot(pick.length === all.length ? undefined : pick);
    } catch (e) {
      toasts.error(errorText(e));
    }
  };

  const newCount = files.filter((f) => f.status === "new").length;
  const found = status.state === "found";
  const pickCount = chosen.size;
  const fraction = progress ? (progress.index + (progress.size ? progress.bytes / progress.size : 0)) / Math.max(1, progress.total) : 0;

  return (
    <div className="page">
      <PageHeader
        title="Robot"
        meta={found ? <span className="mono">{status.address}</span> : undefined}
        actions={
          <div className="segmented" role="radiogroup" aria-label="Control system">
            {(["roborio", "systemcore"] as Controller[]).map((c) => (
              <button key={c} role="radio" aria-checked={status.controller === c} onClick={() => toggle(c)}>
                {controllerLabel(c)}
              </button>
            ))}
          </div>
        }
      />
      <div className="page__body robot">
        {found ? (
          <section className="card connect" aria-live="polite">
            <div className="connect__text">
              <span className="connect__eyebrow">
                <span className="dot dot--on" aria-hidden="true" /> <span className="mono">{status.address}</span>
              </span>
              <h2 className="poster">
                {ctl} found
                <span className="poster__accent">{status.newCount ? plural(status.newCount, "new log") : "Nothing new"}</span>
              </h2>
              <p>{status.newCount ? "Pull them? Each one copies here, then uploads while the next one copies." : "Every log on the robot is already pulled or in Drive."}</p>
            </div>
            <div className="connect__actions">
              <Primary disabled={status.pulling || pickCount === 0} onClick={pull} icon={<Download size={18} strokeWidth={2.25} />}>
                {status.pulling ? "Pulling" : pickCount && pickCount !== newCount ? `Pull ${pickCount} selected` : "Pull new logs"}
              </Primary>
              <button className="btn btn--quiet btn--small" disabled={scanning || status.pulling} onClick={() => refreshList(true)}>
                {scanning ? <Spinner label="Checking the robot" /> : <RefreshCw size={14} aria-hidden="true" />} Check again
              </button>
            </div>
            {progress && (
              <div className="pull-progress">
                <div className="pull-progress__label">
                  <span className="mono">{progress.name}</span>
                  <span className="num faint">
                    {progress.index + 1} of {progress.total}, {bytes(progress.bytes)} of {bytes(progress.size)}
                  </span>
                </div>
                <Swatch value={fraction} label="Pull progress" />
              </div>
            )}
          </section>
        ) : status.state === "searching" ? (
          <section className="card connect" aria-live="polite">
            <div className="connect__text">
              <span className="connect__eyebrow">
                <Spinner label="Looking for the robot" /> Checking every few seconds
              </span>
              <h2 className="poster">
                Looking for the <span className="poster__accent">{ctl}</span>
              </h2>
            </div>
          </section>
        ) : (
          <>
            <div className="empty" aria-live="polite">
              <Mascot />
              <div className="empty__body">
                <h2 className="poster">
                  Can't reach <span className="poster__accent">the {ctl}</span>
                </h2>
                <p>On the field? The radio blocks this. Plug in over ethernet or USB in the pits.</p>
                <p className="faint">Wrong robot? Flip the switch above to {status.controller === "roborio" ? "Systemcore" : "roboRIO"}.</p>
              </div>
            </div>
            {status.message && status.message.includes("refused") && (
              <p className="notice edge">
                <TriangleAlert size={16} aria-hidden="true" /> {status.message}
              </p>
            )}
            <Cables controller={status.controller} />
          </>
        )}

        {error && found && <p className="notice edge">{error}</p>}

        {files.length > 0 && (
          <section aria-label="Logs on the robot" className="settings__section">
            <h2 className="section-title">
              On the robot <span className="faint num">{files.length}</span>
            </h2>
            <ul className="list-card">
              {files.map((f) => {
                const pickable = f.status === "new";
                return (
                  <li key={f.path} className="robot-file">
                    <label className="check">
                      <input
                        type="checkbox"
                        disabled={!pickable || status.pulling}
                        checked={chosen.has(f.path)}
                        aria-label={`Pull ${f.name}`}
                        onChange={(e) => {
                          const next = new Set(chosen);
                          if (e.target.checked) next.add(f.path);
                          else next.delete(f.path);
                          setChosen(next);
                        }}
                      />
                    </label>
                    <span className="robot-file__name mono" title={f.path}>
                      {f.name}
                    </span>
                    <span className="robot-file__dir mono faint">{f.dir}</span>
                    <span className="num robot-file__size">{bytes(f.size)}</span>
                    <span className={`state state--${f.status === "new" ? "new" : "other"}`}>{stateLabel[f.status]}</span>
                  </li>
                );
              })}
            </ul>
          </section>
        )}
        {found && files.length === 0 && !scanning && <p className="muted">No .wpilog files in the {ctl}'s log folders.</p>}

        {profile && (
          <details className="profile">
            <summary>
              {ctl} connection: user <span className="mono">{profile.username}</span>, {plural(profile.logDirs.length, "log folder")}
            </summary>
            <dl className="facts">
              <dt>Addresses</dt>
              <dd className="mono">{profile.addresses.join("  ")}</dd>
              <dt>Log folders</dt>
              <dd className="mono">{profile.logDirs.join("  ")}</dd>
              <dt>Login</dt>
              <dd>
                <span className="mono">{profile.username}</span> {profile.password ? "with a password" : "with no password"}
              </dd>
            </dl>
            <p className="faint" style={{ margin: "12px 0 0" }}>
              Change these in Settings.
            </p>
          </details>
        )}
      </div>
    </div>
  );
}
