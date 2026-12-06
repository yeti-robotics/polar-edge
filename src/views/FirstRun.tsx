import { useEffect, useState } from "react";
import { ChevronRight, HardDrive, LogIn, Users } from "lucide-react";
import { api, BrowseFolder, Controller, errorText, Location, Status } from "../api";
import { Logo } from "../components/Brand";
import { Primary } from "../components/Primary";
import { Swatch } from "../components/Swatch";
import { Spinner } from "../components/Spinner";
import type { ToastApi } from "../components/Toasts";
import { controllerLabel } from "../format";

const steps = ["Sign in", "Pick the logs folder", "Pick the robot"];

function Steps({ at }: { at: number }) {
  return (
    <div className="first__steps" aria-label={`Step ${at + 1} of 3: ${steps[at]}`}>
      <div className="first__steps-label">
        <span>{steps[at]}</span>
        <span className="num faint">
          {at + 1} of 3
        </span>
      </div>
      <Swatch value={[2 / 7, 5 / 7, 1][at]} label="Setup progress" />
    </div>
  );
}

function SignIn({ status, toasts }: { status: Status; toasts: ToastApi }) {
  const [busy, setBusy] = useState(false);
  const signIn = async () => {
    setBusy(true);
    try {
      await api.signIn();
    } catch (e) {
      toasts.error(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <p className="first__lede">Pull logs off the robot, keep them in the team's shared drive, and open any of them in AdvantageScope in two clicks.</p>
      {status.signInExpired && <p className="notice">Your Google sign-in expired. Sign in again; nothing in the queue was lost.</p>}
      {status.restoring ? (
        <p className="row-gap">
          <Spinner label="Restoring your sign-in" /> Checking your saved sign-in. Your computer may ask for keychain access.
        </p>
      ) : (
        <div className="btn-row">
          {status.signInAvailable ? (
            <Primary onClick={signIn} disabled={busy} icon={<LogIn size={18} strokeWidth={2.25} />}>
              {busy ? "Finish in your browser" : "Sign in with Google"}
            </Primary>
          ) : (
            <p className="notice">This build has no Google sign-in set up yet. See docs/SETUP.md, or try the demo.</p>
          )}
          <button className="btn" onClick={() => api.startDemo().catch((e) => toasts.error(errorText(e)))}>
            Try the demo
          </button>
        </div>
      )}
      <p className="faint">Use the Google account that's a member of the team's shared drive. Sign-in happens in your browser; Flash Freeze never sees your password.</p>
    </>
  );
}

export function PickFolder({ toasts, onChosen, lede = true }: { toasts: ToastApi; onChosen?: () => void; lede?: boolean }) {
  const [locations, setLocations] = useState<Location[] | null>(null);
  const [trail, setTrail] = useState<{ id: string; name: string }[]>([]);
  const [folders, setFolders] = useState<BrowseFolder[] | null>(null);
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.browseLocations().then(setLocations).catch((e) => setError(errorText(e)));
  }, []);

  const here = trail[trail.length - 1];
  useEffect(() => {
    if (!here) return;
    setFolders(null);
    api.browseFolders(here.id).then(setFolders).catch((e) => setError(errorText(e)));
  }, [here]);

  const choose = async (input: string) => {
    setBusy(true);
    try {
      await api.chooseFolder(input);
      onChosen?.();
    } catch (e) {
      toasts.error(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      {lede && <p className="first__lede">Pick the shared drive, or a folder inside it. Flash Freeze only reads and writes there, and makes one folder per year.</p>}
      {error && <p className="notice">{error}</p>}
      <nav className="crumbs" aria-label="Folder path">
        <button className="link" onClick={() => setTrail([])}>
          Drive
        </button>
        {trail.map((t, i) => (
          <span key={t.id}>
            <ChevronRight size={14} aria-hidden="true" />
            <button className="link" onClick={() => setTrail(trail.slice(0, i + 1))}>
              {t.name}
            </button>
          </span>
        ))}
      </nav>
      <ul className="picker" aria-busy={!locations || (here && !folders) ? true : undefined}>
        {!here &&
          (locations ?? []).map((l) => (
            <li key={l.id}>
              <button className="picker__item" onClick={() => setTrail([{ id: l.id, name: l.name }])}>
                {l.kind === "shared_drive" ? <Users size={16} aria-hidden="true" /> : <HardDrive size={16} aria-hidden="true" />}
                {l.name}
                <ChevronRight size={14} className="picker__chev" aria-hidden="true" />
              </button>
            </li>
          ))}
        {here &&
          (folders ?? []).map((f) => (
            <li key={f.id}>
              <button className="picker__item" onClick={() => setTrail([...trail, { id: f.id, name: f.name }])}>
                {f.name}
                <ChevronRight size={14} className="picker__chev" aria-hidden="true" />
              </button>
            </li>
          ))}
        {((!here && !locations) || (here && !folders)) && !error && (
          <li className="picker__loading">
            <Spinner label="Loading folders" /> Asking Drive
          </li>
        )}
        {here && folders?.length === 0 && <li className="picker__loading faint">No folders inside. You can use this one.</li>}
      </ul>
      <div className="btn-row">
        <Primary disabled={!here || here.id === "__shared_with_me" || busy} onClick={() => here && choose(here.id)}>
          {busy ? "Opening" : here ? `Use ${here.name}` : "Pick a drive or folder"}
        </Primary>
      </div>
      <label className="field">
        <span className="field__label">Or paste a folder link</span>
        <div className="path-row">
          <input className="input mono" value={link} placeholder="https://drive.google.com/drive/folders/..." onChange={(e) => setLink(e.target.value)} />
          <button className="btn" disabled={!link.trim() || busy} onClick={() => choose(link)}>
            Use link
          </button>
        </div>
      </label>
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
      <p className="first__lede">roboRIO for 2026 and earlier robots, Systemcore for 2027. Logs live in different places on each, so this decides where Flash Freeze looks. Flip it any time on the Robot screen.</p>
      <div className="settings__row">
        <label className="field">
          <span className="field__label">Team number</span>
          <input className="input num" type="number" min={1} max={9999} value={team} onChange={(e) => setTeam(Number(e.target.value) || 0)} />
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
            <span className="dot dot--on" aria-hidden="true" /> {controllerLabel(controller)} found at <span className="mono">{r.address}</span>.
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
  ["Pick the", "logs folder"],
  ["Which", "robot?"],
];

export function FirstRun({ status, toasts }: { status: Status; toasts: ToastApi }) {
  const at = !status.account ? 0 : !status.libraryOpen ? 1 : 2;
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
        <Steps at={at} />
        <div className="first__body">
          {at === 0 && <SignIn status={status} toasts={toasts} />}
          {at === 1 && <PickFolder toasts={toasts} />}
          {at === 2 && <PickRobot status={status} toasts={toasts} />}
        </div>
      </div>
    </main>
  );
}
