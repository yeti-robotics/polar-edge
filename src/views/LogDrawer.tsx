import { useEffect, useState } from "react";
import { Copy, ExternalLink, FolderOpen, Play, Trash2, X } from "lucide-react";
import { Primary } from "../components/Primary";
import { Spinner } from "../components/Spinner";
import { api, Controller, errorText, Facets, Kind, LogRow, Modes } from "../api";
import type { ToastApi } from "../components/Toasts";
import { bytes, clock, controllerLabel, date, dateTime, enabledSecs, hasModes, kindLabel, sourceLabel } from "../format";

async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.appendChild(ta);
    ta.select();
    document.execCommand("copy");
    ta.remove();
  }
}

/** How long the robot spent in each Driver Station mode: a bar, then the numbers. */
function ModeTimes({ m }: { m: Modes }) {
  const parts = [
    ["disabled", "Disabled", m.disabled],
    ["auto", "Auto", m.auto],
    ["teleop", "Teleop", m.teleop],
    ["test", "Test", m.test],
  ] as const;
  const summary = `${parts.map(([, label, s]) => `${label} ${clock(s)}`).join(", ")}`;
  return (
    <div className="modes">
      <div className="modes__bar" role="img" aria-label={summary}>
        {parts
          .filter(([, , s]) => s > 0)
          .map(([k, , s]) => (
            <span key={k} className={`modes__seg modes__seg--${k}`} style={{ flexGrow: s }} />
          ))}
      </div>
      <ul className="modes__list">
        {parts.map(([k, label, s]) => (
          <li key={k}>
            <span className={`modes__dot modes__seg--${k}`} aria-hidden="true" />
            {label}
            <span className="num">{clock(s)}</span>
          </li>
        ))}
        <li className="modes__total">
          Enabled in total
          <span className="num">{clock(enabledSecs(m))}</span>
        </li>
      </ul>
    </div>
  );
}

interface Draft {
  kind: Kind;
  event: string;
  matchLabel: string;
  controller: Controller;
  tags: string[];
  notes: string;
}

const toDraft = (r: LogRow): Draft => ({
  kind: r.kind,
  event: r.event ?? "",
  matchLabel: r.matchLabel ?? "",
  controller: r.controller,
  tags: r.tags,
  notes: r.notes,
});

