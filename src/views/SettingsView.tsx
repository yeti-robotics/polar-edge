import { useEffect, useState } from "react";
import { FileText, FolderOpen, LogOut, RefreshCw } from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { api, AppConfig, Controller, errorText, Profile, ProfileOverride, Status } from "../api";
import { PageHeader } from "../components/PageHeader";
import { Primary } from "../components/Primary";
import type { ToastApi } from "../components/Toasts";
import { controllerLabel } from "../format";
import type { UpdaterState } from "../updater";
import { PickFolder } from "./FirstRun";
import { ReadLogsCard, RobotNamesCard } from "./RobotNames";

const SET = "\u0000set";

function ProfileFields({ c, value, defaults, onChange }: { c: Controller; value: ProfileOverride; defaults: Profile | null; onChange: (v: ProfileOverride) => void }) {
  const name = controllerLabel(c);
  return (
    <div className="settings__group" role="group" aria-label={`${name} connection`}>
      <h3 className="settings__group-title">{name} connection</h3>
      <label className="field">
        <span className="field__label">Robot address</span>
        <input className="input mono" value={value.address ?? ""} placeholder={defaults?.addresses[0] ?? ""} onChange={(e) => onChange({ ...value, address: e.target.value || null })} />
        <span className="field__hint">Tried first. Leave blank to use the defaults: {defaults?.addresses.join(", ")}.</span>
      </label>
      <div className="settings__row">
        <label className="field">
          <span className="field__label">Username</span>
          <input className="input mono" value={value.username ?? ""} placeholder={defaults?.username} onChange={(e) => onChange({ ...value, username: e.target.value || null })} />
        </label>
        <label className="field">
          <span className="field__label">Password</span>
          <input
            className="input mono"
            type="password"
            value={value.password === SET ? "" : (value.password ?? "")}
            placeholder={value.password === SET ? "Saved (type to change)" : defaults?.password ? "WPILib default" : "Blank (WPILib default)"}
            onChange={(e) => onChange({ ...value, password: e.target.value === "" ? (value.password === SET ? SET : null) : e.target.value })}
          />
        </label>
      </div>
      <label className="field">
        <span className="field__label">Log folders</span>
        <input
          className="input mono"
          value={value.logDirs.join(", ")}
          placeholder={defaults?.logDirs.join(", ")}
          onChange={(e) => onChange({ ...value, logDirs: e.target.value.split(",").map((s) => s.trim()).filter(Boolean) })}
        />
        <span className="field__hint">Comma separated, full paths on the robot. Blank uses the defaults.</span>
      </label>
    </div>
  );
}

