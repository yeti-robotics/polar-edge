//! Opening a log in AdvantageScope: the path set in Settings, else a likely
//! install location, else whatever app the OS opens `.wpilog` files with.
//!
//! The search locations are best guesses (not documented by AdvantageScope or
//! WPILib) and are checked on real machines in docs/TESTING.md:
//! - macOS: `/Applications/AdvantageScope.app`, `~/Applications`, and the WPILib
//!   installer's `~/wpilib/<year>/advantagescope/`.
//! - Windows: the WPILib installer's `C:\Users\Public\wpilib\<year>\advantagescope\`,
//!   and a per-user install under `%LOCALAPPDATA%\Programs\AdvantageScope`.

use std::path::{Path, PathBuf};

fn newest_year_dirs(base: &Path) -> Vec<PathBuf> {
    let mut years: Vec<PathBuf> =
        std::fs::read_dir(base).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
    years.sort();
    years.reverse();
    years
}

fn first_match(dir: &Path, ext: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            name.starts_with("advantagescope") && name.ends_with(ext)
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

/// A likely AdvantageScope install on this computer.
pub fn find_installed() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    if cfg!(target_os = "macos") {
        let mut candidates = vec![PathBuf::from("/Applications/AdvantageScope.app")];
        if let Some(h) = &home {
            candidates.push(h.join("Applications/AdvantageScope.app"));
            for y in newest_year_dirs(&h.join("wpilib")) {
                if let Some(app) = first_match(&y.join("advantagescope"), ".app") {
                    candidates.push(app);
                }
            }
        }
        return candidates.into_iter().find(|p| p.exists());
    }
    if cfg!(windows) {
        let public = std::env::var_os("PUBLIC").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Users\\Public"));
        let mut candidates = Vec::new();
        for y in newest_year_dirs(&public.join("wpilib")) {
            if let Some(exe) = first_match(&y.join("advantagescope"), ".exe") {
                candidates.push(exe);
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            candidates.push(local.join("Programs").join("AdvantageScope").join("AdvantageScope.exe"));
        }
        return candidates.into_iter().find(|p| p.exists());
    }
    None
}

/// Launch `app` (an `.app` bundle on macOS, or an executable) with `file`.
pub fn launch(app: &Path, file: &Path) -> std::io::Result<()> {
    let mut cmd = if cfg!(target_os = "macos") && app.extension().is_some_and(|e| e == "app") {
        let mut c = std::process::Command::new("open");
        c.arg("-a").arg(app).arg(file);
        c
    } else {
        let mut c = std::process::Command::new(app);
        c.arg(file);
        c
    };
    cmd.spawn().map(|_| ())
}
