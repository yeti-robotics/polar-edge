import { execFileSync } from "node:child_process";
import { rmSync } from "node:fs";
import { createRequire } from "node:module";
import { arch, platform } from "node:os";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const app = new URL("../", import.meta.url);
const crate = new URL("src-tauri/", app);

if (process.argv[2] === "bundle") {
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
} else {
  const rustc = execFileSync("rustc", ["-vV"], { cwd: crate, encoding: "utf8" }).trim();
  const cargo = execFileSync("cargo", ["-V"], { cwd: crate, encoding: "utf8" }).trim();
  const key = JSON.stringify({ platform: platform(), arch: arch(), rustc, cargo });
  execFileSync(
    process.execPath,
    [require.resolve("turbo/bin/turbo"), "run", "build:desktop:bundle", "--filter=flash-freeze", "--env-mode=strict"],
    {
      cwd: new URL("../../", app),
      env: { ...process.env, FLASHFREEZE_DESKTOP_CACHE_KEY: key },
      stdio: "inherit",
    },
  );
}
