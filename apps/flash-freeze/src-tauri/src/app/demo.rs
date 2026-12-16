//! Demo mode (`FLASHFREEZE_DEMO=1`, or "Try the demo" on the first screen): a
//! local workspace with a season of logs from several teammates, and a fake
//! roboRIO and Systemcore with new logs waiting.
//! Speeds are slowed down so pulls, uploads, and the freeze can be watched.

use std::path::Path;

use crate::error::Result;
use crate::logmeta::{LogMeta, Source};
use crate::robot::fake::{demo_wpilog, FakeRobots};
use crate::robotmap::{RobotEntry, RobotMap};
use crate::sync::Library;

pub const ME: &str = "casey.rivera@demo.team";
const TEAMMATES: [&str; 4] = ["jordan.lee@demo.team", "riley.chen@demo.team", "sam.ortiz@demo.team", "alex.kim@demo.team"];
const DEMO_ROBOT_BPS: u64 = 3_000_000;

struct Seed {
    name: &'static str,
    tags: &'static [&'static str],
    notes: &'static str,
    by: usize,
}

const SEASON: &[Seed] = &[
    Seed { name: "FRC_20250308_141210_NCASH_Q4.wpilog", tags: &["auto"], notes: "", by: 1 },
    Seed { name: "FRC_20250308_160455_NCASH_Q11.wpilog", tags: &["brownout"], notes: "Battery sagged under 7 V in the climb.", by: 1 },
    Seed { name: "FRC_20250309_102030_NCASH_E3.wpilog", tags: &["defense"], notes: "", by: 2 },
    Seed { name: "FRC_20260212_190144.wpilog", tags: &["swerve", "tuning"], notes: "Drive PID sweep, kP 0.08 to 0.14.", by: 0 },
    Seed { name: "FRC_20260219_183320.wpilog", tags: &["vision"], notes: "", by: 3 },
    Seed { name: "FRC_20260226_191502.wpilog", tags: &["intake jam"], notes: "Note stuck at the indexer twice.", by: 0 },
    Seed { name: "FRC_20260306_093015_NCWAK_P2.wpilog", tags: &[], notes: "", by: 1 },
    Seed { name: "FRC_20260306_141503_NCWAK_Q3.wpilog", tags: &["auto"], notes: "", by: 0 },
    Seed { name: "FRC_20260306_153044_NCWAK_Q9.wpilog", tags: &["comms"], notes: "Lost comms at 1:12, came back at 1:20.", by: 0 },
    Seed { name: "FRC_20260306_165912_NCWAK_Q16.wpilog", tags: &[], notes: "", by: 2 },
    Seed { name: "FRC_20260307_101211_NCWAK_Q24.wpilog", tags: &["climb"], notes: "", by: 2 },
    Seed { name: "FRC_20260307_113540_NCWAK_Q31.wpilog", tags: &["auto", "vision"], notes: "Four piece auto worked.", by: 0 },
    Seed { name: "FRC_20260307_151005_NCWAK_E2.wpilog", tags: &["defense"], notes: "", by: 1 },
    Seed { name: "FRC_20260307_162230_NCWAK_E7.wpilog", tags: &["brownout"], notes: "", by: 1 },
    Seed { name: "FRC_20260320_092248_NCJOH_P1.wpilog", tags: &[], notes: "", by: 3 },
    Seed { name: "FRC_20260320_134412_NCJOH_Q5.wpilog", tags: &["intake jam"], notes: "", by: 3 },
    Seed { name: "FRC_20260320_150101_NCJOH_Q12.wpilog", tags: &["auto"], notes: "", by: 0 },
    Seed { name: "FRC_20260321_104455_NCJOH_Q27.wpilog", tags: &["swerve"], notes: "Front left module drifted.", by: 2 },
    Seed { name: "FRC_20260321_141503_NCJOH_E4.wpilog", tags: &[], notes: "", by: 2 },
    Seed { name: "FRC_20260403_101520_NCCMP_Q8.wpilog", tags: &["auto"], notes: "", by: 0 },
    Seed { name: "FRC_20260403_133305_NCCMP_Q19.wpilog", tags: &["comms", "brownout"], notes: "Radio rebooted on the bump.", by: 1 },
    Seed { name: "FRC_20260403_160640_NCCMP_Q33.wpilog", tags: &["climb"], notes: "", by: 3 },
    Seed { name: "FRC_20260404_094210_NCCMP_Q41.wpilog", tags: &["vision"], notes: "", by: 0 },
    Seed { name: "FRC_20260404_143355_NCCMP_E1.wpilog", tags: &["defense"], notes: "", by: 1 },
    Seed { name: "FRC_20260404_160020_NCCMP_E5.wpilog", tags: &[], notes: "", by: 2 },
    Seed { name: "FRC_20260404_171150_NCCMP_F1.wpilog", tags: &["auto", "climb"], notes: "Finals 1.", by: 0 },
    Seed { name: "FRC_20261018_121530_RAMPRIOT_Q6.wpilog", tags: &["new driver"], notes: "", by: 3 },
    Seed { name: "FRC_20261108_160000.wpilog", tags: &[], notes: "", by: 4 },
    Seed {
        name: "WPILIB_20261120_193355.wpilog",
        tags: &["systemcore", "bring-up"],
        notes: "First drive on the Systemcore test chassis.",
        by: 4,
    },
];

