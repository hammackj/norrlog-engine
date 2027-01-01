//! The client's `/outputfile achievements` dump, and the slayer
//! achievements in it: how close each is, and what is left to kill.
//!
//! The client writes one per character, `<Character>_<server>-Achievements.txt`,
//! into the game folder. A line with no leading status is a section; `C` or
//! `I` (complete, incomplete) and one tab start an achievement; two tabs
//! start one of its objectives, with a tab and `have/need` after the text
//! while it is unfinished (tabs drawn as →):
//!
//! ```text
//! Slayer: Conquest
//! I→Orc Stomp!
//! I→→Orcs and Wereorcs.→683/5000
//! C→We Are the Dead!
//! C→→Animated Armors, Ghosts, Ghouls, Mummies, ...
//! Slayer: General
//! I→Megadeath
//! I→→Complete the achievement "A Force of Nature"
//! I→→(Optional) Complete the achievement "Foreign Affair"
//! ```
//!
//! A finished objective loses its count, so only the unfinished say how far
//! along they are.

use serde::{Deserialize, Serialize};

const SUFFIX: &str = "-Achievements.txt";

/// The file a character's dump is written to.
pub fn dump_name(character: &str, server: &str) -> String {
    format!("{character}_{server}{SUFFIX}")
}

/// One objective of an achievement.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Objective {
    /// What it asks, "(Optional) " taken off: the creatures to kill, or the
    /// achievement to complete.
    pub text: String,
    pub done: bool,
    /// Not needed to complete the achievement.
    pub optional: bool,
    /// How many so far, and how many it wants, while unfinished.
    pub have: Option<u32>,
    pub need: Option<u32>,
    /// The achievement it asks you to complete, for a "Complete the
    /// achievement" objective.
    pub requires: Option<String>,
}

/// One achievement, in its section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Achievement {
    /// The section, as the dump writes it: "Slayer: Conquest".
    pub section: String,
    pub name: String,
    pub done: bool,
    pub objectives: Vec<Objective>,
}

/// Every achievement a dump lists, in its order.
pub fn read(text: &str) -> Vec<Achievement> {
    let mut out: Vec<Achievement> = Vec::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let Some((status, rest)) = line.split_once('\t') else {
            section = line.trim().to_string();
            continue;
        };
        let done = match status {
            "C" => true,
            "I" => false,
            _ => {
                section = line.trim().to_string();
                continue;
            }
        };
        if let Some(obj) = rest.strip_prefix('\t') {
            let Some(a) = out.last_mut() else { continue };
            a.objectives.push(objective(obj, done));
        } else {
            out.push(Achievement {
                section: section.clone(),
                name: rest.trim().to_string(),
                done,
                objectives: Vec::new(),
            });
        }
    }
    out
}

fn objective(text: &str, done: bool) -> Objective {
    let (text, count) = match text.rsplit_once('\t') {
        Some((t, c)) => (t, c.trim()),
        None => (text, ""),
    };
    let (have, need) = count
        .split_once('/')
        .and_then(|(h, n)| Some((h.trim().parse().ok()?, n.trim().parse().ok()?)))
        .map_or((None, None), |(h, n)| (Some(h), Some(n)));
    let text = text.trim();
    let (optional, text) = match text.strip_prefix("(Optional)") {
        Some(t) => (true, t.trim()),
        None => (false, text),
    };
    let requires = text
        .strip_prefix("Complete the achievement")
        .map(|r| r.trim().trim_matches('"').to_string())
        .filter(|r| !r.is_empty());
    Objective {
        text: text.to_string(),
        done,
        optional,
        have,
        need,
        requires,
    }
}

