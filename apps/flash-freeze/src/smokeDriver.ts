// The CI smoke test's UI driver. It only loads when Rust says this is a smoke
// run (FLASHFREEZE_SMOKE set). It clicks through the real screens against the
// demo and reports each step, so a broken screen fails CI on every platform.
import { api } from "./api";
import type { View } from "./components/Rail";

type Step = { name: string; ok: boolean; detail?: string };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function waitFor<T>(what: string, fn: () => T | null | undefined | false, ms = 20000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = fn();
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(100);
  }
}

const all = (sel: string) => Array.from(document.querySelectorAll<HTMLElement>(sel));
const text = (e: Element | null) => (e?.textContent ?? "").trim();
const button = (label: string) => all("button").find((b) => text(b).includes(label) && !(b as HTMLButtonElement).disabled);

function type(el: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

function choose(label: string, value: string) {
  const trigger = button("Filters");
  if (!trigger) throw new Error("no Filters button on the page");
  trigger.click();
  const dialog = document.querySelector<HTMLDialogElement>('dialog[open][aria-labelledby="log-filter-title"]');
  const el = dialog?.querySelector<HTMLSelectElement>(`select[aria-label="${label}"]`);
  const done = Array.from(dialog?.querySelectorAll("button") ?? []).find((b) => text(b) === "Done");
  if (!el || !done) throw new Error(`no ${label} filter or Done button in the open dialog`);
  Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(el, value);
  el.dispatchEvent(new Event("change", { bubbles: true }));
  done.click();
}

/** Logs the list says it has: the grid's row count, less its header row. */
const listed = () => Number(document.querySelector(".grid")?.getAttribute("aria-rowcount") ?? 0) - 1;

function key(k: string) {
  window.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
}

export async function runSmokeUi(setView: (v: View) => void): Promise<void> {
  const steps: Step[] = [];
  const step = async (name: string, fn: () => Promise<void>) => {
    try {
      await fn();
      steps.push({ name, ok: true });
    } catch (e) {
      steps.push({ name, ok: false, detail: `${e instanceof Error ? e.message : e} | page: ${text(document.querySelector(".main") ?? document.body).replace(/\s+/g, " ").slice(0, 300)}` });
      throw e;
    }
  };
  try {
    await step("shell shows the rail and status bar", async () => {
      await waitFor("the rail", () => document.querySelector(".rail"));
      await waitFor("the status bar", () => text(document.querySelector(".status")).includes("Demo Drive"));
    });
    await step("logs table lists the catalog", async () => {
      setView("logs");
      await waitFor("log rows", () => all(".grid__row").length > 5);
    });
    let firstName = "";
    await step("search filters the table", async () => {
      const before = all(".grid__row").length;
      const input = await waitFor("the search box", () => document.querySelector<HTMLInputElement>("[role=search] input[type=search]"));
      type(input, "NCWAK");
      await waitFor("fewer rows", () => all(".grid__row").length > 0 && all(".grid__row").length < before && all(".grid__row").every((r) => text(r).includes("NCWAK")));
      firstName = text(all(".grid__row")[0].querySelector(".c-name"));
    });
    await step("arrow keys open the detail drawer", async () => {
      key("ArrowDown");
      await waitFor("the drawer", () => text(document.querySelector(".drawer__title")) === firstName);
    });
    await step("tags save to Drive", async () => {
      const tagField = await waitFor("the tag field", () => document.querySelector<HTMLInputElement>(".tags-input__field"));
      type(tagField, "smoke-test");
      (await waitFor("Save", () => button("Save to Drive"))).click();
      const end = Date.now() + 10000;
      let found = 0;
      while (!found && Date.now() < end) {
        await sleep(200);
        found = (await api.queryLogs({ tag: "smoke-test" })).total;
      }
      if (!found) throw new Error("the tag never reached the catalog");
    });
    await step("Escape closes the drawer", async () => {
      (document.activeElement as HTMLElement | null)?.blur();
      key("Escape");
      await waitFor("the drawer to close", () => !document.querySelector(".drawer"));
    });
    await step("filters narrow the list, alone and together", async () => {
      const clear = await waitFor("Clear filters", () => all("[role=search] button").find((b) => text(b) === "Clear"));
      clear.click();
      const total = (await api.queryLogs({})).catalogSize;
      await waitFor("the whole catalog again", () => listed() === total);

      choose("Event", "NCWAK");
      const ncwak = (await api.queryLogs({ event: "NCWAK" })).total;
      await waitFor("only NCWAK logs", () => listed() === ncwak && all(".grid__row .c-event").every((c) => text(c) === "NCWAK"));
      if (!(ncwak > 0 && ncwak < total)) throw new Error(`the demo should have some NCWAK logs and some others (${ncwak} of ${total})`);

      // Every NCWAK demo log has a match label, so "narrows" is checked across the whole
      // catalog, where the unlabelled logs are practice.
      choose("Type", "match");
      const ncwakMatches = (await api.queryLogs({ event: "NCWAK", kind: "match" })).total;
      await waitFor("NCWAK matches only", () => listed() === ncwakMatches && all(".grid__row .kind").every((k) => k.classList.contains("kind--match")));
      choose("Event", "");
      const matches = (await api.queryLogs({ kind: "match" })).total;
      await waitFor("matches only", () => listed() === matches && all(".grid__row .kind").every((k) => k.classList.contains("kind--match")));
      if (!(matches > 0 && matches < total)) throw new Error(`the demo has practice logs too, so Type should narrow it (${matches} of ${total})`);

      choose("Type", "");
      choose("Tag", "auto");
      const auto = (await api.queryLogs({ tag: "auto" })).total;
      await waitFor("only auto-tagged logs", () => listed() === auto && auto > 0);
      choose("Tag", "");
      await waitFor("the whole catalog again", () => listed() === total);
    });
    await step("the activity filter separates logs that sat disabled from logs that drove", async () => {
      const total = (await api.queryLogs({})).catalogSize;
      const idle = await api.queryLogs({ enabledMax: 30, limit: 5000 });
      const drove = await api.queryLogs({ enabledMin: 30, limit: 5000 });
      if (!(idle.total > 0 && drove.total > 0)) throw new Error(`the demo should have both kinds of log (sat disabled ${idle.total}, drove ${drove.total})`);
      if (idle.rows.some((r) => !r.modes || r.modes.auto + r.modes.teleop + r.modes.test >= 30)) throw new Error("the sat-disabled filter let in a log that drove");
      choose("Activity", "idle");
      await waitFor("only the logs that sat disabled", () => listed() === idle.total);
      choose("Activity", "drove");
      await waitFor("only the logs that drove", () => listed() === drove.total);
      if (!all(".grid__row .c-on").some((c) => /^\d+:\d\d/.test(text(c)))) throw new Error("the Enabled column shows no times");
      choose("Activity", "any");
      await waitFor("the whole catalog again", () => listed() === total);
    });
    await step("the robot filter shows one robot's logs", async () => {
      const total = (await api.queryLogs({})).catalogSize;
      const serial = (await api.facets()).serials[0]?.value;
      if (!serial) throw new Error("the demo logs should carry serial numbers");
      const mine = (await api.queryLogs({ serial, limit: 5000 })).rows;
      if (!(mine.length > 0 && mine.length < total)) throw new Error(`a robot should narrow the list (${mine.length} of ${total})`);
      choose("Robot", serial);
      await waitFor("only that robot's logs", () => listed() === mine.length);
      choose("Robot", "");
      await waitFor("the whole catalog again", () => listed() === total);
    });
    await step("shift-click ticks a range of logs", async () => {
      const cells = await waitFor("tick boxes", () => (all(".grid__body .c-check").length >= 4 ? all(".grid__body .c-check") : null));
      cells[0].click();
      cells[3].dispatchEvent(new MouseEvent("click", { bubbles: true, shiftKey: true }));
      await waitFor("four ticked", () => text(document.querySelector(".bulk__count")).startsWith("4 "));
      if (document.querySelector(".drawer")) throw new Error("ticking a log opened the drawer");
      key("Escape");
      await waitFor("the ticks to clear", () => !document.querySelector(".bulk"));
    });
    await step("ticking all that a filter matches tags them in one go", async () => {
      choose("Event", "NCWAK");
      const mine = (await api.queryLogs({ event: "NCWAK", limit: 5000 })).rows;
      await waitFor("the NCWAK logs", () => listed() === mine.length);
      const editable = mine.filter((r) => r.canEdit).length;
      if (!editable) throw new Error("the demo has no NCWAK log this user can edit");

      const all_ = await waitFor("the select-all box", () => document.querySelector<HTMLInputElement>(".grid__head .c-check input"));
      all_.click();
      await waitFor("every NCWAK log ticked", () => text(document.querySelector(".bulk__count")).startsWith(`${mine.length} `));
      const autoBefore = (await api.queryLogs({ event: "NCWAK", tag: "auto" })).total;
      if (!autoBefore) throw new Error("the demo should have NCWAK logs tagged auto");
      type(await waitFor("the tag field", () => document.querySelector<HTMLInputElement>(".bulk__field")), "bulk-smoke");
      (await waitFor("Add tags", () => button("Add tags"))).click();

      const end = Date.now() + 15000;
      let tagged = (await api.queryLogs({ tag: "bulk-smoke", limit: 5000 })).rows;
      while (tagged.length < editable && Date.now() < end) {
        await sleep(200);
        tagged = (await api.queryLogs({ tag: "bulk-smoke", limit: 5000 })).rows;
      }
      if (tagged.length !== editable) throw new Error(`${tagged.length} logs got the tag, expected the ${editable} editable NCWAK logs`);
      const stray = tagged.find((r) => r.event !== "NCWAK");
      if (stray) throw new Error(`${stray.name} is not an NCWAK log but was tagged`);
      const autoAfter = (await api.queryLogs({ event: "NCWAK", tag: "auto" })).total;
      if (autoAfter !== autoBefore) throw new Error(`tagging changed the logs tagged auto: ${autoBefore} before, ${autoAfter} after`);

      key("Escape");
      await waitFor("the ticks to clear", () => !document.querySelector(".bulk"));
      choose("Event", "");
      await waitFor("the whole catalog again", () => listed() > mine.length);
    });
    await step("robot view flips between control systems", async () => {
      setView("robot");
      const sc = await waitFor("the Systemcore switch", () => all(".segmented button").find((b) => text(b) === "Systemcore"));
      sc.click();
      await waitFor("Systemcore selected", () => sc.getAttribute("aria-checked") === "true");
      if ((await api.robotStatus()).controller !== "systemcore") throw new Error("the toggle didn't reach Rust");
      const rio = all(".segmented button").find((b) => text(b) === "roboRIO")!;
      rio.click();
      await waitFor("roboRIO selected", () => rio.getAttribute("aria-checked") === "true");
      await waitFor("the robot found", () => text(document.querySelector(".connect")).includes("roboRIO found"), 30000);
    });
    await step("queue view shows stored uploads", async () => {
      setView("queue");
      await waitFor("a stored upload", () => all(".job--done").length > 0 || all(".job--duplicate").length > 0, 30000);
    });
    await step("settings view loads", async () => {
      setView("settings");
      await waitFor("the settings form", () => text(document.querySelector(".page-head__title")) === "Settings" && !!document.querySelector(".settings__section"));
    });
    await step("robot names save to Drive and show in the logs list", async () => {
      await waitFor("the robot list", () => all(".robots__row").length >= 3);
      const unnamed = all(".robots__row").find((r) => r.querySelector<HTMLInputElement>("input.mono")?.value === "03260B11");
      if (!unnamed) throw new Error("the demo's third robot (03260B11) should be listed, unnamed");
      type(unnamed.querySelectorAll("input")[1], "Smoke bot");
      (await waitFor("Save robot names", () => button("Save robot names"))).click();
      const end = Date.now() + 10000;
      let named = false;
      while (!named && Date.now() < end) {
        await sleep(200);
        named = (await api.robotMap(true)).robots.some((r) => r.serial === "03260B11" && r.name === "Smoke bot");
      }
      if (!named) throw new Error("the robot name never reached Drive");
      setView("logs");
      await waitFor("robot names in the list", () => all(".grid__row .c-robot").some((c) => /Hopper|Practice bot|Smoke bot/.test(text(c))));
    });
    await step("scanning existing logs reads the ones that were already in Drive", async () => {
      const before = await api.scanStatus();
      if (!before.unread.readable) throw new Error("the demo should have logs left to read");
      setView("settings");
      (await waitFor("the scan button", () => button("Scan"))).click();
      const end = Date.now() + 30000;
      let s = await api.scanStatus();
      while ((s.running || s.unread.readable > 0) && Date.now() < end) {
        await sleep(200);
        s = await api.scanStatus();
      }
      if (s.unread.readable > 0 || s.failed > 0) throw new Error(`the scan left ${s.unread.readable} unread, ${s.failed} failed: ${s.lastError}`);
      const unread = (await api.queryLogs({ limit: 5000 })).rows.filter((r) => !r.modes);
      if (unread.length) throw new Error(`${unread.length} logs still show no mode times`);
    });
    await step("light theme renders", async () => {
      document.documentElement.dataset.theme = "light";
      await sleep(200);
      const bg = getComputedStyle(document.body).backgroundColor;
      const [r, g, b] = (bg.match(/\d+/g) ?? []).map(Number);
      if (!(r > 200 && g > 200 && b > 200)) throw new Error(`light background not applied: ${bg}`);
      document.documentElement.dataset.theme = "dark";
      setView("logs");
    });
  } catch {
    // The failing step is recorded; report what happened.
  }
  await api.smokeReport(steps);
}