export function SettingsView({ status, toasts, updater }: { status: Status; toasts: ToastApi; updater: UpdaterState }) {
  const [cfg, setCfg] = useState<AppConfig | null>(null);
  const [saved, setSaved] = useState<string>("");
  const [defaults, setDefaults] = useState<Record<string, Profile | null>>({});
  const [dsFolders, setDsFolders] = useState<string[]>([]);
  const [changingFolder, setChangingFolder] = useState(false);

  useEffect(() => {
    api.config().then((c) => {
      setCfg(c);
      setSaved(JSON.stringify(c));
    });
    api.dsFolders().then(setDsFolders).catch(() => {});
  }, []);

  useEffect(() => {
    // Defaults depend on the team number; ask Rust so the two never disagree.
    Promise.all([api.robotProfile("roborio"), api.robotProfile("systemcore")])
      .then(([r, s]) => setDefaults({ roborio: r, systemcore: s }))
      .catch(() => {});
  }, [status.teamNumber]);

  if (!cfg) return <div className="page" />;
  const dirty = JSON.stringify(cfg) !== saved;
  // Switching folders while uploads are waiting would leave them behind, so hold off.
  const queueBusy = status.queue.waiting + status.queue.active > 0;
  const set = (patch: Partial<AppConfig>) => setCfg({ ...cfg, ...patch });

  const save = async () => {
    try {
      await api.saveConfig(cfg);
      setSaved(JSON.stringify(cfg));
      toasts.done("Settings saved.");
    } catch (e) {
      toasts.error(errorText(e));
    }
  };

  const pick = async (key: "advantagescopePath" | "stagingDir" | "cacheDir", directory: boolean) => {
    const p = await openDialog({ directory, multiple: false, title: key === "advantagescopePath" ? "Find AdvantageScope" : "Pick a folder" });
    if (typeof p === "string") set({ [key]: p } as Partial<AppConfig>);
  };

  const checkUpdates = async () => {
    try {
      const r = await updater.checkNow();
      if (r === "current") toasts.info(`You're on the latest version (${status.version}).`);
    } catch (e) {
      toasts.error(`Couldn't check for updates: ${errorText(e)}`);
    }
  };

  return (
    <div className="page">
      <PageHeader
        title="Settings"
        meta={<span className="num">Version {status.version}</span>}
        actions={
          <Primary small disabled={!dirty} onClick={save}>
            Save settings
          </Primary>
        }
      />
      <div className="page__body settings">
        <section className="card settings__section">
          <h2 className="section-title">Drive</h2>
          <p>
            Logs folder: <strong>{status.folderName ?? "None"}</strong>
            {status.sharedDrive ? <span className="faint"> in a shared drive</span> : null}
          </p>
          <p className="faint">Signed in as {status.accountName ?? status.account ?? "nobody"}. Access to logs is membership in the shared drive.</p>
          {queueBusy && !status.demo && <p className="faint">Finish or clear the upload queue before changing the logs folder.</p>}
          {changingFolder && (
            <PickFolder
              toasts={toasts}
              lede={false}
              onChosen={() => {
                setChangingFolder(false);
                toasts.done("Logs folder changed.");
              }}
            />
          )}
          <div className="btn-row">
            {!status.demo && status.account && (
              <button className="btn" disabled={queueBusy && !changingFolder} onClick={() => setChangingFolder(!changingFolder)}>
                <FolderOpen size={16} aria-hidden="true" /> {changingFolder ? "Cancel" : "Change folder"}
              </button>
            )}
            <button className="btn" onClick={() => api.signOut().catch((e) => toasts.error(errorText(e)))}>
              <LogOut size={16} aria-hidden="true" /> {status.demo ? "Leave the demo" : "Sign out"}
            </button>
          </div>
        </section>

        <section className="card settings__section">
          <h2 className="section-title">Team and robot</h2>
          <div className="settings__row">
            <label className="field">
              <span className="field__label">Team number</span>
              <input className="input num" type="number" min={1} max={9999} value={cfg.teamNumber} onChange={(e) => set({ teamNumber: Number(e.target.value) || 0 })} />
            </label>
            <label className="field">
              <span className="field__label">Control system</span>
              <select className="select" value={cfg.controller} onChange={(e) => set({ controller: e.target.value as Controller })}>
                <option value="roborio">roboRIO (2026 and earlier)</option>
                <option value="systemcore">Systemcore (2027)</option>
              </select>
            </label>
          </div>
          <ProfileFields c="roborio" value={cfg.roborio} defaults={defaults.roborio ?? null} onChange={(v) => set({ roborio: v })} />
          <ProfileFields c="systemcore" value={cfg.systemcore} defaults={defaults.systemcore ?? null} onChange={(v) => set({ systemcore: v })} />
        </section>

        <RobotNamesCard toasts={toasts} libraryOpen={status.libraryOpen} />
        <ReadLogsCard toasts={toasts} libraryOpen={status.libraryOpen} />

        <section className="card settings__section">
          <h2 className="section-title">Pulling</h2>
          <label className="check">
            <input type="checkbox" checked={cfg.autoPull} onChange={(e) => set({ autoPull: e.target.checked })} />
            <span>
              Pull new logs as soon as the robot is found
              <span className="field__hint block">Handy in the pits: plug in, walk away.</span>
            </span>
          </label>
          <label className="check">
            <input type="checkbox" checked={cfg.skipTemp} onChange={(e) => set({ skipTemp: e.target.checked })} />
            <span>
              Skip temporary TBD files
              <span className="field__hint block">Leftovers the robot never named (FRC_TBD_ and WPILIB_TBD_).</span>
            </span>
          </label>
          <label className="check">
            <input type="checkbox" checked={cfg.freeRobotSpace} onChange={(e) => set({ freeRobotSpace: e.target.checked })} />
            <span>
              Free up robot space after upload
              <span className="field__hint block">Deletes a log on the robot only after Drive's checksum matches the copy, and only if the file hasn't changed since. Off by default.</span>
            </span>
          </label>
          {dsFolders.length > 0 && (
            <label className="check">
              <input type="checkbox" checked={cfg.watchDriverStation} onChange={(e) => set({ watchDriverStation: e.target.checked })} />
              <span>
                Offer new Driver Station logs
                <span className="field__hint block mono">{dsFolders.join(", ")}</span>
              </span>
            </label>
          )}
        </section>

        <section className="card settings__section">
          <h2 className="section-title">Uploads</h2>
          <div className="settings__row">
            <label className="field">
              <span className="field__label">Uploads at once</span>
              <input className="input num" type="number" min={1} max={8} value={cfg.parallelUploads} onChange={(e) => set({ parallelUploads: Number(e.target.value) || 1 })} />
            </label>
            <label className="field">
              <span className="field__label">Bandwidth limit, KB/s</span>
              <input className="input num" type="number" min={0} step={50} value={cfg.bandwidthLimitKbps} onChange={(e) => set({ bandwidthLimitKbps: Math.max(0, Number(e.target.value) || 0) })} />
              <span className="field__hint">0 means no limit. Turn it down on crowded venue wifi.</span>
            </label>
          </div>
        </section>

        <section className="card settings__section">
          <h2 className="section-title">Files</h2>
          {(
            [
              ["advantagescopePath", "AdvantageScope", false, "Found automatically, or opened with your default app for .wpilog files."],
              ["stagingDir", "Staging folder", true, "Where pulled logs wait for upload. Applies the next time the logs folder opens."],
              ["cacheDir", "Download cache", true, "Where opened logs are kept. Applies the next time the logs folder opens."],
            ] as const
          ).map(([key, label, dir, hint]) => {
            // The real folder in use right now, so "default" is never a mystery.
            const inUse = key === "cacheDir" ? status.cacheDir : key === "stagingDir" ? status.stagingDir : null;
            return (
              <div className="field" key={key}>
                <span className="field__label">{label}</span>
                <div className="path-row">
                  <input className="input mono" value={cfg[key] ?? ""} placeholder={inUse ?? "Default"} onChange={(e) => set({ [key]: e.target.value || null } as Partial<AppConfig>)} />
                  <button className="btn" onClick={() => pick(key, dir)}>
                    <FolderOpen size={16} aria-hidden="true" /> Choose
                  </button>
                </div>
                <span className="field__hint">{hint}</span>
                {inUse && <span className="field__hint block mono">In use: {inUse}</span>}
              </div>
            );
          })}
        </section>

        <section className="card settings__section settings__section--inline">
          <h2 className="section-title">Look</h2>
          <div className="segmented" role="radiogroup" aria-label="Theme">
            {(["system", "dark", "light"] as const).map((t) => (
              <button key={t} role="radio" aria-checked={cfg.theme === t} onClick={() => set({ theme: t })}>
                {t === "system" ? "Match system" : t === "dark" ? "Dark" : "Light"}
              </button>
            ))}
          </div>
        </section>

        <section className="card settings__section">
          <h2 className="section-title">Updates and logs</h2>
          <div className="btn-row">
            {updater.version ? (
              <button className="btn" disabled={updater.installing} onClick={() => updater.install().catch((e) => toasts.error(errorText(e)))}>
                {updater.installing ? `Installing ${updater.progress != null ? Math.round(updater.progress * 100) + "%" : ""}` : `Install ${updater.version} and restart`}
              </button>
            ) : (
              <button className="btn" disabled={updater.checking || status.demo} onClick={checkUpdates}>
                <RefreshCw size={16} aria-hidden="true" /> {updater.checking ? "Checking" : "Check for updates"}
              </button>
            )}
            <button className="btn" onClick={() => api.openLogsFolder().catch((e) => toasts.error(errorText(e)))}>
              <FileText size={16} aria-hidden="true" /> Open app logs
            </button>
          </div>
          <p className="faint">App logs and crash reports stay on this computer.</p>
        </section>
      </div>
    </div>
  );
}
