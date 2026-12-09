//! Log filenames and log metadata.
//!
//! WPILib names robot logs like this (verified against the DataLogManager source):
//! - 2026 and earlier (roboRIO): `FRC_TBD_{random}.wpilog` until the Driver Station
//!   connects, then `FRC_yyyyMMdd_HHmmss.wpilog` (UTC), and with the FMS attached
//!   `FRC_yyyyMMdd_HHmmss_{event}_{P|Q|E|_}{match}.wpilog`.
//! - 2027 (Systemcore): the same shapes with a `WPILIB_` prefix, match letters
//!   P, Q, E or T, and rotated match logs get a segment suffix (`Q123.2.wpilog`).
//!
//! AdvantageKit (`WPILOGWriter`) names its logs `akit_yy-MM-dd_HH-mm-ss`, then
//! `_{event}` when the Driver Station knows the event name, then `_{p|q|e}{match}`
//! when it knows the match, all lowercase, in the robot's clock. Many teams log with
//! it, so those names are read too.
//!
//! The parser is forgiving: anything it can't read becomes `Kind::Unknown` and the
//! user fills it in. Short fields are stored in the Drive file's `appProperties`,
//! notes in its `description`.

use std::collections::BTreeMap;

use chrono::{NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::drive::{MetadataPatch, RemoteFile, MAX_APP_PROPERTIES, PROPERTY_MAX_BYTES};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Match,
    Practice,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Controller {
    Roborio,
    Systemcore,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Robot,
    Usb,
    Folder,
    DriverStation,
    #[default]
    Manual,
}

macro_rules! str_enum {
    ($t:ty { $($v:ident => $s:literal),+ $(,)? }) => {
        impl $t {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$v => $s),+ }
            }
            pub fn parse(s: &str) -> Option<Self> {
                match s { $($s => Some(Self::$v),)+ _ => None }
            }
        }
    };
}
str_enum!(Kind { Match => "match", Practice => "practice", Unknown => "unknown" });
str_enum!(Controller { Roborio => "roborio", Systemcore => "systemcore", Unknown => "unknown" });
str_enum!(Source { Robot => "robot", Usb => "usb", Folder => "folder", DriverStation => "driver_station", Manual => "manual" });

/// What a filename says about a log.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Parsed {
    /// RFC 3339 UTC, e.g. `2026-03-15T18:30:12Z`.
    pub log_time_utc: Option<String>,
    pub kind: Kind,
    pub event: Option<String>,
    /// e.g. `Q12`, `E3`, `P1`.
    pub match_label: Option<String>,
    /// Rotated match log segment (`Q123.2.wpilog` is segment 2).
    pub segment: Option<u32>,
    /// From the prefix: `FRC_` is roboRIO era, `WPILIB_` is Systemcore. Only a hint.
    pub controller_hint: Controller,
    /// A `..._TBD_...` file: the robot hasn't named it yet (still being written,
    /// or left over from a run with no Driver Station).
    pub is_temp: bool,
}

/// Bump when `parse_filename` learns to read more names. A catalog built by an
/// older parser is rebuilt from Drive once, so existing logs pick up the new tags.
pub const PARSER_VERSION: &str = "2";

pub fn is_log_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".wpilog")
}

/// Temporary names: `FRC_TBD_...` (roboRIO) and `WPILIB_TBD_...` (2027 WPILib source;
/// the 2027 docs spell it `WPILib_TBD_`, so case is ignored).
pub fn is_temp_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    up.starts_with("FRC_TBD_") || up.starts_with("WPILIB_TBD_")
}

