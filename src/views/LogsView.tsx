import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, ArrowUp, FolderInput, RefreshCw, Search, X } from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { api, errorText, Facets, LogFilter, LogRow, on, SortKey } from "../api";
import { PageHeader } from "../components/PageHeader";
import type { ToastApi } from "../components/Toasts";
import { bytes, controllerLabel, date, kindLabel, plural } from "../format";
import { LogDrawer } from "./LogDrawer";
import { Mascot } from "../components/Brand";
import { Primary } from "../components/Primary";

const PAGE = 400;
const ROW_H = 40;
const OVERSCAN = 12;

const columns: { key: SortKey | null; label: string; cls: string }[] = [
  { key: "name", label: "Name", cls: "c-name" },
  { key: "event", label: "Event", cls: "c-event" },
  { key: "match", label: "Match", cls: "c-match" },
  { key: "time", label: "Date", cls: "c-date" },
  { key: "size", label: "Size", cls: "c-size" },
  { key: "uploader", label: "Uploader", cls: "c-uploader" },
  { key: null, label: "Tags", cls: "c-tags" },
  { key: "kind", label: "Status", cls: "c-status" },
];

const emptyFilter: LogFilter = { sort: "time", desc: true };

function isTyping(e: KeyboardEvent) {
  const t = e.target as HTMLElement | null;
  return !!t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable);
}

