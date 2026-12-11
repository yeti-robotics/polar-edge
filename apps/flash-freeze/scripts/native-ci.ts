import { execFileSync } from "node:child_process";
import { appendFileSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { arch, platform } from "node:os";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const app = new URL("../", import.meta.url);
const crate = new URL("src-tauri/", app);
const repo = new URL("../../", app);
const rustChecks = "check:rust";
const desktopBundle = "build:desktop:bundle";

function toolVersion(command: string, args: string[]) {
  return execFileSync(command, args, { cwd: crate, encoding: "utf8" }).trim();
}

function buildBundle() {
  if (!process.env.FLASHFREEZE_DESKTOP_CACHE_KEY) {
    throw new Error("Run pnpm build:desktop:unsigned to set the native build cache key.");
  }

  rmSync(new URL("target/unsigned/release/bundle/", crate), { recursive: true, force: true });
  execFileSync(process.execPath, [require.resolve("@tauri-apps/cli/tauri.js"), "build", "--ci", "--no-sign"], {
    cwd: app,
    env: {
      ...process.env,
      // The disk-image bundler reads CI separately from Tauri's --ci option.
      CI: "true",
      CARGO_TARGET_DIR: fileURLToPath(new URL("target/unsigned/", crate)),
      FLASHFREEZE_SKIP_GOOGLE_OAUTH: "1",
    },
    stdio: "inherit",
  });
}

function runTurbo(ci: boolean, plan: boolean) {
  const toolchain = {
    platform: platform(),
    arch: arch(),
    rustc: toolVersion("rustc", ["-vV"]),
    cargo: toolVersion("cargo", ["-V"]),
  };
  const env = {
    ...process.env,
    FLASHFREEZE_DESKTOP_CACHE_KEY: JSON.stringify(toolchain),
  };
  const tasks = ci ? [rustChecks, desktopBundle] : [desktopBundle];
  const args = [require.resolve("turbo/bin/turbo"), "run", ...tasks, "--filter=flash-freeze", "--env-mode=strict"];

  if (ci) {
    Object.assign(env, {
      FLASHFREEZE_SKIP_GOOGLE_OAUTH: "1",
      FLASHFREEZE_RUST_CHECK_TOOLCHAIN: JSON.stringify({
        ...toolchain,
        image: process.env.ImageOS,
        imageVersion: process.env.ImageVersion,
        rustfmt: toolVersion("cargo", ["fmt", "--version"]),
        clippy: toolVersion("cargo", ["clippy", "--version"]),
      }),
    });
    // Each uncached task can write to the same Cargo target directory.
    args.push("--concurrency=1");
  }

  if (!plan) {
    execFileSync(process.execPath, args, { cwd: repo, env, stdio: "inherit" });
    return;
  }

  const dryRun = execFileSync(process.execPath, [...args, "--dry=json"], { cwd: repo, env, encoding: "utf8" });
  const { tasks: results } = JSON.parse(dryRun) as {
    tasks: { task: string; cache?: { status?: string } }[];
  };
  const misses = tasks.filter((task) => results.find((result) => result.task === task)?.cache?.status !== "HIT");
  const needsCargo = misses.length > 0;
  console.log(needsCargo ? `Native cache misses: ${misses.join(", ")}` : "Both native tasks are cached.");

  if (process.env.GITHUB_OUTPUT) {
    appendFileSync(process.env.GITHUB_OUTPUT, `needs-cargo=${needsCargo}\n`);
  }
}

if (process.argv[2] === "bundle") {
  buildBundle();
} else {
  runTurbo(process.argv[2] === "ci", process.argv[3] === "plan");
}