pub fn parse_filename(name: &str) -> Parsed {
    let mut out = Parsed::default();
    let Some(stem) = strip_ext(name) else { return out };
    if stem.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("akit_")) {
        return parse_advantagekit(&stem[5..]);
    }
    let up = stem.to_ascii_uppercase();
    let rest = if up.starts_with("FRC_") {
        out.controller_hint = Controller::Roborio;
        &stem[4..]
    } else if up.starts_with("WPILIB_") {
        out.controller_hint = Controller::Systemcore;
        &stem[7..]
    } else {
        return out;
    };
    if rest.to_ascii_uppercase().starts_with("TBD_") {
        out.is_temp = true;
        return out;
    }
    // yyyyMMdd_HHmmss
    let (Some(date), Some(time)) = (rest.get(0..8), rest.get(9..15)) else { return out };
    if rest.as_bytes().get(8) != Some(&b'_') {
        return out;
    }
    let Ok(dt) = NaiveDateTime::parse_from_str(&format!("{date}{time}"), "%Y%m%d%H%M%S") else { return out };
    out.log_time_utc = Some(Utc.from_utc_datetime(&dt).format("%Y-%m-%dT%H:%M:%SZ").to_string());
    let tail = &rest[15..];
    if tail.is_empty() {
        out.kind = Kind::Practice;
        return out;
    }
    let Some(tail) = tail.strip_prefix('_') else {
        return Parsed { kind: Kind::Unknown, ..out };
    };
    match split_event_match(tail) {
        Some((event, label, segment)) => {
            out.kind = Kind::Match;
            out.event = Some(event);
            out.match_label = Some(label);
            out.segment = segment;
        }
        None => out.kind = Kind::Unknown,
    }
    out
}

/// `yy-MM-dd_HH-mm-ss`, then nothing, `_{event}`, `_{match}`, or `_{event}_{match}`.
/// The robot's own clock is not tagged with a zone, so the time is stored as written.
fn parse_advantagekit(rest: &str) -> Parsed {
    let mut out = Parsed::default();
    let Some(stamp) = rest.get(..17) else { return out };
    let Ok(dt) = NaiveDateTime::parse_from_str(stamp, "%y-%m-%d_%H-%M-%S") else { return out };
    out.log_time_utc = Some(Utc.from_utc_datetime(&dt).format("%Y-%m-%dT%H:%M:%SZ").to_string());
    let tail = &rest[17..];
    if tail.is_empty() {
        out.kind = Kind::Practice;
        return out;
    }
    let Some(tail) = tail.strip_prefix('_') else {
        out.kind = Kind::Unknown;
        return out;
    };
    // `akit_..._sim` is a simulator run: practice, with no event.
    if tail.eq_ignore_ascii_case("sim") {
        out.kind = Kind::Practice;
        return out;
    }
    if let Some((event, label, segment)) = split_event_match(tail) {
        out.kind = Kind::Match;
        out.event = Some(event);
        out.match_label = Some(label);
        out.segment = segment;
    } else if let Some(label) = match_label(tail) {
        // A match with no event name set.
        out.kind = Kind::Match;
        out.match_label = Some(label.0);
        out.segment = label.1;
    } else if is_event_name(tail) {
        // An event name but no match: practice at an event.
        out.kind = Kind::Practice;
        out.event = Some(tail.to_string());
    } else {
        out.kind = Kind::Unknown;
    }
    out
}

fn strip_ext(name: &str) -> Option<&str> {
    let n = name.len();
    (n > 7 && name[n - 7..].eq_ignore_ascii_case(".wpilog")).then(|| &name[..n - 7])
}

/// `NCWAK_Q12` or `NCWAK_Q12.2` or `2026ncwak_E3`, and the 2026 unknown-type form
/// `NCWAK__12`. The match is the last `_` part; the event is everything before it.
fn split_event_match(tail: &str) -> Option<(String, String, Option<u32>)> {
    let (event, m) = tail.rsplit_once('_')?;
    // `NCWAK__12`: the match type letter was `_`, so the event ends with `_`.
    let event = event.trim_end_matches('_');
    if !is_event_name(event) {
        return None;
    }
    let (label, segment) = match_label(m)?;
    Some((event.to_string(), label, segment))
}

fn is_event_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `Q12`, `q12.2`, or a bare number: the match label and its segment, if any.
fn match_label(m: &str) -> Option<(String, Option<u32>)> {
    let (m, segment) = match m.split_once('.') {
        Some((m, seg)) => (m, Some(seg.parse::<u32>().ok()?)),
        None => (m, None),
    };
    let label = match m.chars().next()? {
        c @ ('P' | 'Q' | 'E' | 'T' | 'F' | 'p' | 'q' | 'e' | 't' | 'f') => {
            let num = &m[1..];
            if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            format!("{}{}", c.to_ascii_uppercase(), num.trim_start_matches('0').max("0"))
        }
        c if c.is_ascii_digit() && m.chars().all(|c| c.is_ascii_digit()) => m.trim_start_matches('0').max("0").to_string(),
        _ => return None,
    };
    Some((label, segment))
}

