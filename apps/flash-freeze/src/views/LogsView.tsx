import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, ArrowUp, FolderInput, RefreshCw, Search, SlidersHorizontal, X } from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { api, errorText, Facets, LogFilter, LogRow, on, RobotEntry, SortKey, TagSummary } from "../api";
import { PageHeader } from "../components/PageHeader";
import type { ToastApi } from "../components/Toasts";
import { bytes, clock, controllerLabel, date, enabledSecs, hasModes, kindLabel, modeBreakdown, plural } from "../format";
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
  { key: null, label: "Robot", cls: "c-robot" },
  { key: "disabled", label: "Disabled", cls: "c-off" },
  { key: "enabled", label: "Enabled", cls: "c-on" },
  { key: "size", label: "Size", cls: "c-size" },
  { key: "uploader", label: "Uploader", cls: "c-uploader" },
  { key: null, label: "Tags", cls: "c-tags" },
  { key: "kind", label: "Status", cls: "c-status" },
];

const emptyFilter: LogFilter = { sort: "time", desc: true };

/** What the robot was doing, by how long it was enabled (auto, teleop or test). */
const activities: { value: string; label: string; patch: Pick<LogFilter, "enabledMin" | "enabledMax"> }[] = [
  { value: "any", label: "Any activity", patch: {} },
  { value: "idle", label: "Sat disabled (under 30 s on)", patch: { enabledMax: 30 } },
  { value: "drove", label: "Drove (30 s or more)", patch: { enabledMin: 30 } },
  { value: "drove2", label: "Drove 2+ min", patch: { enabledMin: 120 } },
  { value: "drove5", label: "Drove 5+ min", patch: { enabledMin: 300 } },
];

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
  const [facets, setFacets] = useState<Facets>({ events: [], tags: [], uploaders: [], serials: [] });
  const [selected, setSelected] = useState<string | null>(null);
  // Logs ticked for a bulk action. Separate from `selected`, the one log open in the drawer.
  const [checked, setChecked] = useState<Set<string>>(() => new Set());
  const lastTicked = useRef(-1);
  const pickSeq = useRef(0);
  const [picking, setPicking] = useState(false);
  const [tagText, setTagText] = useState("");
  const [tagging, setTagging] = useState(false);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewH, setViewH] = useState(600);
  const [error, setError] = useState<string | null>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const filterDialog = useRef<HTMLDialogElement>(null);
  const loading = useRef(false);
  const seq = useRef(0);

  const effective = useMemo(() => ({ ...filter, text: text.trim() || undefined }), [filter, text]);

  // Ticks mean "these logs, as filtered". Change what's shown and they go, so a
  // bulk tag can never reach a log that isn't on screen. Sorting keeps them.
  const matchKey = JSON.stringify({ ...effective, sort: undefined, desc: undefined });
  useEffect(() => {
    pickSeq.current++;
    lastTicked.current = -1;
    setChecked((c) => (c.size ? new Set() : c));
  }, [matchKey]);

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

  // Which robot a serial number is. Kept in Drive, so this is a short-lived cache
  // on the Rust side; asking again after a sync is cheap.
  const [robots, setRobots] = useState<RobotEntry[]>([]);
  const loadRobots = useCallback(() => {
    api.robotMap().then((m) => setRobots(m.robots)).catch(() => {});
  }, []);
  useEffect(loadRobots, [loadRobots]);
  useEffect(() => {
    const un = on("robots-changed", loadRobots);
    return () => void un.then((f) => f());
  }, [loadRobots]);
  const robotNames = useMemo(() => new Map(robots.map((r) => [r.serial, r.name])), [robots]);

  // Teammates' uploads and edits arrive through the change feed.
  useEffect(() => {
    const un = on("catalog-changed", () => {
      void load(effective, true);
      loadFacets();
      loadRobots();
    });
    return () => void un.then((f) => f());
  }, [effective, load, loadFacets, loadRobots]);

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
  const keyState = useRef({ rows, selIndex, selRow, selected, loadMore, openSelected, ticked: 0 });
  useLayoutEffect(() => {
    keyState.current = { rows, selIndex, selRow, selected, loadMore, openSelected, ticked: checked.size };
  });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const { rows, selIndex, selRow, selected, loadMore, openSelected, ticked } = keyState.current;
      if ((e.key.toLowerCase() === "k" && (e.metaKey || e.ctrlKey)) || (e.key === "/" && !isTyping(e))) {
        e.preventDefault();
        if (!filterDialog.current?.open) searchRef.current?.focus();
        return;
      }
      if (filterDialog.current?.open) return;
      if (e.key === "Escape" && selected && !isTyping(e)) {
        setSelected(null);
        return;
      }
      if (e.key === "Escape" && ticked && !isTyping(e)) {
        setChecked(new Set());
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

  const toggleTick = (idx: number, range: boolean) => {
    const id = rows[idx]?.id;
    if (!id) return;
    const anchor = lastTicked.current;
    lastTicked.current = idx;
    setChecked((prev) => {
      const next = new Set(prev);
      const on = !prev.has(id);
      // Shift-click ticks (or unticks) everything between this row and the last one clicked.
      const [from, to] = range && anchor >= 0 ? [Math.min(anchor, idx), Math.max(anchor, idx)] : [idx, idx];
      for (let i = from; i <= to; i++) {
        const rid = rows[i]?.id;
        if (rid) on ? next.add(rid) : next.delete(rid);
      }
      return next;
    });
  };

  // Everything the filters match, including rows the list hasn't scrolled to yet.
  const tickAll = async () => {
    const mine = ++pickSeq.current;
    setPicking(true);
    try {
      const ids = await api.logIds(effective);
      if (mine === pickSeq.current) setChecked(new Set(ids));
    } catch (e) {
      toasts.error(errorText(e));
    } finally {
      if (mine === pickSeq.current) setPicking(false);
    }
  };
  const untickAll = () => {
    pickSeq.current++;
    setPicking(false);
    lastTicked.current = -1;
    setChecked(new Set());
  };

  const tagTicked = async () => {
    const tags = tagText.split(",").map((t) => t.trim()).filter(Boolean);
    if (!tags.length || !checked.size || tagging) return;
    setTagging(true);
    try {
      const s = await api.tagLogs([...checked], tags);
      const text = tagSummary(s, tags);
      if (s.failed) toasts.error(text);
      else toasts.done(text);
      setTagText("");
    } catch (e) {
      toasts.error(errorText(e));
    } finally {
      setTagging(false);
    }
  };

  const setSort = (key: SortKey) =>
    setFilter((f) => ({ ...f, sort: key, desc: f.sort === key ? !f.desc : key === "time" || key === "size" || key === "enabled" || key === "disabled" }));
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
  const [activity, setActivity] = useState("any");
  const pickActivity = (v: string) => {
    setActivity(v);
    set({ enabledMin: undefined, enabledMax: undefined, ...(activities.find((a) => a.value === v)?.patch ?? {}) });
  };
  const filtered = !!(
    text ||
    filter.event ||
    filter.kind ||
    filter.tag ||
    filter.uploader ||
    filter.serial ||
    filter.dateFrom ||
    filter.dateTo ||
    filter.enabledMin !== undefined ||
    filter.enabledMax !== undefined
  );
  const filterCount = [filter.event, filter.kind, filter.serial, filter.tag, filter.uploader, activity !== "any", datePreset !== "any"].filter(Boolean).length;
  const clearFilters = () => {
    setDatePreset("any");
    setActivity("any");
    setFilter((f) => ({ sort: f.sort, desc: f.desc }));
  };

  const clearAll = () => {
    setText("");
    clearFilters();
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
        <label className="log-search-trigger">
          <Search size={16} aria-hidden="true" />
          <span className="sr-only">Search logs</span>
          <input ref={searchRef} type="search" placeholder="Search logs" value={text} onChange={(e) => setText(e.target.value)} />
          <kbd aria-hidden="true">⌘ K</kbd>
        </label>
        <button className="btn log-filter-trigger" onClick={() => filterDialog.current?.showModal()}>
          <SlidersHorizontal size={16} aria-hidden="true" /> Filters
          {filterCount > 0 && <span className="log-filter-count" aria-label={`${filterCount} active filters`}>{filterCount}</span>}
        </button>
        {filtered && <button className="btn btn--quiet btn--small" onClick={clearAll}><X size={14} aria-hidden="true" /> Clear</button>}
      </div>

      <dialog ref={filterDialog} className="log-dialog log-filter-dialog" aria-labelledby="log-filter-title">
        <div className="log-dialog__head">
          <div><h2 id="log-filter-title">Filters</h2><p>Refine the logs shown in your catalog.</p></div>
          <button className="btn btn--icon" aria-label="Close filters" onClick={() => filterDialog.current?.close()}><X size={16} aria-hidden="true" /></button>
        </div>
        <div className="log-filter-fields">
        <label className="filter-field"><span>Event</span>
<select className={`select ${filter.event ? "is-set" : ""}`} aria-label="Event" value={filter.event ?? ""} onChange={(e) => set({ event: e.target.value || undefined })}>
          <option value="">All events</option>
          {facets.events.map((f) => (
            <option key={f.value} value={f.value}>
              {f.value} ({f.count})
            </option>
          ))}
        </select>
        </label>
        <label className="filter-field"><span>Type</span>
<select className={`select ${filter.kind ? "is-set" : ""}`} aria-label="Type" value={filter.kind ?? ""} onChange={(e) => set({ kind: e.target.value || undefined })}>
          <option value="">Any type</option>
          <option value="match">Matches</option>
          <option value="practice">Practice</option>
          <option value="unknown">Needs info</option>
        </select>
        </label>
        <label className="filter-field"><span>Robot</span>
<select className={`select ${filter.serial ? "is-set" : ""}`} aria-label="Robot" value={filter.serial ?? ""} onChange={(e) => set({ serial: e.target.value || undefined })}>
          <option value="">Any robot</option>
          {facets.serials.map((f) => (
            <option key={f.value} value={f.value}>
              {robotNames.get(f.value) ?? f.value} ({f.count})
            </option>
          ))}
        </select>
        </label>
        <label className="filter-field"><span>Activity</span>
<select className={`select ${activity !== "any" ? "is-set" : ""}`} aria-label="Activity" value={activity} onChange={(e) => pickActivity(e.target.value)}>
          {activities.map((a) => (
            <option key={a.value} value={a.value}>
              {a.label}
            </option>
          ))}
        </select>
        </label>
        <label className="filter-field"><span>Tag</span>
<select className={`select ${filter.tag ? "is-set" : ""}`} aria-label="Tag" value={filter.tag ?? ""} onChange={(e) => set({ tag: e.target.value || undefined })}>
          <option value="">Any tag</option>
          {facets.tags.map((f) => (
            <option key={f.value} value={f.value}>
              {f.value} ({f.count})
            </option>
          ))}
        </select>
        </label>
        <label className="filter-field"><span>Uploader</span>
<select className={`select ${filter.uploader ? "is-set" : ""}`} aria-label="Uploader" value={filter.uploader ?? ""} onChange={(e) => set({ uploader: e.target.value || undefined })}>
          <option value="">Anyone</option>
          {facets.uploaders.map((f) => (
            <option key={f.value} value={f.value}>
              {f.value}
            </option>
          ))}
        </select>
        </label>
        <label className="filter-field"><span>Dates</span>
<select className={`select ${datePreset !== "any" ? "is-set" : ""}`} aria-label="Dates" value={datePreset} onChange={(e) => pickDates(e.target.value)}>
          <option value="any">Any date</option>
          <option value="7">Last 7 days</option>
          <option value="30">Last 30 days</option>
          <option value="year">This year</option>
          <option value="custom">Pick dates</option>
        </select>
        </label>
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
        </div>
        <div className="log-dialog__actions">
          <button className="btn btn--quiet" onClick={clearFilters} disabled={!filterCount}>Clear filters</button>
          <button className="btn" onClick={() => filterDialog.current?.close()}>Done</button>
        </div>
      </dialog>

      {error && <div className="banner">Can't read the catalog: {error}</div>}

      <div className="logs__body">
      <div className="logs__main">
      {checked.size > 0 && (
        <div className="bulk" role="region" aria-label="Tag the selected logs">
          <span className="bulk__count">
            <span className="num">{checked.size.toLocaleString()}</span> selected
          </span>
          {checked.size < total && (
            <button className="btn btn--quiet btn--small" onClick={() => void tickAll()} disabled={picking}>
              Select all {total.toLocaleString()}
            </button>
          )}
          <input
            className="input bulk__field"
            list="ff-bulk-tags"
            placeholder="Tags to add, e.g. NCWAK, auto"
            aria-label="Tags to add to the selected logs"
            value={tagText}
            disabled={tagging}
            onChange={(e) => setTagText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void tagTicked();
              }
            }}
          />
          <datalist id="ff-bulk-tags">
            {facets.tags.map((f) => (
              <option key={f.value} value={f.value} />
            ))}
          </datalist>
          <Primary small disabled={tagging || !tagText.replace(/,/g, "").trim()} onClick={() => void tagTicked()}>
            {tagging ? "Tagging" : "Add tags"}
          </Primary>
          <button className="btn btn--quiet btn--small" onClick={untickAll} disabled={tagging}>
            Clear
          </button>
        </div>
      )}
      <div className="grid" role="grid" aria-rowcount={total + 1} aria-label="Logs">
        <div className="grid__head" role="row" aria-rowindex={1}>
          <div className="grid__th c-check" role="columnheader">
            <input
              type="checkbox"
              ref={(el) => {
                if (el) el.indeterminate = checked.size > 0 && checked.size < total;
              }}
              checked={total > 0 && checked.size >= total}
              disabled={total === 0 || picking}
              onChange={() => (checked.size ? untickAll() : void tickAll())}
              aria-label={checked.size ? "Clear selection" : `Select all ${plural(total, "log")}${filtered ? " that match" : ""}`}
              title={checked.size ? "Clear selection" : `Select all ${total.toLocaleString()}${filtered ? " that match" : ""}`}
            />
          </div>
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
                    className={`grid__row ${checked.has(r.id) ? "is-ticked" : ""}`}
                    style={{ transform: `translateY(${idx * ROW_H}px)` }}
                    onClick={() => setSelected(r.id === selected ? null : r.id)}
                    onDoubleClick={() => void openSelected(r)}
                  >
                    <div
                      role="gridcell"
                      className="c-check"
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleTick(idx, e.shiftKey);
                      }}
                      onDoubleClick={(e) => e.stopPropagation()}
                    >
                      <input type="checkbox" checked={checked.has(r.id)} onChange={() => {}} aria-label={`Select ${r.name}`} />
                    </div>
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
                    <div role="gridcell" className="c-robot" title={r.serial ? `${robotNames.get(r.serial) ?? "Unnamed robot"}, serial ${r.serial}` : undefined}>
                      {r.serial ? robotNames.get(r.serial) ?? <span className="faint mono">{r.serial}</span> : ""}
                    </div>
                    <div role="gridcell" className="c-off num" title={hasModes(r.modes) ? "Time the robot was disabled" : r.modes ? "No Driver Station data in this log" : "Not read yet: Settings, Scan existing logs"}>
                      {hasModes(r.modes) ? clock(r.modes.disabled) : <span className="faint">&ndash;</span>}
                    </div>
                    <div role="gridcell" className="c-on num" title={hasModes(r.modes) ? `Enabled: ${modeBreakdown(r.modes) || "no time"}` : undefined}>
                      {hasModes(r.modes) ? clock(enabledSecs(r.modes)) : <span className="faint">&ndash;</span>}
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
          robotName={selRow.serial ? robotNames.get(selRow.serial) ?? null : null}
          facets={facets}
          toasts={toasts}
          onClose={() => setSelected(null)}
          working={working?.id === selRow.id ? working.what : working ? "other" : null}
          onOpen={() => void openSelected(selRow)}
          onReveal={() => void fetchLog(selRow, "reveal")}
          onSaved={(row) => setRows((rs) => rs.map((r) => (r.id === row.id ? row : r)))}
          onTrashed={() => {
            setChecked((c) => {
              if (!c.has(selRow.id)) return c;
              const n = new Set(c);
              n.delete(selRow.id);
              return n;
            });
            setSelected(null);
            void load(effective, true);
          }}
        />
      )}
      </div>
    </div>
  );
}

/** One line for the toast after a bulk tag: what changed, and what didn't and why. */
function tagSummary(s: TagSummary, tags: string[]): string {
  const label = tags.map((t) => `"${t}"`).join(", ");
  const parts: string[] = [];
  if (s.updated) parts.push(`Tagged ${plural(s.updated, "log")} ${label}. Teammates see it on their next sync.`);
  else if (!s.failed && !s.notAllowed) parts.push(`Every one of those logs already had ${label}.`);
  if (s.updated && s.unchanged) parts.push(`${s.unchanged} already had it.`);
  if (s.notAllowed) parts.push(`${plural(s.notAllowed, "log")} skipped: Drive doesn't let you edit ${s.notAllowed === 1 ? "it" : "them"}.`);
  if (s.failed) parts.push(`${s.failed} failed${s.firstError ? `: ${s.firstError}` : ""}.`);
  return parts.join(" ");
}
