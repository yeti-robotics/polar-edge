import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, Controller, errorText, Status } from "../api";
import { Logo } from "../components/Brand";
import { Primary } from "../components/Primary";
import { Swatch } from "../components/Swatch";
import { Spinner } from "../components/Spinner";
import type { ToastApi } from "../components/Toasts";
import { controllerLabel } from "../format";

export function PickFolder({ toasts, initial = "" }: { toasts: ToastApi; initial?: string }) {
  const [name, setName] = useState(initial);
  const [busy, setBusy] = useState(false);
  const pick = async () => {
    setBusy(true);
    try {
      const path = await open({ directory: true, multiple: false, title: "Choose your team workspace" });
      if (typeof path === "string") await api.chooseFolder(path, name.trim());
    } catch (e) {
      toasts.error(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <p className="first__lede">
        Choose a local folder, network share or synchronized team folder. Flash Freeze saves logs by year and puts edits in
        .flash-freeze. Your sync app handles sharing.
      </p>
      <p className="faint">
        For Google Drive, install and configure Drive for desktop first. OneDrive and Dropbox folders work too. For an existing
        team, wait for the workspace marker to sync before joining.
      </p>
      <label className="field">
        <span className="field__label">Display name for shared edits</span>
        <input className="input" value={name} maxLength={60} onChange={(e) => setName(e.target.value)} />
      </label>
      <div className="btn-row">
        <Primary disabled={busy || !name.trim()} onClick={pick}>
          {busy ? "Checking folder" : "Choose workspace"}
        </Primary>
        {!initial && (
          <button
            className="btn btn--quiet"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              api.startDemo().catch((e) => {
                setBusy(false);
                toasts.error(errorText(e));
              });
            }}
          >
            Try the demo
          </button>
        )}
      </div>
    </>
  );
}

function PickRobot({ status, toasts }: { status: Status; toasts: ToastApi }) {
  const [team, setTeam] = useState(status.teamNumber || 3506);
  const [controller, setController] = useState<Controller>(status.controller === "unknown" ? "roborio" : status.controller);
  const r = status.robot;
  const flip = async (c: Controller) => {
    setController(c);
    try {
      await api.setController(c);
    } catch (e) {
      toasts.error(errorText(e));
    }
  };
  const finish = () => api.finishFirstRun(team, controller).catch((e) => toasts.error(errorText(e)));
  return (
    <>
      <p className="first__lede">
        roboRIO for 2026 and earlier robots, Systemcore for 2027. Logs live in different places on each, so this decides where
        Flash Freeze looks. Flip it any time on the Robot screen.
      </p>
      <div className="settings__row">
        <label className="field">
          <span className="field__label">Team number</span>
          <input
            className="input num"
            type="number"
            min={1}
            max={9999}
            value={team}
            onChange={(e) => setTeam(Number(e.target.value) || 0)}
          />
        </label>
        <div className="field">
          <span className="field__label">Control system</span>
          <div className="segmented" role="radiogroup" aria-label="Control system">
            {(["roborio", "systemcore"] as Controller[]).map((c) => (
              <button key={c} role="radio" aria-checked={controller === c} onClick={() => flip(c)}>
                {controllerLabel(c)}
              </button>
            ))}
          </div>
        </div>
      </div>
      <p className="robot-check" aria-live="polite">
        {r.state === "found" ? (
          <>
            <span className="dot dot--on" aria-hidden="true" /> {controllerLabel(controller)} found at{" "}
            <span className="mono">{r.address}</span>.
          </>
        ) : r.state === "searching" ? (
          <>
            <Spinner label="Looking for the robot" /> Looking for the {controllerLabel(controller)}.
          </>
        ) : (
          <>
            <span className="dot" aria-hidden="true" /> No robot plugged in. That's fine; Flash Freeze keeps looking.
          </>
        )}
      </p>
      <div className="btn-row">
        <Primary disabled={!(team >= 1 && team <= 9999)} onClick={finish}>
          {r.state === "found" ? "Done" : "Done, check the robot later"}
        </Primary>
      </div>
    </>
  );
}

const headlines: [string, string][] = [
  ["Flash", "Freeze"],

  ["Which", "robot?"],
];

export function FirstRun({ status, toasts }: { status: Status; toasts: ToastApi }) {
  const at = status.libraryOpen ? 1 : 0;
  const [a, b] = headlines[at];
  return (
    <main className="first">
      <div className="first__circles" aria-hidden="true">
        <i />
        <i />
        <i />
        <i />
      </div>
      <div className="first__inner">
        <div className="first__brand">
          <Logo />
        </div>
        <div>
          <p className="first__eyebrow">FRC Team {status.teamNumber || 3506}</p>
          <h1 className="poster" style={{ fontSize: 56 }}>
            {a}
            <span className="poster__accent">{b}</span>
          </h1>
        </div>
        <Swatch value={at ? 1 : 0.5} label="Setup progress" />
        <div className="first__body">
          {status.sync.lastError && <p className="notice">{status.sync.lastError}</p>}
          {status.restoring ? (
            <Spinner label="Opening workspace" />
          ) : at ? (
            <PickRobot status={status} toasts={toasts} />
          ) : (
            <PickFolder toasts={toasts} />
          )}
        </div>
      </div>
    </main>
  );
}
