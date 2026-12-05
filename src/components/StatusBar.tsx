import { useEffect, useState } from "react";
import { Bot, Cloud, CloudOff, CloudUpload, Pause } from "lucide-react";
import type { Status } from "../api";
import { ago, controllerLabel, speed } from "../format";
import { useDelayedFlag } from "./Spinner";
import type { View } from "./Rail";

/** Drive, robot, and upload state. Always visible; each item jumps to its view. */
export function StatusBar({ status, uploadRate, onView }: { status: Status; uploadRate: number; onView: (v: View) => void }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 5000);
    return () => clearInterval(t);
  }, []);
  const syncing = useDelayedFlag(status.sync.syncing);
  const { robot, queue, sync } = status;
  const ctl = controllerLabel(robot.controller);

  let drive: { icon: typeof Cloud; text: string; strong?: string; on: boolean };
  if (status.demo) drive = { icon: Cloud, strong: "Demo Drive", text: `${status.logCount} logs`, on: true };
  else if (sync.lastError && !syncing) drive = { icon: CloudOff, strong: "Drive offline", text: "showing the last copy", on: false };
  else if (syncing) drive = { icon: Cloud, strong: "Drive", text: "syncing", on: true };
  else drive = { icon: Cloud, strong: "Drive", text: sync.lastOk ? `synced ${ago(sync.lastOk)}` : "connecting", on: !!sync.lastOk };

  let robotText: string;
  if (robot.pulling) robotText = `Pulling from the ${ctl}`;
  else if (robot.state === "found") robotText = robot.newCount ? `${ctl} found, ${robot.newCount} new` : `${ctl} found`;
  else if (robot.state === "searching") robotText = `Looking for the ${ctl}`;
  else robotText = "No robot";

  const busy = queue.active + queue.waiting;
  let upload: string;
  if (queue.paused && busy) upload = `Paused, ${busy} waiting`;
  else if (queue.active) upload = `${queue.active} uploading${queue.waiting ? `, ${queue.waiting} waiting` : ""}${uploadRate ? `  ${speed(uploadRate)}` : ""}`;
  else if (queue.waiting) upload = `${queue.waiting} waiting`;
  else if (queue.failed) upload = `${queue.failed} need a look`;
  else upload = "All stored";

  const DriveIcon = drive.icon;
  return (
    <div className="status" role="status" aria-label="Connection status">
      <button className="status__item" onClick={() => onView("logs")} title={sync.lastError ?? undefined}>
        <span className={`dot ${drive.on ? (syncing ? "dot--busy" : "dot--on") : ""}`} aria-hidden="true" />
        <DriveIcon size={14} aria-hidden="true" />
        <strong>{drive.strong}</strong>
        <span>{drive.text}</span>
      </button>
      <span className="status__sep" aria-hidden="true" />
      <button className="status__item" onClick={() => onView("robot")} title={robot.message ?? undefined}>
        <span className={`dot ${robot.state === "found" ? "dot--on" : robot.pulling ? "dot--busy" : ""}`} aria-hidden="true" />
        <Bot size={14} aria-hidden="true" />
        <strong className="num">{robotText}</strong>
        {robot.address && <span className="mono">{robot.address}</span>}
      </button>
      <span className="status__sep" aria-hidden="true" />
      <button className="status__item" onClick={() => onView("queue")}>
        <span className={`dot ${queue.active ? "dot--busy" : busy ? "" : "dot--on"}`} aria-hidden="true" />
        {queue.paused && busy ? <Pause size={14} aria-hidden="true" /> : <CloudUpload size={14} aria-hidden="true" />}
        <strong className="num">{upload}</strong>
      </button>
      <span className="status__spacer" />
      {status.accountName && <span className="status__item faint" style={{ cursor: "default" }}>{status.accountName}</span>}
    </div>
  );
}
