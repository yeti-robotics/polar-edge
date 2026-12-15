//! Bakes the team's Google OAuth client into the app, so nobody has to type
//! it in. Source, in order:
//!  1. `FLASHFREEZE_GOOGLE_CLIENT_ID` / `FLASHFREEZE_GOOGLE_CLIENT_SECRET` env vars (CI secrets)
//!  2. `src-tauri/google-oauth.json` : the "Desktop app" client JSON downloaded
//!     from Google Cloud Console, as-is. It's gitignored; never commit it.
//!
//! Without either, the app builds fine but only demo mode can sign in.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=FLASHFREEZE_GOOGLE_CLIENT_ID");
    println!("cargo:rerun-if-env-changed=FLASHFREEZE_GOOGLE_CLIENT_SECRET");
    println!("cargo:rerun-if-changed=google-oauth.json");
    println!("cargo:rerun-if-env-changed=FLASHFREEZE_SKIP_GOOGLE_OAUTH");

    // Cargo saves build script stdout. Keep credentials out of its directives
    // and overwrite stale output even when switching to a demo-only build.
    let skip = std::env::var_os("FLASHFREEZE_SKIP_GOOGLE_OAUTH").is_some();
    let client = if skip { None } else { google_client() };
    let output = std::env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR");
    let json = client.map(|(id, secret)| serde_json::json!({ "client_id": id, "client_secret": secret }));
    std::fs::write(Path::new(&output).join("google-client.json"), serde_json::to_vec(&json).unwrap())
        .expect("Could not write the desktop OAuth client");

    if !skip && json.is_none() {
        println!("cargo:warning=No Google OAuth client found. Sign-in will be unavailable in this build. See docs/SETUP.md.");
    }
    tauri_build::build()
}

fn google_client() -> Option<(String, String)> {
    let from_env = std::env::var("FLASHFREEZE_GOOGLE_CLIENT_ID")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|id| (id, std::env::var("FLASHFREEZE_GOOGLE_CLIENT_SECRET").unwrap_or_default()));
    from_env.or_else(|| read_client_file(Path::new("google-oauth.json")))
}

/// Google's download looks like `{"installed": {"client_id": "...", "client_secret": "...", ...}}`.
fn read_client_file(path: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{} is not valid JSON: {e}", path.display()));
    let c = json.get("installed").or_else(|| json.get("web")).unwrap_or(&json);
    let id = c.get("client_id")?.as_str()?.to_string();
    let secret = c.get("client_secret").and_then(|s| s.as_str()).unwrap_or_default().to_string();
    Some((id, secret))
}
