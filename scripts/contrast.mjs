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
  // Translucent tones are measured where they sit: composited over a card.
  const rgba = /^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/.exec(value);
  if (rgba) {
    const under = resolve(theme, "var(--card)", depth + 1);
    const a = Number(rgba[4]);
    const mix = [1, 2, 3].map((i) => Math.round(Number(rgba[i]) * a + parseInt(under.slice(2 * i - 1, 2 * i + 1), 16) * (1 - a)));
    return "#" + mix.map((v) => v.toString(16).padStart(2, "0")).join("");
  }
  if (!/^#[0-9a-f]{6}$/i.test(value)) throw new Error(`not a color: ${value}`);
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
  ["ink", "paper", BODY, "text on the desk"],
  ["ink", "card", BODY, "text on sheets"],
  ["ink", "card-2", BODY, "text on inset panels and the table header"],
  ["ink", "fill", BODY, "text in fields and tonal buttons"],
  ["ink", "selected", BODY, "selected row text"],
  ["ink-2", "paper", BODY, "secondary text on the desk"],
  ["ink-2", "card", BODY, "secondary text on sheets"],
  ["ink-2", "card-2", BODY, "secondary text on inset panels"],
  ["ink-2", "fill", BODY, "secondary text in fields"],
  ["ink-2", "selected", BODY, "secondary text on the selected row"],
  ["ink-3", "paper", BODY, "muted text on the desk"],
  ["ink-3", "card", BODY, "muted text on sheets"],
  ["ink-3", "card-2", BODY, "muted text on inset panels"],
  ["ink-3", "fill", BODY, "placeholders in fields"],
  ["accent-ink", "paper", BODY, "accent text and links on the desk"],
  ["accent-ink", "card", BODY, "accent text and links on sheets"],
  ["accent-display", "card", LARGE, "two-tone headline accent on sheets"],
  ["accent-display", "paper", LARGE, "two-tone headline accent on the desk"],
  ["on-accent", "accent", BODY, "primary button label"],
  ["on-accent", "b7", BODY, "primary button label, hover"],
  ["card", "ink", BODY, "chosen segment and danger button"],
  ["toast-ink", "toast-bg", BODY, "toast text"],
  ["toast-link", "toast-bg", BODY, "toast action"],
  ["focus", "paper", LARGE, "focus ring on the desk"],
  ["focus", "card", LARGE, "focus ring on sheets"],
  ["part", "track", LARGE, "progress fill on the track"],
];
// Markers that carry meaning (each also has a word beside it).
const markers = {
  light: [
    ["b1", "card", LARGE, "match marker"],
    ["b4", "card", LARGE, "practice marker and live dot"],
  ],
  dark: [
    ["b6", "card", LARGE, "match marker and live dot"],
    ["b7", "card", LARGE, "practice marker"],
  ],
};
// Fixed pairs used directly in components.
const fixed = [
  ["#111111", "#ffffff", BODY, "arrow box on the primary button"],
  ["#111111", "#54b6e5", BODY, "count text on YETI Blue"],
];
// Guideline rule: YETI Blue must never be text on light backgrounds.
const forbidden = [["#54b6e5", "#ffffff"], ["#54b6e5", "#eef0f3"]];

let failed = 0;
function check(name, theme) {
  console.log(`\n${name}`);
  const pairs = [...shared, ...markers[name]];
  for (const [fg, bg, min, what] of pairs) {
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
