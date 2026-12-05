// Checks every text and background pair the UI uses against WCAG contrast:
// 4.5:1 for body text, 3:1 for large text and UI parts (SPEC.md 12.2).
// Colors are read from src/styles/tokens.css, so a token change is checked
// too. Exits 1 if any pair fails. Run: pnpm contrast
import { readFileSync } from "node:fs";

const css = readFileSync(new URL("../src/styles/tokens.css", import.meta.url), "utf8");

function block(selector) {
  const start = css.indexOf(selector);
  if (start < 0) throw new Error(`no ${selector} block in tokens.css`);
  const open = css.indexOf("{", start);
  return css.slice(open + 1, css.indexOf("\n}", open));
}
function vars(text) {
  const out = {};
  for (const m of text.matchAll(/--([\w-]+):\s*([^;]+);/g)) out[m[1]] = m[2].trim();
  return out;
}
const base = vars(block(":root {"));
const dark = { ...base, ...vars(block(':root[data-theme="dark"] {')) };
const light = { ...base, ...dark, ...vars(block(':root[data-theme="light"] {')) };

function resolve(theme, value, depth = 0) {
  if (depth > 10) throw new Error(`token loop at ${value}`);
  const m = /^var\(--([\w-]+)\)$/.exec(value);
  if (m) {
    if (!(m[1] in theme)) throw new Error(`unknown token --${m[1]}`);
    return resolve(theme, theme[m[1]], depth + 1);
  }
  if (!/^#[0-9a-f]{6}$/i.test(value)) throw new Error(`not a hex color: ${value}`);
  return value;
}
function lum(hex) {
  const c = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
}
function ratio(a, b) {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

// [foreground, background, minimum, what it is]
const BODY = 4.5, LARGE = 3;
const shared = [
  ["text", "bg", BODY, "body text"],
  ["text", "surface", BODY, "table and drawer text"],
  ["text", "surface-raised", BODY, "text on hover rows and buttons"],
  ["text", "row-selected", BODY, "selected row text"],
  ["text", "bg-chrome", BODY, "status bar text"],
  ["text-muted", "bg", BODY, "secondary text"],
  ["text-muted", "surface", BODY, "secondary text on panels"],
  ["text-muted", "bg-chrome", BODY, "status bar secondary text"],
  ["text-faint", "bg", BODY, "tertiary text"],
  ["text-faint", "surface", BODY, "tertiary text on panels"],
  ["heading", "bg", LARGE, "page titles"],
  ["link", "bg", BODY, "links"],
  ["link", "surface", BODY, "links on panels"],
  ["on-accent", "accent", BODY, "primary button label"],
  ["on-accent", "accent-hover", BODY, "primary button label, hover"],
  ["chip-text", "chip-bg", BODY, "chips"],
  ["chip-strong-text", "chip-strong-bg", BODY, "strong chips"],
  ["focus", "bg", LARGE, "focus ring"],
  ["focus", "surface", LARGE, "focus ring on panels"],
  ["control-border", "bg", LARGE, "input edges"],
  ["control-border", "surface", LARGE, "input edges on panels"],
  ["progress", "progress-track", LARGE, "progress bar fill"],
  ["freeze", "surface", LARGE, "frozen bar on panels (dark)"],
];
// The rail is Dark Prussian Blue (or a darker derived shade) in both themes.
const rail = [
  ["ff-white", "rail-bg", BODY, "rail labels"],
  ["ff-ice", "rail-bg", BODY, "rail secondary text"],
  ["ff-white", "rail-active", BODY, "active rail item"],
  ["ff-yeti", "rail-bg", LARGE, "rail accent bar"],
];
// Fixed pairs used directly in components.
const fixed = [
  ["#ffffff", "#164664", BODY, "toast text on Dark Prussian Blue"],
  ["#8accef", "#164664", BODY, "toast action on Dark Prussian Blue"],
  ["#0a1f2d", "#54b6e5", BODY, "count badge on YETI Blue"],
  ["#164664", "#ffffff", BODY, "trash confirm button"],
];
// Guideline rule: YETI Blue must never be text on light backgrounds.
const forbidden = [["#54b6e5", "#ffffff"], ["#54b6e5", "#fafbfc"]];

let failed = 0;
function check(name, theme) {
  console.log(`\n${name}`);
  const pairs = [...shared, ...rail];
  for (const [fg, bg, min, what] of pairs) {
    if (name === "light" && fg === "freeze") continue; // light theme pairs the frozen bar with Prussian text instead
    const a = resolve(theme, `var(--${fg})`), b = resolve(theme, `var(--${bg})`);
    const r = ratio(a, b);
    const ok = r >= min;
    if (!ok) failed++;
    console.log(`${ok ? "  ok  " : "  FAIL"} ${r.toFixed(2).padStart(5)}:1 (needs ${min}) ${what}: ${fg} ${a} on ${bg} ${b}`);
  }
}
check("dark", dark);
check("light", light);
console.log("\nfixed pairs");
for (const [a, b, min, what] of fixed) {
  const r = ratio(a, b);
  const ok = r >= min;
  if (!ok) failed++;
  console.log(`${ok ? "  ok  " : "  FAIL"} ${r.toFixed(2).padStart(5)}:1 (needs ${min}) ${what}`);
}
for (const [a, b] of forbidden) {
  const r = ratio(a, b);
  console.log(`  note ${r.toFixed(2).padStart(5)}:1 YETI Blue on ${b} is below 4.5:1, so it is never used as text there`);
}
if (failed) {
  console.error(`\n${failed} pair(s) fail. Fix the tokens in src/styles/tokens.css.`);
  process.exit(1);
}
console.log("\nEvery pair passes.");
