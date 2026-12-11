// Builds the updater manifest (latest.json) for a release from its signed
// assets, once every platform has uploaded. Format per the Tauri v2 updater
// docs: a version, notes, pub_date, and one { signature, url } per platform
// key (darwin-aarch64, darwin-x86_64, windows-x86_64). Tauri validates the
// whole file before the version, so a missing platform fails here instead.
//
// Usage: node scripts/latest-json.mjs <tag> <owner/repo>   (needs the gh CLI)
import { execFileSync } from "node:child_process";

const [tag, repo] = process.argv.slice(2);
const version = /^flash-freeze-v(\d+\.\d+\.\d+)$/.exec(tag)?.[1];
if (!version || !repo) {
  console.error("usage: node scripts/latest-json.mjs <tag> <owner/repo>");
  process.exit(2);
}
const gh = (...args) => execFileSync("gh", args, { encoding: "utf8" });
const release = JSON.parse(gh("release", "view", tag, "--repo", repo, "--json", "assets,body"));
const assets = release.assets.map((a) => a.name);

/** The asset matching `test`, and its .sig contents. Exactly one must match. */
function platform(key, test) {
  const found = assets.filter((n) => test(n) && assets.includes(`${n}.sig`));
  if (found.length !== 1) {
    console.error(`${key}: expected one signed asset, found ${found.length}: ${found.join(", ") || "none"}`);
    console.error(`assets: ${assets.join(", ")}`);
    process.exit(1);
  }
  const name = found[0];
  const signature = gh("release", "download", tag, "--repo", repo, "--pattern", `${name}.sig`, "--output", "-").trim();
  return { signature, url: `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(name)}` };
}

const isMacBundle = (n) => n.endsWith(".app.tar.gz");
const manifest = {
  version,
  notes: release.body || "",
  pub_date: new Date().toISOString(),
  platforms: {
    "darwin-aarch64": platform("darwin-aarch64", (n) => isMacBundle(n) && /aarch64|arm64/i.test(n)),
    "darwin-x86_64": platform("darwin-x86_64", (n) => isMacBundle(n) && /x64|x86_64|intel/i.test(n)),
    // With createUpdaterArtifacts: true the NSIS installer itself is the signed update.
    "windows-x86_64": platform("windows-x86_64", (n) => /-setup\.exe$/i.test(n)),
  },
};
process.stdout.write(JSON.stringify(manifest, null, 2) + "\n");
