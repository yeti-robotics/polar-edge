//! Reading the few things Flash Freeze needs from inside a `.wpilog`: how long the
//! robot spent in each Driver Station mode, and the controller's serial number.
//!
//! Layout (WPILib DataLog spec): `"WPILOG"`, a u16 version, a u32 extra-header
//! length and that many bytes, then records of
//! `[header byte][entry id][payload size][timestamp us][payload]`. The header
//! byte holds each width minus one: bits 0-1 the id, 2-3 the size, 4-6 the
//! timestamp. Entry 0 holds control records; type 0 starts an entry
//! (`id`, `name`, `type`, `metadata`).
//!
//! Names seen in real logs:
//! - AdvantageKit: `/DriverStation/Enabled`, `/DriverStation/Autonomous`,
//!   `/DriverStation/Test`, and `/SystemStats/SerialNumber` (also
//!   `/RealMetadata/Serial Number`).
//! - Plain WPILib `DataLogManager`: `DS:enabled`, `DS:autonomous`, `DS:test`.
//!
//! The file is streamed, never loaded whole, and a log cut off mid-record (the
//! robot lost power) is read as far as it goes.

use std::collections::HashMap;
use std::io::{self, BufReader, Read};
use std::path::Path;

use crate::error::{Error, Result};
use crate::logmeta::{clean_serial, Modes};

/// What a log says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Analysis {
    pub modes: Modes,
    pub serial: Option<String>,
}

/// A record bigger than this means the file is damaged, not that it is a big log.
const MAX_PAYLOAD: u64 = 64 << 20;
const MAX_HEADER: u64 = 16 << 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Signal {
    Enabled,
    Auto,
    Test,
}

fn signal_named(name: &str) -> Option<Signal> {
    let n = name.to_ascii_lowercase();
    let is = |ds: &str, akit: &str| n == ds || n.ends_with(akit);
    if is("ds:enabled", "/driverstation/enabled") {
        Some(Signal::Enabled)
    } else if is("ds:autonomous", "/driverstation/autonomous") {
        Some(Signal::Auto)
    } else if is("ds:test", "/driverstation/test") {
        Some(Signal::Test)
    } else {
        None
    }
}

/// 0 is the best guess for a robot's serial, 1 a looser match, `None` isn't one.
fn serial_rank(name: &str) -> Option<u8> {
    let n: String = name.chars().filter(|c| !matches!(c, ' ' | '_' | '-')).collect::<String>().to_ascii_lowercase();
    if n.ends_with("serialnumber") {
        Some(0)
    } else if n.contains("serial") {
        Some(1)
    } else {
        None
    }
}

#[derive(Default)]
struct Clock {
    enabled: bool,
    auto: bool,
    test: bool,
    /// Microseconds spent in each mode: disabled, auto, teleop, test.
    micros: [u64; 4],
    since: Option<u64>,
}

impl Clock {
    fn slot(&self) -> usize {
        match (self.enabled, self.test, self.auto) {
            (false, _, _) => 0,
            (true, true, _) => 3,
            (true, false, true) => 1,
            (true, false, false) => 2,
        }
    }

    /// Close the stretch that has been running, up to `now`.
    fn close(&mut self, now: u64) {
        if let Some(from) = self.since {
            let slot = self.slot();
            self.micros[slot] += now.saturating_sub(from);
        }
        // Records are nearly in time order; never run the clock backwards.
        self.since = Some(self.since.map_or(now, |f| f.max(now)));
    }

    fn set(&mut self, signal: Signal, value: bool, now: u64) {
        self.close(now);
        match signal {
            Signal::Enabled => self.enabled = value,
            Signal::Auto => self.auto = value,
            Signal::Test => self.test = value,
        }
    }

    fn modes(&self) -> Modes {
        let secs = |m: u64| ((m + 500_000) / 1_000_000).min(u32::MAX as u64) as u32;
        Modes { disabled: secs(self.micros[0]), auto: secs(self.micros[1]), teleop: secs(self.micros[2]), test: secs(self.micros[3]) }
    }
}