/// Seconds the robot spent in each Driver Station mode, read from inside the log.
/// All zero means the log has no Driver Station data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Modes {
    pub disabled: u32,
    pub auto: u32,
    pub teleop: u32,
    pub test: u32,
}

impl Modes {
    /// Time the robot was enabled in any mode.
    pub fn enabled(&self) -> u32 {
        self.auto.saturating_add(self.teleop).saturating_add(self.test)
    }

    /// `disabled,auto,teleop,test` in seconds: short enough for one Drive property.
    pub fn encode(&self) -> String {
        format!("{},{},{},{}", self.disabled, self.auto, self.teleop, self.test)
    }

    pub fn decode(s: &str) -> Option<Self> {
        let mut it = s.split(',').map(|n| n.trim().parse::<u32>());
        let m = Modes { disabled: it.next()?.ok()?, auto: it.next()?.ok()?, teleop: it.next()?.ok()?, test: it.next()?.ok()? };
        it.next().is_none().then_some(m)
    }
}

/// A controller serial number as logged by the robot code: trimmed, upper case,
/// printable ASCII with no spaces. `None` if nothing sensible is left.
pub fn clean_serial(s: &str) -> Option<String> {
    let s = s.trim().trim_matches('\0');
    (!s.is_empty() && s.len() <= MAX_SERIAL_LEN && s.chars().all(|c| c.is_ascii_graphic())).then(|| s.to_ascii_uppercase())
}

pub const MAX_SERIAL_LEN: usize = 64;

/// Everything the catalog knows about one log besides its Drive identity.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogMeta {
    pub log_time_utc: Option<String>,
    pub kind: Kind,
    pub event: Option<String>,
    pub match_label: Option<String>,
    pub tags: Vec<String>,
    pub notes: String,
    pub controller: Controller,
    pub source: Source,
    pub uploader_email: Option<String>,
    pub uploader_name: Option<String>,
    /// From inside the log. `None` until the log has been read.
    #[serde(default)]
    pub modes: Option<Modes>,
    /// The roboRIO or Systemcore serial number, when the robot code logs it.
    #[serde(default)]
    pub serial: Option<String>,
}

/// appProperties keys. Short on purpose: Drive counts key plus value against 124 bytes.
pub mod props {
    pub const APP: &str = "ffApp";
    pub const KIND: &str = "ffKind";
    pub const EVENT: &str = "ffEvent";
    pub const MATCH: &str = "ffMatch";
    pub const CONTROLLER: &str = "ffCtl";
    pub const SOURCE: &str = "ffSrc";
    pub const TIME: &str = "ffTime";
    /// The local md5, so duplicates can be found with a Drive query.
    pub const MD5: &str = "ffMd5";
    pub const BY: &str = "ffBy";
    pub const BY_NAME: &str = "ffByName";
    /// Seconds per Driver Station mode, `disabled,auto,teleop,test`. Present once the log was read.
    pub const MODES: &str = "ffModes";
    pub const SERIAL: &str = "ffSerial";
    /// The upload job id, so a crashed upload finds the file it already created.
    pub const JOB: &str = "ffJob";
    /// Tags are comma separated and spread over `ffTags`, `ffTags2` .. `ffTags8`.
    pub const TAGS: &str = "ffTags";
    pub const TAG_SLOTS: usize = 8;

    pub fn tag_key(slot: usize) -> String {
        if slot == 0 {
            TAGS.to_string()
        } else {
            format!("{TAGS}{}", slot + 1)
        }
    }
}

pub const MAX_EVENT_LEN: usize = 40;
pub const MAX_MATCH_LEN: usize = 12;
pub const MAX_TAG_LEN: usize = 32;
/// Drive documents no limit for `description`, so notes are capped well below
/// anything likely to be one. Verify against real Drive (see docs/TESTING.md).
pub const MAX_NOTES_LEN: usize = 4000;

