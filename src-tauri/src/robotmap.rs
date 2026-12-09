//! Which robot a controller serial number belongs to. The team keeps this as a
//! plain text file, `.flash-freeze/robots.txt`, inside the Drive logs folder, so
//! everyone sees the same names and anyone can fix it in the Drive website:
//!
//! ```text
//! # Flash Freeze robot names. One robot per line: serial number = name.
//! 03260A73 = Hopper
//! 0319C2D4 = Practice bot
//! ```
//!
//! The logs themselves only carry the serial; the name is looked up when shown,
//! so renaming a robot never rewrites a log.

use serde::{Deserialize, Serialize};

use crate::logmeta::clean_serial;

pub const MAX_NAME_LEN: usize = 40;
pub const MAX_ROBOTS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RobotEntry {
    pub serial: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RobotMap {
    pub robots: Vec<RobotEntry>,
}

const HEADER: &str = "# Flash Freeze robot names. One robot per line: serial number = name.\n\
# Edit here or in Flash Freeze under Settings, Robots. Lines starting with # are ignored.\n";

impl RobotMap {
    /// Read the file leniently: comments and blank lines are skipped, `SERIAL = Name`
    /// (or a tab or space between them) is accepted, and a line that makes no sense is
    /// ignored rather than failing the whole file. A repeated serial keeps its last name.
    pub fn parse(text: &str) -> Self {
        let mut robots: Vec<RobotEntry> = Vec::new();
        for line in text.lines() {
            let line = line.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let split = line.split_once('=').or_else(|| line.split_once(char::is_whitespace));
            let Some((serial, name)) = split else { continue };
            let (Some(serial), name) = (clean_serial(serial), tidy_name(name)) else { continue };
            if name.is_empty() {
                continue;
            }
            match robots.iter_mut().find(|r| r.serial == serial) {
                Some(r) => r.name = name,
                None => robots.push(RobotEntry { serial, name }),
            }
        }
        RobotMap { robots }
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from(HEADER);
        for r in &self.robots {
            out.push_str(&format!("{} = {}\n", r.serial, r.name));
        }
        out
    }

    /// Check a list typed into Settings. Serials are normalised; blank rows dropped.
    pub fn from_form(entries: &[RobotEntry]) -> Result<Self, String> {
        let mut robots: Vec<RobotEntry> = Vec::new();
        for e in entries {
            let (serial, name) = (e.serial.trim(), tidy_name(&e.name));
            if serial.is_empty() && name.is_empty() {
                continue;
            }
            let Some(serial) = clean_serial(serial) else {
                return Err(format!("\"{}\" isn't a serial number. Copy it from a log, like 03260A73.", e.serial.trim()));
            };
            if serial.contains('=') || serial.contains(char::is_whitespace) {
                return Err("Serial numbers can't contain spaces or an = sign.".into());
            }
            if name.is_empty() {
                return Err(format!("Give {serial} a name, or remove it."));
            }
            if name.chars().count() > MAX_NAME_LEN {
                return Err(format!("Robot names top out at {MAX_NAME_LEN} characters."));
            }
            if robots.iter().any(|r| r.serial == serial) {
                return Err(format!("{serial} is listed twice."));
            }
            robots.push(RobotEntry { serial, name });
        }
        if robots.len() > MAX_ROBOTS {
            return Err(format!("That's more than {MAX_ROBOTS} robots."));
        }
        Ok(RobotMap { robots })
    }

    pub fn name_for(&self, serial: &str) -> Option<&str> {
        self.robots.iter().find(|r| r.serial.eq_ignore_ascii_case(serial)).map(|r| r.name.as_str())
    }
}

/// One line, single spaces, nothing that would break the file format.
fn tidy_name(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str, n: &str) -> RobotEntry {
        RobotEntry { serial: s.into(), name: n.into() }
    }

    #[test]
    fn writes_and_reads_back() {
        let map = RobotMap { robots: vec![e("03260A73", "Hopper"), e("0319C2D4", "Practice bot")] };
        let text = map.to_text();
        assert!(text.starts_with('#'));
        assert!(text.contains("03260A73 = Hopper\n"));
        assert_eq!(RobotMap::parse(&text), map);
    }

    #[test]
    fn reads_what_a_person_might_type_in_drive() {
        let m = RobotMap::parse("\u{feff}# mine\n\n03260a73=Hopper\r\n0319C2D4\tPractice  bot \nnonsense\nAB12 =\n03260A73 = Hopper 2\n");
        assert_eq!(m.robots, vec![e("03260A73", "Hopper 2"), e("0319C2D4", "Practice bot")]);
        assert_eq!(m.name_for("03260a73"), Some("Hopper 2"));
        assert_eq!(m.name_for("nope"), None);
        assert_eq!(RobotMap::parse(""), RobotMap::default());
    }

    #[test]
    fn checks_the_settings_form() {
        let ok = RobotMap::from_form(&[e(" 03260a73 ", " Hopper "), e("", ""), e("0319C2D4", "Practice")]).unwrap();
        assert_eq!(ok.robots, vec![e("03260A73", "Hopper"), e("0319C2D4", "Practice")]);
        assert!(RobotMap::from_form(&[e("03260A73", "")]).is_err(), "a serial needs a name");
        assert!(RobotMap::from_form(&[e("", "Hopper")]).is_err(), "a name needs a serial");
        assert!(RobotMap::from_form(&[e("03260A73", "A"), e("03260a73", "B")]).is_err(), "no repeats");
        assert!(RobotMap::from_form(&[e("03260A73", &"x".repeat(41))]).is_err());
        assert!(RobotMap::from_form(&[e("a=b", "x")]).is_err());
        assert!(RobotMap::from_form(&[e("03 26", "x")]).is_err());
    }
}