fn le(b: &[u8]) -> u64 {
    b.iter().rev().fold(0, |acc, &x| (acc << 8) | x as u64)
}

/// `(entry id, name, type)` from a start control record's payload.
fn parse_start(p: &[u8]) -> Option<(u32, String, String)> {
    let id = u32::from_le_bytes(p.get(1..5)?.try_into().ok()?);
    let name_len = u32::from_le_bytes(p.get(5..9)?.try_into().ok()?) as usize;
    let name = String::from_utf8_lossy(p.get(9..9usize.checked_add(name_len)?)?).into_owned();
    let at = 9 + name_len;
    let type_len = u32::from_le_bytes(p.get(at..at + 4)?.try_into().ok()?) as usize;
    let ty = String::from_utf8_lossy(p.get(at + 4..(at + 4).checked_add(type_len)?)?).into_owned();
    Some((id, name, ty))
}

/// Read a log file. Errors only when the disk fails. A file that isn't a readable
/// `.wpilog`, or has no Driver Station data, comes back empty (all-zero `modes`),
/// so it counts as read and is not tried again.
pub fn analyze(path: &Path) -> Result<Analysis> {
    match analyze_reader(BufReader::with_capacity(1 << 20, std::fs::File::open(path)?)) {
        Err(Error::Config(why)) => {
            tracing::warn!(file = %path.display(), %why, "not a readable wpilog; recording it as empty");
            Ok(Analysis::default())
        }
        other => other,
    }
}

pub fn analyze_reader<R: Read>(mut r: R) -> Result<Analysis> {
    let mut head = [0u8; 12];
    if r.read_exact(&mut head).is_err() || &head[..6] != b"WPILOG" {
        return Err(Error::Config("that isn't a .wpilog file".into()));
    }
    let extra = u32::from_le_bytes([head[8], head[9], head[10], head[11]]) as u64;
    if extra > MAX_HEADER || skip(&mut r, extra)? != extra {
        return Ok(Analysis::default());
    }

    let mut signals: HashMap<u32, Signal> = HashMap::new();
    let mut serial_entries: HashMap<u32, u8> = HashMap::new();
    let mut have_signal: Vec<Signal> = Vec::new();
    let mut serial: Option<(u8, String)> = None;
    let mut clock = Clock::default();
    let mut saw_ds = false;
    let mut last_ts = 0u64;
    let mut payload: Vec<u8> = Vec::new();

    loop {
        let mut h = [0u8; 1];
        if r.read(&mut h)? == 0 {
            break;
        }
        let (id_len, size_len, ts_len) = ((h[0] & 3) as usize + 1, ((h[0] >> 2) & 3) as usize + 1, ((h[0] >> 4) & 7) as usize + 1);
        let mut fixed = [0u8; 16];
        let fixed = &mut fixed[..id_len + size_len + ts_len];
        if read_all(&mut r, fixed)?.is_none() {
            break; // cut off inside a record header
        }
        let id = le(&fixed[..id_len]) as u32;
        let size = le(&fixed[id_len..id_len + size_len]);
        let ts = le(&fixed[id_len + size_len..]);
        if size > MAX_PAYLOAD {
            break; // damaged from here on
        }

        let known = id == 0 || signals.contains_key(&id) || serial_entries.contains_key(&id);
        if !known {
            if skip(&mut r, size)? != size {
                break;
            }
            last_ts = last_ts.max(ts);
            continue;
        }
        payload.resize(size as usize, 0);
        if read_all(&mut r, &mut payload)?.is_none() {
            break;
        }
        last_ts = last_ts.max(ts);

        if id == 0 {
            match payload.first() {
                Some(0) => {
                    if let Some((entry, name, ty)) = parse_start(&payload) {
                        if let Some(sig) = signal_named(&name).filter(|s| ty == "boolean" && !have_signal.contains(s)) {
                            have_signal.push(sig);
                            signals.insert(entry, sig);
                        } else if let Some(rank) = serial_rank(&name).filter(|_| ty == "string") {
                            serial_entries.insert(entry, rank);
                        }
                    }
                }
                // Finish: the id may be handed out again.
                Some(1) if payload.len() >= 5 => {
                    let entry = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
                    signals.remove(&entry);
                    serial_entries.remove(&entry);
                }
                _ => {}
            }
        } else if let Some(&sig) = signals.get(&id) {
            saw_ds = true;
            clock.set(sig, payload.first().is_some_and(|b| *b != 0), ts);
        } else if let Some(&rank) = serial_entries.get(&id) {
            if let Some(s) = clean_serial(&String::from_utf8_lossy(&payload)) {
                if serial.as_ref().is_none_or(|(best, _)| rank < *best) {
                    serial = Some((rank, s));
                }
            }
        }
    }

    if saw_ds {
        clock.close(last_ts);
    }
    Ok(Analysis { modes: clock.modes(), serial: serial.map(|(_, s)| s) })
}