export function LogDrawer({
  row,
  robotName,
  facets,
  toasts,
  onClose,
  working,
  onOpen,
  onReveal,
  onSaved,
  onTrashed,
}: {
  row: LogRow;
  /** The team's name for the robot whose serial is in this log, if it has one. */
  robotName: string | null;
  facets: Facets;
  toasts: ToastApi;
  onClose: () => void;
  /** A download is running: for this log, or (`other`) for another one. */
  working: "open" | "reveal" | "other" | null;
  onOpen: () => void;
  onReveal: () => void;
  onSaved: (r: LogRow) => void;
  onTrashed: () => void;
}) {
  const [draft, setDraft] = useState<Draft>(toDraft(row));
  const [tagInput, setTagInput] = useState("");
  const [saving, setSaving] = useState(false);
  const [confirmTrash, setConfirmTrash] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);

  useEffect(() => {
    setDraft(toDraft(row));
    setConfirmTrash(false);
    setTagInput("");
  }, [row.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const dirty = JSON.stringify(draft) !== JSON.stringify(toDraft(row));

  const addTag = (raw: string) => {
    const parts = raw.split(",").map((t) => t.trim()).filter(Boolean);
    if (!parts.length) return;
    setDraft((d) => ({ ...d, tags: [...d.tags, ...parts.filter((p) => !d.tags.some((t) => t.toLowerCase() === p.toLowerCase()))] }));
    setTagInput("");
  };

  const save = async () => {
    setSaving(true);
    try {
      const pending = tagInput.trim() ? [...draft.tags, tagInput.trim()] : draft.tags;
      const saved = await api.editLog(row.id, {
        kind: draft.kind,
        event: draft.event || null,
        matchLabel: draft.matchLabel || null,
        controller: draft.controller,
        tags: pending,
        notes: draft.notes,
      });
      setTagInput("");
      onSaved(saved);
      toasts.done("Saved to Drive. Teammates see it on their next sync.");
    } catch (e) {
      toasts.error(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  const run = async (what: string, fn: () => Promise<unknown>) => {
    setBusy(what);
    try {
      await fn();
    } catch (e) {
      toasts.error(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const disabled = !row.canEdit || saving;

  return (
    <aside className="drawer" aria-label="Log details">
      <div className="drawer__head">
        <div style={{ flex: 1, minWidth: 0 }}>
          <h2 className="drawer__title mono selectable">{row.name}</h2>
          <div className="drawer__kind">
            <span className={`kind kind--${row.kind}`}>{kindLabel(row.kind)}</span>
            {row.event && <span>{row.event}{row.matchLabel ? ` ${row.matchLabel}` : ""}</span>}
            <span className="num">{date(row.sortTime)}</span>
          </div>
        </div>
        <button className="btn btn--quiet btn--icon" onClick={onClose} aria-label="Close details (Esc)" title="Close (Esc)">
          <X size={18} aria-hidden="true" />
        </button>
      </div>
      <div className="drawer__body">
        <div className="btn-row">
          <Primary
            onClick={onOpen}
            disabled={working !== null}
            aria-busy={working === "open"}
            title="Downloads the log if needed, then opens it in AdvantageScope (Enter)"
            icon={working === "open" ? <Spinner size={16} /> : <Play size={16} strokeWidth={2.25} />}
          >
            {working === "open" ? "Downloading and opening" : "Open in AdvantageScope"}
          </Primary>
        </div>
        <div className="btn-row">
          <button
            className="btn btn--small"
            disabled={!row.webLink}
            onClick={() => run("link", async () => {
              await copyText(row.webLink!);
              toasts.done("Drive link copied. Anyone in the shared drive can open it.");
            })}
          >
            <Copy size={14} aria-hidden="true" /> Copy link
          </button>
          <button className="btn btn--small" disabled={working !== null} onClick={onReveal}>
            <FolderOpen size={14} aria-hidden="true" /> {working === "reveal" ? "Downloading" : "Reveal in folder"}
          </button>
          {row.webLink && (
            <a className="btn btn--small btn--quiet" href={row.webLink} target="_blank" rel="noreferrer">
              <ExternalLink size={14} aria-hidden="true" /> Drive
            </a>
          )}
        </div>

        <dl className="facts">
          <dt>Logged</dt>
          <dd className="num">{dateTime(row.logTimeUtc) || <span className="faint">Not in the name</span>}</dd>
          <dt>Robot</dt>
          <dd>
            {row.serial ? (
              <>
                {robotName ?? <span className="faint">Not named yet</span>}{" "}
                <span className="mono faint selectable" title="Controller serial number">
                  {row.serial}
                </span>
              </>
            ) : (
              <span className="faint">{row.modes ? "No serial number in this log" : "Not read yet"}</span>
            )}
          </dd>
          <dt>Driver Station</dt>
          <dd>
            {hasModes(row.modes) ? (
              <ModeTimes m={row.modes} />
            ) : (
              <span className="faint">{row.modes ? "No Driver Station data in this log" : "Not read yet. Settings, Scan existing logs"}</span>
            )}
          </dd>
          <dt>Size</dt>
          <dd className="num">{bytes(row.sizeBytes)}</dd>
          <dt>Uploaded by</dt>
          <dd>{row.uploaderName ?? row.uploaderEmail ?? <span className="faint">Unknown</span>}</dd>
          <dt>Uploaded</dt>
          <dd className="num">{dateTime(row.createdTime)}</dd>
          <dt>Came from</dt>
          <dd>{sourceLabel(row.source)}</dd>
          <dt>Checksum</dt>
          <dd className="mono selectable checksum">{row.md5 ?? "Not reported"}</dd>
        </dl>

        <section className="edit" aria-label="Edit details">
          <h3 className="section-title">Event, match, and notes</h3>
          {!row.canEdit && <p className="notice">You can view this log, but your Drive access doesn't allow edits. Ask for Contributor access to the shared drive.</p>}
          <div className="edit__grid">
            <label className="field">
              <span className="field__label">Event</span>
              <input className="input" list="ff-events" value={draft.event} disabled={disabled} maxLength={40} onChange={(e) => setDraft({ ...draft, event: e.target.value })} />
            </label>
            <label className="field">
              <span className="field__label">Match</span>
              <input className="input num" value={draft.matchLabel} disabled={disabled} maxLength={12} placeholder="Q12" onChange={(e) => setDraft({ ...draft, matchLabel: e.target.value })} />
            </label>
            <label className="field">
              <span className="field__label">Type</span>
              <select className="select" value={draft.kind} disabled={disabled} onChange={(e) => setDraft({ ...draft, kind: e.target.value as Kind })}>
                <option value="match">Match</option>
                <option value="practice">Practice</option>
                <option value="unknown">Needs info</option>
              </select>
            </label>
            <label className="field">
              <span className="field__label">Control system</span>
              <select className="select" value={draft.controller} disabled={disabled} onChange={(e) => setDraft({ ...draft, controller: e.target.value as Controller })}>
                <option value="roborio">roboRIO</option>
                <option value="systemcore">Systemcore</option>
                <option value="unknown">{controllerLabel("unknown")}</option>
              </select>
            </label>
          </div>
          <datalist id="ff-events">
            {facets.events.map((f) => (
              <option key={f.value} value={f.value} />
            ))}
          </datalist>
          <div className="field">
            <span className="field__label" id="tags-label">
              Tags
            </span>
            <div className="tags-input" aria-labelledby="tags-label">
              {draft.tags.map((t) => (
                <span key={t} className="tag">
                  {t}
                  {!disabled && (
                    <button className="chip__x" aria-label={`Remove tag ${t}`} onClick={() => setDraft({ ...draft, tags: draft.tags.filter((x) => x !== t) })}>
                      <X size={12} aria-hidden="true" />
                    </button>
                  )}
                </span>
              ))}
              <input
                className="tags-input__field"
                list="ff-tags"
                placeholder={draft.tags.length ? "" : "brownout, auto, comms"}
                value={tagInput}
                disabled={disabled}
                aria-label="Add a tag"
                onChange={(e) => (e.target.value.endsWith(",") ? addTag(e.target.value) : setTagInput(e.target.value))}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && tagInput.trim()) {
                    e.preventDefault();
                    addTag(tagInput);
                  } else if (e.key === "Backspace" && !tagInput && draft.tags.length) {
                    setDraft({ ...draft, tags: draft.tags.slice(0, -1) });
                  }
                }}
              />
            </div>
            <datalist id="ff-tags">
              {facets.tags.map((f) => (
                <option key={f.value} value={f.value} />
              ))}
            </datalist>
          </div>
          <label className="field">
            <span className="field__label">Notes</span>
            <textarea className="textarea" value={draft.notes} disabled={disabled} maxLength={4000} placeholder="What happened? Brownouts, comms drops, what to look at." onChange={(e) => setDraft({ ...draft, notes: e.target.value })} />
          </label>
          {row.canEdit && (
            <div className="btn-row">
              <Primary small disabled={!dirty && !tagInput.trim()} onClick={save}>
                {saving ? "Saving" : "Save to Drive"}
              </Primary>
              {dirty && (
                <button className="btn btn--quiet" onClick={() => setDraft(toDraft(row))}>
                  Undo changes
                </button>
              )}
            </div>
          )}
        </section>

        {row.canTrash && (
          <section className="danger" aria-label="Delete">
            {!confirmTrash ? (
              <button className="btn btn--quiet btn--small" onClick={() => setConfirmTrash(true)}>
                <Trash2 size={14} aria-hidden="true" /> Move to Drive trash
              </button>
            ) : (
              <div className="confirm" role="alertdialog" aria-label="Confirm move to trash">
                <p>Move this log to Drive's trash? It stays there for 30 days, and anyone in the shared drive can restore it.</p>
                <div className="btn-row">
                  <button
                    className="btn btn--danger"
                    autoFocus
                    disabled={busy === "trash"}
                    onClick={() => run("trash", async () => {
                      await api.trashLog(row.id);
                      toasts.done("Moved to Drive trash.");
                      onTrashed();
                    })}
                  >
                    <Trash2 size={14} aria-hidden="true" /> Move to trash
                  </button>
                  <button className="btn" onClick={() => setConfirmTrash(false)}>
                    Keep it
                  </button>
                </div>
              </div>
            )}
          </section>
        )}
      </div>
    </aside>
  );
}