/// Fold another dump of the same character into `into`: an alias's dump,
/// written at another time. Counts only go up, so the larger wins, and
/// done in either is done.
pub fn merge(into: &mut Vec<Achievement>, other: Vec<Achievement>) {
    for a in other {
        let Some(mine) = into
            .iter_mut()
            .find(|m| m.section == a.section && m.name == a.name)
        else {
            into.push(a);
            continue;
        };
        mine.done |= a.done;
        for o in a.objectives {
            match mine.objectives.iter_mut().find(|m| m.text == o.text) {
                Some(m) => {
                    m.done |= o.done;
                    if o.have > m.have {
                        m.have = o.have;
                        m.need = o.need.or(m.need);
                    }
                }
                None => mine.objectives.push(o),
            }
        }
    }
    for a in into.iter_mut() {
        if a.done {
            for o in &mut a.objectives {
                o.done = true;
            }
        }
        for o in &mut a.objectives {
            if o.done {
                (o.have, o.need) = (None, None);
            }
        }
    }
}

/// One slayer achievement: how close it is and what is left.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlayerEntry {
    /// The section without "Slayer: ": General, Conquest, Special, Skill.
    pub kind: String,
    pub name: String,
    pub done: bool,
    /// 0 to 1: the share of its needed objectives done, an unfinished count
    /// by how far along it is, a needed achievement by its own share.
    pub progress: f64,
    /// Kills still wanted by its unfinished counted objectives.
    pub kills_left: u32,
    /// Its needed objectives, and how many are done.
    pub needed: u32,
    pub needed_done: u32,
    /// What is left, needed first, then optional.
    pub left: Vec<Objective>,
}

const SLAYER: &str = "Slayer:";