export function LogsView({ toasts, onView }: { toasts: ToastApi; onView: (v: "robot" | "queue") => void }) {
  const [filter, setFilter] = useState<LogFilter>(emptyFilter);
  const [text, setText] = useState("");
  const [rows, setRows] = useState<LogRow[]>([]);
  const [total, setTotal] = useState(0);
  const [catalogSize, setCatalogSize] = useState<number | null>(null);
  const [elapsed, setElapsed] = useState(0);
  const [facets, setFacets] = useState<Facets>({ events: [], tags: [], uploaders: [] });
  const [selected, setSelected] = useState<string | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewH, setViewH] = useState(600);
  const [error, setError] = useState<string | null>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const loading = useRef(false);
  const seq = useRef(0);

  const effective = useMemo(() => ({ ...filter, text: text.trim() || undefined }), [filter, text]);

  const load = useCallback(async (f: LogFilter, keepScroll = false) => {
    const mine = ++seq.current;
    try {
      const r = await api.queryLogs({ ...f, limit: PAGE, offset: 0 });
      if (mine !== seq.current) return;
      setRows(r.rows);
      setTotal(r.total);
      setCatalogSize(r.catalogSize);
      setElapsed(r.elapsedUs);
      setError(null);
      if (!keepScroll && bodyRef.current) bodyRef.current.scrollTop = 0;
    } catch (e) {
      setError(errorText(e));
    }
  }, []);

  // Typing filters as you go: the catalog is local, so there is nothing to wait for.
  useEffect(() => {
    const t = setTimeout(() => void load(effective), text ? 60 : 0);
    return () => clearTimeout(t);
  }, [effective, load, text]);

  const loadFacets = useCallback(() => {
    api.facets().then(setFacets).catch(() => {});
  }, []);
  useEffect(loadFacets, [loadFacets]);

  // Teammates' uploads and edits arrive through the change feed.
  useEffect(() => {
    const un = on("catalog-changed", () => {
      void load(effective, true);
      loadFacets();
    });
    return () => void un.then((f) => f());
  }, [effective, load, loadFacets]);

  const loadMore = useCallback(async () => {
    if (loading.current || rows.length >= total) return;
    loading.current = true;
    try {
      const r = await api.queryLogs({ ...effective, limit: PAGE, offset: rows.length });
      setRows((prev) => (prev.length === rows.length ? [...prev, ...r.rows] : prev));
    } finally {
      loading.current = false;
    }
  }, [effective, rows.length, total]);

  useEffect(() => {
    const el = bodyRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setViewH(el.clientHeight));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const onScroll = (e: React.UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    setScrollTop(el.scrollTop);
    if (el.scrollTop + el.clientHeight > rows.length * ROW_H - 20 * ROW_H) void loadMore();
  };

  const selIndex = rows.findIndex((r) => r.id === selected);
  const selRow = selIndex >= 0 ? rows[selIndex] : null;

  const scrollToIndex = (i: number) => {
    const el = bodyRef.current;
    if (!el) return;
    const top = i * ROW_H;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (top + ROW_H > el.scrollTop + el.clientHeight) el.scrollTop = top + ROW_H - el.clientHeight;
  };

  // Open and Reveal both download the log first, which takes a while for a 40 MB
  // file. Show it, and ignore clicks (and Enter) while one is running: a second
  // request for the same log would only start a second download.
  const [working, setWorking] = useState<{ id: string; what: "open" | "reveal" } | null>(null);
  const workingRef = useRef(false);

  const fetchLog = useCallback(
    async (row: LogRow | null, what: "open" | "reveal") => {
      if (!row || workingRef.current) return;
      workingRef.current = true;
      setWorking({ id: row.id, what });
      try {
        if (what === "open") {
          const r = await api.openLog(row.id);
          toasts.done(r.with === "advantagescope" ? `Opening ${row.name} in AdvantageScope.` : `Opened ${row.name} with your default app.`);
        } else {
          await api.revealLog(row.id);
        }
      } catch (e) {
        toasts.error(errorText(e));
      } finally {
        workingRef.current = false;
        setWorking(null);
      }
    },
    [toasts],
  );
  const openSelected = useCallback((row: LogRow | null) => fetchLog(row, "open"), [fetchLog]);

  // The keyboard handler is registered once and reads the latest state from a
  // ref updated before paint. Re-registering it per render left a window where
  // a key press after filtering hit the old handler with the old rows, and
  // selected a row that was no longer listed (seen on slow CI Macs).
  const keyState = useRef({ rows, selIndex, selRow, selected, loadMore, openSelected });
  useLayoutEffect(() => {
    keyState.current = { rows, selIndex, selRow, selected, loadMore, openSelected };
  });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const { rows, selIndex, selRow, selected, loadMore, openSelected } = keyState.current;
      if (e.key === "/" && !isTyping(e)) {
        e.preventDefault();
        searchRef.current?.focus();
        return;
      }
      if (e.key === "Escape" && selected && !isTyping(e)) {
        setSelected(null);
        return;
      }
      if (isTyping(e)) return;
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        if (!rows.length) return;
        e.preventDefault();
        const next = selIndex < 0 ? 0 : Math.max(0, Math.min(rows.length - 1, selIndex + (e.key === "ArrowDown" ? 1 : -1)));
        setSelected(rows[next].id);
        scrollToIndex(next);
        if (next > rows.length - 20) void loadMore();
      } else if (e.key === "Enter" && selRow) {
        e.preventDefault();
        void openSelected(selRow);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  const setSort = (key: SortKey) =>
    setFilter((f) => ({ ...f, sort: key, desc: f.sort === key ? !f.desc : key === "time" || key === "size" }));
  const set = (patch: Partial<LogFilter>) => setFilter((f) => ({ ...f, ...patch }));
  const [datePreset, setDatePreset] = useState("any");
  const pickDates = (v: string) => {
    setDatePreset(v);
    const iso = (d: Date) => d.toISOString().slice(0, 10);
    const daysAgo = (n: number) => iso(new Date(Date.now() - n * 86400000));
    if (v === "any") set({ dateFrom: undefined, dateTo: undefined });
    else if (v === "7" || v === "30") set({ dateFrom: daysAgo(Number(v)), dateTo: undefined });
    else if (v === "year") set({ dateFrom: `${new Date().getFullYear()}-01-01`, dateTo: undefined });
  };
  const filtered = !!(text || filter.event || filter.kind || filter.controller || filter.tag || filter.uploader || filter.dateFrom || filter.dateTo);
  const clearAll = () => {
    setText("");
    setDatePreset("any");
    setFilter((f) => ({ sort: f.sort, desc: f.desc }));
  };

  const importFolder = async () => {
    const picked = await openDialog({ directory: true, multiple: true, title: "Import logs from a folder" });
    if (!picked) return;
    const paths = Array.isArray(picked) ? picked : [picked];
    try {
      const r = await api.importPaths(paths, "folder");
      toasts.done(
        (r.queued ? `${plural(r.queued, "log")} queued for Drive.${r.duplicates ? ` ${r.duplicates} already there.` : ""}` : r.duplicates ? "Those logs are already in Drive." : "No .wpilog files in that folder.") +
          (r.skipped.length ? ` ${r.skipped.length} skipped: ${r.skipped[0]}.` : ""),
      );
    } catch (e) {
      toasts.error(errorText(e));
    }
  };

  const first = Math.max(0, Math.floor(scrollTop / ROW_H) - OVERSCAN);
  const last = Math.min(rows.length, Math.ceil((scrollTop + viewH) / ROW_H) + OVERSCAN);
  const visible = rows.slice(first, last);

  const meta =
    catalogSize == null ? null : filtered ? (
      <>
        <span className="num">{total.toLocaleString()}</span> of <span className="num">{catalogSize.toLocaleString()}</span> logs{" "}
        <span className="faint num">{(elapsed / 1000).toFixed(1)} ms</span>
      </>
    ) : (
      <>
        <span className="num">{catalogSize.toLocaleString()}</span> logs
      </>
    );

  return (
    <div className={`page logs ${selRow ? "has-drawer" : ""}`}>
      <PageHeader
        title="Logs"
        meta={meta}
        actions={
          <>
            <button className="btn" onClick={importFolder}>
              <FolderInput size={16} aria-hidden="true" /> Import logs
            </button>
            <button
              className="btn btn--icon"
              aria-label="Sync now"
              title="Sync now"
              onClick={() => api.syncNow().catch((e) => toasts.error(errorText(e)))}
            >
              <RefreshCw size={16} aria-hidden="true" />
            </button>
          </>
        }
      />
      <div className="filters" role="search">
        <label className="search">
          <Search size={16} aria-hidden="true" />
          <span className="sr-only">Search logs</span>
          <input ref={searchRef} className="input" placeholder="Search logs" value={text} onChange={(e) => setText(e.target.value)} />
          <kbd className="kbd" aria-hidden="true">/</kbd>
        </label>
        <select className={`select ${filter.event ? "is-set" : ""}`} aria-label="Event" value={filter.event ?? ""} onChange={(e) => set({ event: e.target.value || undefined })}>
          <option value="">All events</option>
          {facets.events.map((f) => (
            <option key={f.value} value={f.value}>
              {f.value} ({f.count})
            </option>
          ))}
        </select>
        <select className={`select ${filter.kind ? "is-set" : ""}`} aria-label="Type" value={filter.kind ?? ""} onChange={(e) => set({ kind: e.target.value || undefined })}>
          <option value="">Any type</option>
          <option value="match">Matches</option>
          <option value="practice">Practice</option>
          <option value="unknown">Needs info</option>
        </select>
        <select className={`select ${filter.controller ? "is-set" : ""}`} aria-label="Control system" value={filter.controller ?? ""} onChange={(e) => set({ controller: e.target.value || undefined })}>
          <option value="">Any robot</option>
          <option value="roborio">roboRIO</option>
          <option value="systemcore">Systemcore</option>
        </select>
        <select className={`select ${filter.tag ? "is-set" : ""}`} aria-label="Tag" value={filter.tag ?? ""} onChange={(e) => set({ tag: e.target.value || undefined })}>
          <option value="">Any tag</option>
          {facets.tags.map((f) => (
            <option key={f.value} value={f.value}>
              {f.value} ({f.count})
            </option>
          ))}
        </select>
        <select className={`select ${filter.uploader ? "is-set" : ""}`} aria-label="Uploader" value={filter.uploader ?? ""} onChange={(e) => set({ uploader: e.target.value || undefined })}>
          <option value="">Anyone</option>
          {facets.uploaders.map((f) => (
            <option key={f.value} value={f.value}>
              {f.value}
            </option>
          ))}
        </select>
        <select className={`select ${datePreset !== "any" ? "is-set" : ""}`} aria-label="Dates" value={datePreset} onChange={(e) => pickDates(e.target.value)}>
          <option value="any">Any date</option>
          <option value="7">Last 7 days</option>
          <option value="30">Last 30 days</option>
          <option value="year">This year</option>
          <option value="custom">Pick dates</option>
        </select>
        {datePreset === "custom" && (
          <span className="date-range">
            <label>
              <span className="sr-only">From date</span>
              <input type="date" className="input num" value={filter.dateFrom ?? ""} onChange={(e) => set({ dateFrom: e.target.value || undefined })} />
            </label>
            <span className="faint" aria-hidden="true">
              to
            </span>
            <label>
              <span className="sr-only">To date</span>
              <input type="date" className="input num" value={filter.dateTo ?? ""} onChange={(e) => set({ dateTo: e.target.value || undefined })} />
            </label>
          </span>
        )}
        {filtered && (
          <button className="btn btn--quiet btn--small" onClick={clearAll}>
            <X size={14} aria-hidden="true" /> Clear
          </button>
        )}
      </div>

      {error && <div className="banner">Can't read the catalog: {error}</div>}

      <div className="logs__body">
      <div className="logs__main">
      <div className="grid" role="grid" aria-rowcount={total + 1} aria-label="Logs">
        <div className="grid__head" role="row" aria-rowindex={1}>
          {columns.map((c) => {
            const active = c.key && filter.sort === c.key;
            return (
              <div key={c.label} className={`grid__th ${c.cls}`} role="columnheader" aria-sort={active ? (filter.desc ? "descending" : "ascending") : undefined}>
                {c.key ? (
                  <button className="th-btn" onClick={() => setSort(c.key!)}>
                    {c.label}
                    {active && (filter.desc ? <ArrowDown size={12} aria-hidden="true" /> : <ArrowUp size={12} aria-hidden="true" />)}
                  </button>
                ) : (
                  c.label
                )}
              </div>
            );
          })}
        </div>
        <div className="grid__body" ref={bodyRef} onScroll={onScroll}>
          {catalogSize === 0 ? (
            <div className="empty">
              <Mascot />
              <div className="empty__body">
                <h2 className="poster">
                  No logs <span className="poster__accent">yet</span>
                </h2>
                <p>Plug into the robot and pull, drop .wpilog files on this window, or import a folder. Teammates' uploads show up here on their own.</p>
                <div className="btn-row">
                  <Primary onClick={() => onView("robot")}>Go to Robot</Primary>
                  <button className="btn" onClick={importFolder}>
                    Import a folder
                  </button>
                </div>
              </div>
            </div>
          ) : rows.length === 0 && catalogSize != null && filtered ? (
            <div className="empty empty--small">
              <div className="empty__body">
                <h2 className="section-title">Nothing matches</h2>
                <p>No log fits all of those filters.</p>
                <button className="btn" onClick={clearAll}>
                  Clear filters
                </button>
              </div>
            </div>
          ) : (
            <div style={{ height: rows.length * ROW_H, position: "relative" }}>
              {visible.map((r, i) => {
                const idx = first + i;
                return (
                  <div
                    key={r.id}
                    role="row"
                    aria-rowindex={idx + 2}
                    aria-selected={r.id === selected}
                    className="grid__row"
                    style={{ transform: `translateY(${idx * ROW_H}px)` }}
                    onClick={() => setSelected(r.id === selected ? null : r.id)}
                    onDoubleClick={() => void openSelected(r)}
                  >
                    <div role="gridcell" className="c-name mono" title={r.name}>
                      {r.name}
                    </div>
                    <div role="gridcell" className="c-event" title={r.event ?? undefined}>
                      {r.event ?? <span className="faint">None</span>}
                    </div>
                    <div role="gridcell" className="c-match num">
                      {r.matchLabel ?? ""}
                    </div>
                    <div role="gridcell" className="c-date num">
                      {date(r.sortTime)}
                    </div>
                    <div role="gridcell" className="c-size num">
                      {bytes(r.sizeBytes)}
                    </div>
                    <div role="gridcell" className="c-uploader" title={r.uploaderEmail ?? undefined}>
                      {r.uploaderName ?? r.uploaderEmail ?? ""}
                    </div>
                    <div role="gridcell" className="c-tags">
                      {r.tags.slice(0, 2).map((t) => (
                        <span key={t} className="tag">
                          {t}
                        </span>
                      ))}
                      {r.tags.length > 2 && <span className="tag num">+{r.tags.length - 2}</span>}
                    </div>
                    <div role="gridcell" className="c-status" title={r.controller === "unknown" ? undefined : controllerLabel(r.controller)}>
                      <span className={`kind kind--${r.kind}`}>{kindLabel(r.kind)}</span>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
      </div>
      {selRow && (
        <LogDrawer
          row={selRow}
          facets={facets}
          toasts={toasts}
          onClose={() => setSelected(null)}
          working={working?.id === selRow.id ? working.what : working ? "other" : null}
          onOpen={() => void openSelected(selRow)}
          onReveal={() => void fetchLog(selRow, "reveal")}
          onSaved={(row) => setRows((rs) => rs.map((r) => (r.id === row.id ? row : r)))}
          onTrashed={() => {
            setSelected(null);
            void load(effective, true);
          }}
        />
      )}
      </div>
    </div>
  );
}