/// Fill `buf`. `None` if the stream ended first.
fn read_all<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<Option<()>> {
    match r.read_exact(buf) {
        Ok(()) => Ok(Some(())),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Discard up to `n` bytes; returns how many there were.
fn skip<R: Read>(r: &mut R, n: u64) -> Result<u64> {
    Ok(io::copy(&mut r.by_ref().take(n), &mut io::sink())?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds a small log: entries are started in order, so ids are 1, 2, 3...
    pub(crate) struct Writer {
        pub out: Vec<u8>,
        next: u32,
    }

    impl Writer {
        pub fn new() -> Self {
            let mut out = b"WPILOG".to_vec();
            out.extend_from_slice(&0x0100u16.to_le_bytes());
            out.extend_from_slice(&3u32.to_le_bytes());
            out.extend_from_slice(b"abc");
            Writer { out, next: 1 }
        }

        fn record(&mut self, id: u32, ts: u64, payload: &[u8]) {
            // Narrow widths on purpose: 1-byte id, 2-byte size, 4-byte timestamp.
            self.out.push(0b0011_0100);
            self.out.push(id as u8);
            self.out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
            self.out.extend_from_slice(&(ts as u32).to_le_bytes());
            self.out.extend_from_slice(payload);
        }

        pub fn start(&mut self, name: &str, ty: &str) -> u32 {
            let id = self.next;
            self.next += 1;
            let mut p = vec![0u8];
            p.extend_from_slice(&id.to_le_bytes());
            for s in [name, ty, ""] {
                p.extend_from_slice(&(s.len() as u32).to_le_bytes());
                p.extend_from_slice(s.as_bytes());
            }
            self.record(0, 0, &p);
            id
        }

        pub fn bool(&mut self, id: u32, secs: f64, v: bool) {
            self.record(id, (secs * 1e6) as u64, &[v as u8]);
        }

        pub fn text(&mut self, id: u32, secs: f64, v: &str) {
            self.record(id, (secs * 1e6) as u64, v.as_bytes());
        }

        pub fn noise(&mut self, id: u32, secs: f64) {
            self.record(id, (secs * 1e6) as u64, &1.5f64.to_le_bytes());
        }
    }

    fn secs(m: Modes) -> (u32, u32, u32, u32) {
        (m.disabled, m.auto, m.teleop, m.test)
    }

    #[test]
    fn adds_up_each_mode_to_the_end_of_the_log() {
        let mut w = Writer::new();
        let en = w.start("/DriverStation/Enabled", "boolean");
        let au = w.start("/DriverStation/Autonomous", "boolean");
        let te = w.start("/DriverStation/Test", "boolean");
        let v = w.start("/Battery/Voltage", "double");
        for (id, t) in [(en, 1.0), (au, 1.0), (te, 1.0)] {
            w.bool(id, t, false);
        }
        w.noise(v, 5.0);
        // Disabled 1..10, auto 10..25, teleop 25..160, disabled 160..200.
        w.bool(au, 10.0, true);
        w.bool(en, 10.0, true);
        w.bool(au, 25.0, false);
        w.bool(en, 160.0, false);
        w.noise(v, 200.0);
        let a = analyze_reader(&w.out[..]).unwrap();
        assert_eq!(secs(a.modes), (9 + 40, 15, 135, 0));
        assert_eq!(a.modes.enabled(), 150);
    }

    #[test]
    fn counts_test_mode_and_the_wpilib_names() {
        let mut w = Writer::new();
        let en = w.start("DS:enabled", "boolean");
        let te = w.start("DS:test", "boolean");
        w.bool(en, 0.0, true);
        w.bool(te, 0.0, true);
        w.bool(te, 30.0, false);
        w.bool(en, 45.0, false);
        let a = analyze_reader(&w.out[..]).unwrap();
        assert_eq!(secs(a.modes), (0, 0, 15, 30));
    }

    #[test]
    fn a_log_with_no_driver_station_data_is_all_zero() {
        let mut w = Writer::new();
        let v = w.start("/Battery/Voltage", "double");
        w.noise(v, 3.0);
        w.noise(v, 90.0);
        let a = analyze_reader(&w.out[..]).unwrap();
        assert_eq!(a, Analysis::default());
    }

    #[test]
    fn reads_the_serial_number_and_prefers_the_plain_name() {
        let mut w = Writer::new();
        let other = w.start("/CAN/DeviceSerial", "string");
        let meta = w.start("/RealMetadata/Serial Number", "string");
        let stats = w.start("/SystemStats/SerialNumber", "string");
        w.text(other, 0.0, "ZZZ");
        w.text(meta, 0.0, "03260a73 ");
        w.text(stats, 0.1, "03260A73");
        let a = analyze_reader(&w.out[..]).unwrap();
        assert_eq!(a.serial.as_deref(), Some("03260A73"));
        // Not a string entry: ignored.
        let mut w = Writer::new();
        let n = w.start("/SystemStats/SerialNumber", "int64");
        w.noise(n, 0.0);
        assert_eq!(analyze_reader(&w.out[..]).unwrap().serial, None);
    }

    #[test]
    fn a_log_cut_off_mid_record_still_reads() {
        let mut w = Writer::new();
        let en = w.start("/DriverStation/Enabled", "boolean");
        w.bool(en, 0.0, true);
        w.bool(en, 20.0, false);
        let whole = w.out.len();
        w.bool(en, 50.0, true);
        w.out.truncate(whole + 5); // the last record is half there
        let a = analyze_reader(&w.out[..]).unwrap();
        assert_eq!(secs(a.modes), (0, 0, 20, 0));
    }

    /// Run against a real log: `FF_SAMPLE_WPILOG=/path/to/log.wpilog cargo test real_log -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a real log; set FF_SAMPLE_WPILOG"]
    fn real_log() {
        let path = std::env::var("FF_SAMPLE_WPILOG").expect("set FF_SAMPLE_WPILOG to a .wpilog");
        let started = std::time::Instant::now();
        let a = analyze(Path::new(&path)).unwrap();
        println!("{a:?} in {:?}", started.elapsed());
    }

    #[test]
    fn rejects_files_that_are_not_logs() {
        assert!(analyze_reader(&b"not a log at all"[..]).is_err());
        assert!(analyze_reader(&b""[..]).is_err());
    }

    #[test]
    fn a_reused_entry_id_after_finish_is_not_mistaken() {
        let mut w = Writer::new();
        let en = w.start("/DriverStation/Enabled", "boolean");
        w.bool(en, 0.0, true);
        // Finish entry 1, then reuse id 1 for something else.
        let mut fin = vec![1u8];
        fin.extend_from_slice(&en.to_le_bytes());
        w.record(0, 10_000_000, &fin);
        let mut p = vec![0u8];
        p.extend_from_slice(&en.to_le_bytes());
        for s in ["/Other/Thing", "double", ""] {
            p.extend_from_slice(&(s.len() as u32).to_le_bytes());
            p.extend_from_slice(s.as_bytes());
        }
        w.record(0, 11_000_000, &p);
        w.noise(en, 30.0);
        let a = analyze_reader(&w.out[..]).unwrap();
        // Enabled from 0 to the end of the log (30 s); the reused id never flips it.
        assert_eq!(secs(a.modes), (0, 0, 30, 0));
    }
}