/// Clean up a tag list from the UI: trimmed, no commas, no duplicates, in order.
pub fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t: String = t.replace(',', " ").split_whitespace().collect::<Vec<_>>().join(" ");
        let t: String = t.chars().take(MAX_TAG_LEN).collect();
        if !t.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&t)) {
            out.push(t);
        }
    }
    out
}

/// Split the tag list into property values that each fit Drive's per-property limit.
/// Returns `None` if the tags don't fit in the available slots.
pub fn encode_tags(tags: &[String]) -> Option<Vec<String>> {
    let mut slots: Vec<String> = Vec::new();
    let mut cur = String::new();
    for t in tags {
        let budget = PROPERTY_MAX_BYTES - props::tag_key(slots.len()).len();
        let candidate = if cur.is_empty() { t.clone() } else { format!("{cur},{t}") };
        if candidate.len() <= budget {
            cur = candidate;
        } else {
            slots.push(std::mem::take(&mut cur));
            cur = t.clone();
            if cur.len() > PROPERTY_MAX_BYTES - props::tag_key(slots.len()).len() {
                return None;
            }
        }
    }
    if !cur.is_empty() {
        slots.push(cur);
    }
    (slots.len() <= props::TAG_SLOTS).then_some(slots)
}

fn decode_tags(p: &BTreeMap<String, String>) -> Vec<String> {
    (0..props::TAG_SLOTS)
        .filter_map(|i| p.get(&props::tag_key(i)))
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect()
}

