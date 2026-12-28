//! EverQuest Legends rare spawns: when a rare died in your instance, and
//! when it should be back.
//!
//! Only in an instance made for you or your group ("Nagafen's Lair -
//! Solo", "The Ruins of Sebilis 1 (Awakened)"), not the open world, where
//! anyone can take it. A tiered instance may be a dungeon crawl or made to
//! farm: the log tells them apart only once a crawl completes, so both are
//! timed. A rare is a creature a `/consider` has called "a rare creature";
//! the caller knows which.
//!
//! The respawn times are the player's (2026-12-28): 9 minutes in the
//! classic zones and 22 in Kunark's. The log never states one.

use crate::zone::{Mode, Zone};
use serde::{Deserialize, Serialize};

/// A classic zone's rare respawn, in seconds.
pub const CLASSIC_RESPAWN: i64 = 9 * 60;
/// A Kunark zone's.
pub const KUNARK_RESPAWN: i64 = 22 * 60;

/// How long a respawned rare's timer stays listed, as "should be up".
const SHOWN_AFTER: i64 = 15 * 60;

/// Words of the Ruins of Kunark zones' names, as the client writes them.
pub const KUNARK_ZONES: &[&str] = &[
    "burning wood",
    "cabilis",
    "chardok",
    "city of mist",
    "dalnir",
    "dreadlands",
    "droga",
    "emerald jungle",
    "field of bone",
    "firiona vie",
    "frontier mountains",
    "howling stones",
    "kaesora",
    "karnor's castle",
    "kurn's tower",
    "lake of ill omen",
    "nurga",
    "overthere",
    "sebilis",
    "skyfire",
    "swamp of no hope",
    "timorous deep",
    "trakanon's teeth",
    "veeshan's peak",
    "veksar",
    "warsliks",
];

/// Whether a place (the name, mode and tier taken off) is in Kunark.
pub fn is_kunark_zone(place: &str) -> bool {
    let p = place.to_lowercase();
    KUNARK_ZONES.iter().any(|w| p.contains(w))
}

/// A place's rare respawn, in seconds.
pub fn respawn_secs(place: &str) -> i64 {
    if is_kunark_zone(place) {
        KUNARK_RESPAWN
    } else {
        CLASSIC_RESPAWN
    }
}

/// Whether a zone label is an instance of your own: solo, group or
/// tiered.
pub fn is_own_instance(label: &str) -> bool {
    let z = Zone::parse(label);
    matches!(z.mode, Mode::Solo | Mode::Group) || z.modifier.is_some()
}

/// One rare's death and when it should respawn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RareTimer {
    pub name: String,
    /// The zone as the client wrote it.
    pub zone: String,
    /// When it died, and when it should be back (log time).
    pub killed: i64,
    pub respawn: i64,
}

/// The rares killed in your instances, newest death per rare and zone.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RareTimers {
    timers: Vec<RareTimer>,
}

impl RareTimers {
    /// A rare died at `at` in the zone `label`. Elsewhere than your own
    /// instance, nothing is kept.
    pub fn on_kill(&mut self, at: i64, label: &str, name: &str) {
        if !is_own_instance(label) {
            return;
        }
        let place = Zone::parse(label).name;
        self.timers
            .retain(|t| !(t.zone == label && t.name.eq_ignore_ascii_case(name)));
        self.timers.retain(|t| at - t.respawn < SHOWN_AFTER);
        self.timers.push(RareTimer {
            name: name.to_string(),
            zone: label.to_string(),
            killed: at,
            respawn: at + respawn_secs(&place),
        });
    }

    /// The timers of the zone you are in, soonest back first, until a
    /// while after they should have respawned.
    pub fn current(&self, label: Option<&str>, now: i64) -> Vec<RareTimer> {
        let Some(label) = label.filter(|l| is_own_instance(l)) else {
            return Vec::new();
        };
        let mut out: Vec<RareTimer> = self
            .timers
            .iter()
            .filter(|t| t.zone == label && now - t.respawn < SHOWN_AFTER)
            .cloned()
            .collect();
        out.sort_by_key(|t| (t.respawn, t.name.clone()));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kunark_rares_take_longer_than_classic_ones() {
        assert_eq!(respawn_secs("The Ruins of Sebilis"), 22 * 60);
        assert_eq!(respawn_secs("Karnor's Castle"), 22 * 60);
        assert_eq!(respawn_secs("Nagafen's Lair"), 9 * 60);
        assert_eq!(respawn_secs("The Plane of Hate"), 9 * 60);
        assert!(is_own_instance("Nagafen's Lair - Solo"));
        assert!(is_own_instance("The Plane of Fear - Group"));
        assert!(!is_own_instance("Nagafen's Lair"), "the open zone");
        assert!(
            is_own_instance("The Ruins of Sebilis 1 (Awakened)"),
            "tiered: a crawl, or farmed"
        );
    }

    /// A rare's timer is kept for the instance it died in, replaced when it
    /// dies again, and listed only while you are there, until a while
    /// after it should be back.
    #[test]
    fn a_rare_killed_in_your_instance_is_timed() {
        let mut t = RareTimers::default();
        let solo = "Karnor's Castle - Solo";
        t.on_kill(1000, solo, "Venril Sathir's Guard");
        t.on_kill(1000, "Karnor's Castle", "Open World Rare");
        t.on_kill(1100, "Nagafen's Lair - Solo", "Lord Nagafen's Kin");
        let now = t.current(Some(solo), 1200);
        assert_eq!(now.len(), 1);
        assert_eq!((now[0].killed, now[0].respawn), (1000, 1000 + 22 * 60));
        assert!(t.current(Some("Karnor's Castle"), 1200).is_empty());
        assert_eq!(
            t.current(Some("Nagafen's Lair - Solo"), 1200)[0].respawn,
            1100 + 9 * 60
        );

        t.on_kill(3000, solo, "Venril Sathir's Guard");
        let now = t.current(Some(solo), 3000);
        assert_eq!(now.len(), 1, "the newest death only");
        assert_eq!(now[0].killed, 3000);
        assert!(
            t.current(Some(solo), 3000 + 22 * 60 + 15 * 60).is_empty(),
            "long since back"
        );
    }
}
