// Formatting for sizes, speeds, and times. Numbers render in Space Grotesk
// with tabular figures (the `.num` class), so these return plain strings.

export function bytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "";
  if (n < 1000) return `${n} B`;
  const units = ["KB", "MB", "GB"];
  let v = n / 1000;
  let i = 0;
  while (v >= 1000 && i < units.length - 1) {
    v /= 1000;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

export function speed(bytesPerSec: number): string {
  if (!bytesPerSec || bytesPerSec < 1) return "";
  return `${bytes(bytesPerSec)}/s`;
}

const dateFmt = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric" });
const timeFmt = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });

export function date(iso: string | null | undefined): string {
  if (!iso) return "";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : dateFmt.format(d);
}

export function dateTime(iso: string | null | undefined): string {
  if (!iso) return "";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : `${dateFmt.format(d)}, ${timeFmt.format(d)}`;
}

/** "12s ago", "4 min ago", "3 h ago", then a date. */
export function ago(iso: string | null | undefined, now = Date.now()): string {
  if (!iso) return "";
  const t = new Date(iso).getTime();
  if (Number.isNaN(t)) return "";
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 60) return `${s}s ago`;
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return date(iso);
}

export function controllerLabel(c: string): string {
  return c === "systemcore" ? "Systemcore" : c === "roborio" ? "roboRIO" : "Not set";
}

export function kindLabel(k: string): string {
  return k === "match" ? "Match" : k === "practice" ? "Practice" : "Needs info";
}

export function sourceLabel(s: string): string {
  switch (s) {
    case "robot":
      return "Robot";
    case "usb":
      return "USB drive";
    case "folder":
      return "Folder";
    case "driver_station":
      return "Driver Station";
    default:
      return "Added by hand";
  }
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}