/// The slayer achievements, unfinished first and the closest of those
/// first, then the finished ones.
pub fn slayer(all: &[Achievement]) -> Vec<SlayerEntry> {
    let mut out: Vec<SlayerEntry> = all
        .iter()
        .filter(|a| a.section.starts_with(SLAYER))
        .map(|a| {
            let needed: Vec<&Objective> = a.objectives.iter().filter(|o| !o.optional).collect();
            let progress = if a.done { 1.0 } else { share(a, all, 0) };
            let mut left: Vec<Objective> = a
                .objectives
                .iter()
                .filter(|o| !o.done && !a.done)
                .cloned()
                .collect();
            left.sort_by_key(|o| o.optional);
            SlayerEntry {
                kind: a.section[SLAYER.len()..].trim().to_string(),
                name: a.name.clone(),
                done: a.done,
                progress,
                kills_left: left
                    .iter()
                    .filter(|o| !o.optional)
                    .filter_map(|o| Some(o.need?.saturating_sub(o.have?)))
                    .sum(),
                needed: needed.len() as u32,
                needed_done: needed.iter().filter(|o| o.done || a.done).count() as u32,
                left,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        a.done
            .cmp(&b.done)
            .then(b.progress.total_cmp(&a.progress))
            .then(a.kills_left.cmp(&b.kills_left))
            .then(a.name.cmp(&b.name))
    });
    out
}

/// How far along an achievement is, 0 to 1. `depth` stops a loop of
/// achievements that ask for each other.
fn share(a: &Achievement, all: &[Achievement], depth: u8) -> f64 {
    if a.done {
        return 1.0;
    }
    let needed: Vec<&Objective> = a.objectives.iter().filter(|o| !o.optional).collect();
    if needed.is_empty() {
        return 0.0;
    }
    let sum: f64 = needed
        .iter()
        .map(|o| {
            if o.done {
                return 1.0;
            }
            if let (Some(h), Some(n)) = (o.have, o.need.filter(|n| *n > 0)) {
                return (f64::from(h) / f64::from(n)).min(1.0);
            }
            match &o.requires {
                Some(r) if depth < 4 => all
                    .iter()
                    .find(|x| x.name.eq_ignore_ascii_case(r))
                    .map_or(0.0, |x| share(x, all, depth + 1)),
                _ => 0.0,
            }
        })
        .sum();
    sum / needed.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "Slayer: General\r\n\
I\tMegadeath\r\n\
I\t\tComplete the achievement \"Orc Stomp!\"\r\n\
C\t\tComplete the achievement \"We Are the Dead!\"\r\n\
I\t\t(Optional) Complete the achievement \"Bunnyslayer\"\r\n\
Slayer: Conquest\r\n\
I\tOrc Stomp!\r\n\
I\t\tOrcs and Wereorcs.\t683/5000\r\n\
C\tWe Are the Dead!\r\n\
C\t\tAnimated Armors, Ghosts.\r\n\
I\tYour God Has Found You Lacking\r\n\
I\t\tGods.\t98/100\r\n\
Slayer: Special\r\n\
I\tI'm a People Person!\r\n\
C\t\tHumans\r\n\
I\t\tWood Elves\t1/10\r\n\
I\t\tHalflings\t4/10\r\n\
C\t\tGnomes\r\n\
EverQuest: General\r\n\
I\tNorrathian Slayer\r\n\
I\t\tHunter of Faydwer\r\n";

    #[test]
    fn a_dump_reads_into_sections_achievements_and_objectives() {
        let a = read(DUMP);
        assert_eq!(a.len(), 6);
        let orc = &a[1];
        assert_eq!(
            (orc.section.as_str(), orc.name.as_str(), orc.done),
            ("Slayer: Conquest", "Orc Stomp!", false)
        );
        assert_eq!(orc.objectives[0].text, "Orcs and Wereorcs.");
        assert_eq!(
            (orc.objectives[0].have, orc.objectives[0].need),
            (Some(683), Some(5000))
        );
        let mega = &a[0].objectives;
        assert_eq!(mega[0].requires.as_deref(), Some("Orc Stomp!"));
        assert!(mega[2].optional && mega[2].requires.as_deref() == Some("Bunnyslayer"));
        assert_eq!(a[5].section, "EverQuest: General");
    }

    #[test]
    fn slayer_puts_the_closest_first_and_says_what_is_left() {
        let s = slayer(&read(DUMP));
        let names: Vec<&str> = s.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Your God Has Found You Lacking",
                "I'm a People Person!",
                "Megadeath",
                "Orc Stomp!",
                "We Are the Dead!",
            ],
            "the Norrathian Slayer is not a slayer achievement"
        );
        assert_eq!((s[0].kind.as_str(), s[0].kills_left), ("Conquest", 2));
        let people = &s[1];
        assert!((people.progress - (2.0 + 0.1 + 0.4) / 4.0).abs() < 1e-9);
        assert_eq!(
            (people.needed, people.needed_done, people.kills_left),
            (4, 2, 15)
        );
        let left: Vec<&str> = people.left.iter().map(|o| o.text.as_str()).collect();
        assert_eq!(left, ["Wood Elves", "Halflings"]);
        // Megadeath: We Are the Dead done, Orc Stomp 683/5000 along.
        let mega = &s[2];
        assert!((mega.progress - (0.1366 + 1.0) / 2.0).abs() < 1e-9);
        assert_eq!(mega.left.last().map(|o| o.optional), Some(true));
        assert!(s[4].done && s[4].left.is_empty());
    }

    #[test]
    fn an_alias_dump_merges_by_the_larger_count() {
        let mut a = read(DUMP);
        let newer = DUMP
            .replace("683/5000", "900/5000")
            .replace("I\t\tWood Elves\t1/10", "C\t\tWood Elves");
        merge(&mut a, read(&newer.replace("98/100", "50/100")));
        let s = slayer(&a);
        let orc = s.iter().find(|e| e.name == "Orc Stomp!").unwrap();
        assert_eq!(orc.kills_left, 4100);
        let god = s.iter().find(|e| e.name.starts_with("Your God")).unwrap();
        assert_eq!(god.kills_left, 2, "an older, lower count does not win");
        let people = s.iter().find(|e| e.name.starts_with("I'm a")).unwrap();
        assert_eq!(people.needed_done, 3);
        assert_eq!(dump_name("Tharn", "halas"), "Tharn_halas-Achievements.txt");
    }
}
