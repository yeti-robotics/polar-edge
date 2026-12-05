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
      const input = await waitFor("the search box", () => document.querySelector<HTMLInputElement>(".search input"));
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