/// Cut `s` so `key` plus `s` fits in one property, on a character boundary.
fn fit(key: &str, s: &str) -> String {
    let budget = PROPERTY_MAX_BYTES - key.len();
    let mut end = s.len().min(budget);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

impl LogMeta {
    /// Starting metadata for a new file: what its name says, plus where it came from.
    pub fn from_filename(name: &str, controller: Option<Controller>, source: Source) -> Self {
        let p = parse_filename(name);
        LogMeta {
            log_time_utc: p.log_time_utc,
            kind: p.kind,
            event: p.event,
            match_label: p.match_label,
            controller: controller.unwrap_or(p.controller_hint),
            source,
            ..Default::default()
        }
    }

    /// Read a Drive file. Files Flash Freeze didn't upload (someone used the Drive
    /// website) fall back to what the name says.
    pub fn from_remote(f: &RemoteFile) -> Self {
        let p = &f.app_properties;
        let parsed = parse_filename(&f.name);
        let get = |k: &str| p.get(k).filter(|v| !v.is_empty()).cloned();
        LogMeta {
            log_time_utc: get(props::TIME).or(parsed.log_time_utc),
            // A stored "unknown" only means nobody has filled it in, so a name the
            // parser can read now (or learned to read since the upload) still wins.
            kind: get(props::KIND).and_then(|k| Kind::parse(&k)).filter(|k| *k != Kind::Unknown).unwrap_or(parsed.kind),
            event: get(props::EVENT).or(parsed.event),
            match_label: get(props::MATCH).or(parsed.match_label),
            tags: decode_tags(p),
            notes: f.description.clone().unwrap_or_default(),
            controller: get(props::CONTROLLER)
                .and_then(|c| Controller::parse(&c))
                .filter(|c| *c != Controller::Unknown)
                .unwrap_or(parsed.controller_hint),
            source: get(props::SOURCE).and_then(|s| Source::parse(&s)).unwrap_or(Source::Manual),
            uploader_email: get(props::BY).or_else(|| f.last_modifier_email.clone()),
            uploader_name: get(props::BY_NAME).or_else(|| f.last_modifier_name.clone()),
            modes: get(props::MODES).and_then(|m| Modes::decode(&m)),
            serial: get(props::SERIAL).and_then(|s| clean_serial(&s)),
        }
    }

    /// Check values typed by a person. Returns a message for the UI.
    pub fn validate(&self) -> Result<(), String> {
        if self.event.as_ref().is_some_and(|e| e.chars().count() > MAX_EVENT_LEN) {
            return Err(format!("Event names top out at {MAX_EVENT_LEN} characters."));
        }
        if self.match_label.as_ref().is_some_and(|m| m.chars().count() > MAX_MATCH_LEN) {
            return Err(format!("Match labels top out at {MAX_MATCH_LEN} characters, like Q12."));
        }
        if self.notes.chars().count() > MAX_NOTES_LEN {
            return Err(format!("Notes top out at {MAX_NOTES_LEN} characters."));
        }
        if encode_tags(&self.tags).is_none() {
            return Err("Too many tags to store in Drive. Remove a few.".into());
        }
        Ok(())
    }

    /// The full property set for a new upload.
    pub fn to_properties(&self, md5: &str, job_id: &str) -> BTreeMap<String, String> {
        let mut p = BTreeMap::new();
        p.insert(props::APP.into(), "1".into());
        p.insert(props::MD5.into(), md5.into());
        p.insert(props::JOB.into(), job_id.into());
        for (k, v) in self.short_fields() {
            if let Some(v) = v {
                p.insert(k.to_string(), v);
            }
        }
        for (i, v) in encode_tags(&self.tags).unwrap_or_default().into_iter().enumerate() {
            p.insert(props::tag_key(i), v);
        }
        debug_assert!(p.len() <= MAX_APP_PROPERTIES);
        p
    }

    fn short_fields(&self) -> Vec<(&'static str, Option<String>)> {
        let opt = |k: &str, v: &Option<String>| v.as_ref().filter(|s| !s.is_empty()).map(|s| fit(k, s));
        vec![
            (props::KIND, Some(self.kind.as_str().to_string())),
            (props::EVENT, opt(props::EVENT, &self.event)),
            (props::MATCH, opt(props::MATCH, &self.match_label)),
            (props::CONTROLLER, Some(self.controller.as_str().to_string())),
            (props::SOURCE, Some(self.source.as_str().to_string())),
            (props::TIME, opt(props::TIME, &self.log_time_utc)),
            (props::BY, opt(props::BY, &self.uploader_email)),
            (props::BY_NAME, opt(props::BY_NAME, &self.uploader_name)),
            (props::MODES, self.modes.map(|m| m.encode())),
            (props::SERIAL, opt(props::SERIAL, &self.serial)),
        ]
    }

    /// The smallest Drive patch that turns `self` into `new`. Uploader fields are
    /// never changed by an edit.
    pub fn patch_to(&self, new: &LogMeta) -> MetadataPatch {
        let mut patch = MetadataPatch::default();
        let old_fields = self.short_fields();
        for ((k, old), (_, newv)) in old_fields.into_iter().zip(new.short_fields()) {
            if k == props::BY || k == props::BY_NAME || old == newv {
                continue;
            }
            patch.app_properties.insert(k.to_string(), newv);
        }
        if self.tags != new.tags {
            let slots = encode_tags(&new.tags).unwrap_or_default();
            for i in 0..props::TAG_SLOTS {
                patch.app_properties.insert(props::tag_key(i), slots.get(i).cloned());
            }
        }
        if self.notes != new.notes {
            patch.description = Some(new.notes.clone());
        }
        patch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str) -> Parsed {
        parse_filename(name)
    }

    #[test]
    fn roborio_practice_log() {
        let r = p("FRC_20260315_183012.wpilog");
        assert_eq!(r.kind, Kind::Practice);
        assert_eq!(r.log_time_utc.as_deref(), Some("2026-03-15T18:30:12Z"));
        assert_eq!(r.controller_hint, Controller::Roborio);
        assert_eq!((r.event, r.match_label), (None, None));
    }

    #[test]
    fn roborio_match_logs_from_fms() {
        let r = p("FRC_20260321_141503_NCWAK_Q12.wpilog");
        assert_eq!(r.kind, Kind::Match);
        assert_eq!(r.event.as_deref(), Some("NCWAK"));
        assert_eq!(r.match_label.as_deref(), Some("Q12"));
        assert_eq!(r.log_time_utc.as_deref(), Some("2026-03-21T14:15:03Z"));

        let e = p("FRC_20260412_201145_NCCMP_E7.wpilog");
        assert_eq!((e.event.as_deref(), e.match_label.as_deref()), (Some("NCCMP"), Some("E7")));
        let pr = p("FRC_20260411_090102_NCCMP_P3.wpilog");
        assert_eq!((pr.kind, pr.match_label.as_deref()), (Kind::Match, Some("P3")));
    }

    #[test]
    fn events_can_mix_letters_and_numbers() {
        let r = p("FRC_20250308_163000_2025ncash_Q45.wpilog");
        assert_eq!((r.event.as_deref(), r.match_label.as_deref()), (Some("2025ncash"), Some("Q45")));
        let r = p("FRC_20250405_100000_CHCMP_ARCHIMEDES_Q101.wpilog");
        assert_eq!(r.event.as_deref(), Some("CHCMP_ARCHIMEDES"), "underscores inside the event are kept");
    }

    #[test]
    fn roborio_unknown_match_type_uses_an_underscore() {
        // 2026 DataLogManager writes '_' when the match type is unknown.
        let r = p("FRC_20260301_120000_NCWAK__4.wpilog");
        assert_eq!((r.kind, r.event.as_deref(), r.match_label.as_deref()), (Kind::Match, Some("NCWAK"), Some("4")));
    }

    #[test]
    fn systemcore_logs_use_the_wpilib_prefix() {
        let r = p("WPILIB_20270220_193055.wpilog");
        assert_eq!((r.kind, r.controller_hint), (Kind::Practice, Controller::Systemcore));
        let m = p("WPILIB_20270306_154210_NCASH_T2.wpilog");
        assert_eq!((m.event.as_deref(), m.match_label.as_deref()), (Some("NCASH"), Some("T2")));
        // 2027 rotates long match logs: Q123.2.wpilog
        let seg = p("WPILIB_20270307_101500_NCASH_Q123.2.wpilog");
        assert_eq!((seg.match_label.as_deref(), seg.segment), (Some("Q123"), Some(2)));
        // The 2027 docs write the prefix in mixed case.
        assert_eq!(p("WPILib_20270220_193055.wpilog").controller_hint, Controller::Systemcore);
    }

    #[test]
    fn advantagekit_logs_are_read() {
        let r = p("akit_26-04-30_21-05-14_hopper_q48.wpilog");
        assert_eq!(r.kind, Kind::Match);
        assert_eq!((r.event.as_deref(), r.match_label.as_deref()), (Some("hopper"), Some("Q48")));
        assert_eq!(r.log_time_utc.as_deref(), Some("2026-04-30T21:05:14Z"));
        let r = p("akit_26-04-10_15-20-00_nccmp_p2.wpilog");
        assert_eq!((r.event.as_deref(), r.match_label.as_deref()), (Some("nccmp"), Some("P2")));
        let r = p("AKIT_26-04-10_15-20-00_nccmp_q2.2.wpilog");
        assert_eq!((r.match_label.as_deref(), r.segment), (Some("Q2"), Some(2)));
    }

    #[test]
    fn advantagekit_logs_without_a_match() {
        let r = p("akit_26-01-17_16-23-13.wpilog");
        assert_eq!((r.kind, r.event, r.match_label), (Kind::Practice, None, None));
        assert_eq!(r.log_time_utc.as_deref(), Some("2026-01-17T16:23:13Z"));
        let r = p("akit_26-01-17_16-23-13_sim.wpilog");
        assert_eq!((r.kind, r.event), (Kind::Practice, None));
        let r = p("akit_26-01-17_16-23-13_hopper.wpilog");
        assert_eq!((r.kind, r.event.as_deref(), r.match_label), (Kind::Practice, Some("hopper"), None));
        let r = p("akit_26-01-17_16-23-13_q7.wpilog");
        assert_eq!((r.kind, r.event, r.match_label.as_deref()), (Kind::Match, None, Some("Q7")));
        // Not a timestamp, so nothing to read.
        assert_eq!(p("akit_e8911a8738d3a9e2.wpilog").kind, Kind::Unknown);
        assert_eq!(p("akit_26-13-45_99-99-99_x_q1.wpilog").kind, Kind::Unknown);
    }

    #[test]
    fn temp_files_are_flagged() {
        assert!(p("FRC_TBD_1a2b3c4d5e6f7a8b.wpilog").is_temp);
        assert!(p("WPILIB_TBD_00ff12ab34cd56ef.wpilog").is_temp);
        assert!(is_temp_name("WPILib_TBD_00ff.wpilog"));
        assert!(!is_temp_name("FRC_20260315_183012.wpilog"));
    }

    #[test]
    fn anything_else_is_unknown() {
        for name in [
            "robot.wpilog",
            "FRC_2026_bad.wpilog",
            "FRC_20261399_999999.wpilog",
            "notes.txt",
            "FRC_20260315_183012x.wpilog",
            "FRC_20260315_183012_NCWAK_Qx.wpilog",
        ] {
            assert_eq!(p(name).kind, Kind::Unknown, "{name}");
        }
        assert_eq!(p("FRC_20260315_183012.WPILOG").kind, Kind::Practice, "extension case doesn't matter");
        assert_eq!(p("Q12 Smith.wpilog").controller_hint, Controller::Unknown);
    }

    #[test]
    fn tags_split_across_property_slots() {
        let tags: Vec<String> = (0..40).map(|i| format!("tag-number-{i}")).collect();
        let slots = encode_tags(&tags).expect("40 short tags fit");
        assert!(slots.len() > 1);
        for (i, s) in slots.iter().enumerate() {
            assert!(props::tag_key(i).len() + s.len() <= PROPERTY_MAX_BYTES);
        }
        let meta = LogMeta { tags: tags.clone(), ..Default::default() };
        let back = decode_tags(&meta.to_properties("abc", "J1"));
        assert_eq!(back, tags);
        let too_many: Vec<String> = (0..200).map(|i| format!("a-much-longer-tag-{i}")).collect();
        assert!(encode_tags(&too_many).is_none());
    }

    #[test]
    fn cleans_tags() {
        let t = clean_tags(&["  brownout ".into(), "Brownout".into(), "a,b".into(), "".into()]);
        assert_eq!(t, vec!["brownout".to_string(), "a b".to_string()]);
    }

    #[test]
    fn round_trips_through_drive_properties() {
        let meta = LogMeta {
            log_time_utc: Some("2026-03-21T14:15:03Z".into()),
            kind: Kind::Match,
            event: Some("NCWAK".into()),
            match_label: Some("Q12".into()),
            tags: vec!["auto".into(), "brownout".into()],
            notes: "Lost comms at 1:12".into(),
            controller: Controller::Roborio,
            source: Source::Robot,
            uploader_email: Some("casey@team.org".into()),
            uploader_name: Some("Casey".into()),
            modes: Some(Modes { disabled: 1200, auto: 15, teleop: 135, test: 0 }),
            serial: Some("03260A73".into()),
        };
        let f = RemoteFile {
            id: "f1".into(),
            name: "FRC_20260321_141503_NCWAK_Q12.wpilog".into(),
            parent: None,
            mime_type: "application/octet-stream".into(),
            md5: None,
            size: None,
            created_time: String::new(),
            modified_time: String::new(),
            trashed: false,
            app_properties: meta.to_properties("abc", "J1"),
            description: Some(meta.notes.clone()),
            can_trash: true,
            can_edit: true,
            last_modifier_name: None,
            last_modifier_email: None,
            web_view_link: None,
        };
        assert_eq!(LogMeta::from_remote(&f), meta);
    }

    #[test]
    fn patches_only_what_changed() {
        let old = LogMeta { event: Some("NCWAK".into()), tags: vec!["a".into()], ..Default::default() };
        let mut new = old.clone();
        new.match_label = Some("Q3".into());
        new.notes = "hi".into();
        let patch = old.patch_to(&new);
        assert_eq!(patch.app_properties.len(), 1, "{:?}", patch.app_properties);
        assert_eq!(patch.app_properties.get(props::MATCH), Some(&Some("Q3".into())));
        assert_eq!(patch.description.as_deref(), Some("hi"));

        let mut cleared = old.clone();
        cleared.event = None;
        cleared.tags.clear();
        let patch = old.patch_to(&cleared);
        assert_eq!(patch.app_properties.get(props::EVENT), Some(&None), "cleared fields are deleted in Drive");
        assert_eq!(patch.app_properties.get(props::TAGS), Some(&None));
    }

    #[test]
    fn mode_times_and_serial_ride_along_and_patch_by_themselves() {
        let old = LogMeta { event: Some("NCWAK".into()), ..Default::default() };
        let read = LogMeta {
            modes: Some(Modes { disabled: 1200, auto: 15, teleop: 135, test: 0 }),
            serial: Some("03260A73".into()),
            ..old.clone()
        };
        let patch = old.patch_to(&read);
        assert_eq!(patch.app_properties.len(), 2, "{:?}", patch.app_properties);
        assert_eq!(patch.app_properties.get(props::MODES), Some(&Some("1200,15,135,0".into())));
        assert_eq!(patch.app_properties.get(props::SERIAL), Some(&Some("03260A73".into())));
        assert!(read.patch_to(&read).app_properties.is_empty());
        // A log nobody has read has no modes (not "zero seconds").
        assert_eq!(LogMeta::default().to_properties("m", "j").get(props::MODES), None);
    }

    #[test]
    fn modes_encode_and_decode() {
        let m = Modes { disabled: 309, auto: 16, teleop: 140, test: 2 };
        assert_eq!(Modes::decode(&m.encode()), Some(m));
        assert_eq!(m.enabled(), 158);
        for bad in ["", "1,2,3", "1,2,3,4,5", "a,b,c,d", "1,2,3,-4"] {
            assert_eq!(Modes::decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn serials_are_tidied() {
        assert_eq!(clean_serial(" 03260a73\0\0").as_deref(), Some("03260A73"));
        assert_eq!(clean_serial("   "), None);
        assert_eq!(clean_serial("caf\u{e9}"), None, "printable ASCII only");
        assert_eq!(clean_serial(&"9".repeat(65)), None);
    }

    #[test]
    fn a_stored_unknown_does_not_hide_a_readable_name() {
        // Uploaded before the parser knew AdvantageKit names, so Drive holds "unknown".
        let name = "akit_26-04-30_21-05-14_hopper_q48.wpilog";
        let old = LogMeta { kind: Kind::Unknown, controller: Controller::Unknown, ..Default::default() };
        let mut f = RemoteFile {
            id: "x".into(),
            name: name.into(),
            parent: None,
            mime_type: String::new(),
            md5: None,
            size: None,
            created_time: String::new(),
            modified_time: String::new(),
            trashed: false,
            app_properties: old.to_properties("abc", "J1"),
            description: None,
            can_trash: true,
            can_edit: true,
            last_modifier_name: None,
            last_modifier_email: None,
            web_view_link: None,
        };
        let m = LogMeta::from_remote(&f);
        assert_eq!((m.kind, m.event.as_deref(), m.match_label.as_deref()), (Kind::Match, Some("hopper"), Some("Q48")));
        // A person's choice is still respected.
        f.app_properties.insert(props::KIND.into(), "practice".into());
        assert_eq!(LogMeta::from_remote(&f).kind, Kind::Practice);
    }

    #[test]
    fn files_from_the_drive_website_use_the_name() {
        let f = RemoteFile {
            id: "x".into(),
            name: "FRC_20260321_141503_NCWAK_Q12.wpilog".into(),
            parent: None,
            mime_type: String::new(),
            md5: None,
            size: None,
            created_time: String::new(),
            modified_time: String::new(),
            trashed: false,
            app_properties: BTreeMap::new(),
            description: None,
            can_trash: false,
            can_edit: false,
            last_modifier_name: Some("Mentor".into()),
            last_modifier_email: Some("m@team.org".into()),
            web_view_link: None,
        };
        let m = LogMeta::from_remote(&f);
        assert_eq!((m.kind, m.event.as_deref(), m.controller), (Kind::Match, Some("NCWAK"), Controller::Roborio));
        assert_eq!(m.uploader_name.as_deref(), Some("Mentor"));
        assert_eq!(m.source, Source::Manual);
    }
}