pub async fn build(dir: &Path) -> Result<(Library, FakeRobots)> {
    std::fs::create_dir_all(dir)?;
    let root = dir.join("workspace");
    std::fs::create_dir_all(&root)?;
    let id = crate::sync::initialize(&root)?;
    let lib = Library::open(&root, &id, &dir.join("local"), "Casey Rivera", "demo")?;
    for (i, s) in SEASON.iter().enumerate() {
        let by = if s.by == 0 { ME } else { TEAMMATES[s.by - 1] };
        let meta = LogMeta::from_filename(s.name, None, Source::Robot);
        let year = meta.log_time_utc.as_deref().unwrap_or("2026").get(0..4).unwrap_or("2026").to_string();
        let bytes = demo_wpilog(180 + (i as u32 * 37) % 420, i as u32);
        let mut m = meta;
        m.tags = s.tags.iter().map(|t| t.to_string()).collect();
        m.notes = s.notes.to_string();
        m.uploader_email = Some(by.to_string());
        m.uploader_name = None;
        let folder = root.join(year);
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(s.name);
        std::fs::write(&path, bytes)?;
        if i >= 3 {
            lib.index_existing(&path, m, String::new(), None)?;
        }
    }
    // The team's robot names, as Settings keeps them. The third robot has no name yet.
    let names = RobotMap {
        robots: vec![
            RobotEntry { serial: "03260A73".into(), name: "Hopper".into() },
            RobotEntry { serial: "0319C2D4".into(), name: "Practice bot".into() },
        ],
    };
    lib.save_robot_map(&Default::default(), &names)?;
    let robots = FakeRobots::new();
    let rio = &robots.roborio;
    rio.set_read_speed(DEMO_ROBOT_BPS);
    // Already in the workspace (seeded above with the same bytes).
    rio.add_file("/home/lvuser/logs/FRC_20261108_160000.wpilog", demo_wpilog(180 + (27 * 37) % 420, 27), 1_762_617_600);
    rio.add_file("/home/lvuser/logs/FRC_20261115_154210.wpilog", demo_wpilog(1500, 101), 1_763_221_330);
    rio.add_file("/home/lvuser/logs/FRC_20261122_183355.wpilog", demo_wpilog(1100, 102), 1_763_836_435);
    rio.add_file("/home/lvuser/logs/FRC_20261203_190512_RAMPRIOT_Q14.wpilog", demo_wpilog(900, 103), 1_764_788_712);
    rio.add_file("/u/logs/FRC_20261129_142005.wpilog", demo_wpilog(1300, 104), 1_764_426_005);
    rio.add_file("/home/lvuser/logs/FRC_TBD_5f3a9c21d4e8b7a6.wpilog", demo_wpilog(20, 105), 1_764_810_000);
    rio.add_growing_file("/home/lvuser/logs/FRC_20261204_011500.wpilog", demo_wpilog(60, 106), 1_764_810_900);

    let sc = &robots.systemcore;
    sc.set_read_speed(DEMO_ROBOT_BPS);
    sc.add_file("/home/systemcore/logs/WPILIB_20261120_193355.wpilog", demo_wpilog(180 + (28 * 37) % 420, 28), 1_763_667_235);
    sc.add_file("/home/systemcore/logs/WPILIB_20261201_200130.wpilog", demo_wpilog(1200, 201), 1_764_619_290);
    sc.add_file("/home/systemcore/logs/WPILIB_20261202_201845_ALPHA_T1.wpilog", demo_wpilog(1000, 202), 1_764_706_725);
    sc.add_file("/u/logs/WPILIB_20261203_193020.wpilog", demo_wpilog(1400, 203), 1_764_790_220);
    sc.add_file("/home/systemcore/logs/WPILIB_TBD_00ff12ab34cd56ef.wpilog", demo_wpilog(10, 204), 1_764_800_000);

    Ok((lib, robots))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn demo_has_a_catalog_and_two_robots_with_new_logs() {
        let dir = tempfile::tempdir().unwrap();
        let (lib, robots) = build(dir.path()).await.unwrap();
        assert_eq!(lib.index.log_count().unwrap() as usize, SEASON.len() - 3);
        assert!(robots.roborio.file_count() >= 5 && robots.systemcore.file_count() >= 4);
        let facets = lib.index.facets().unwrap();
        assert!(facets.events.iter().any(|e| e.value == "NCWAK"));
        assert!(facets.uploaders.len() >= 4);
        assert_eq!(facets.serials.len(), 3, "three robots show up in the logs");
        assert_eq!(lib.unread_counts().unwrap().readable, 3, "the oldest logs are left for the Scan button");
        assert_eq!(lib.robot_map().unwrap().robots.len(), 2);
    }
}
