//! The client's `/outputfile inventory` dump: what a character is carrying.
//!
//! The client writes a tab-separated snapshot per character, named
//! `<Character>_<server>-Inventory.txt`, into the game folder:
//!
//! ```text
//! Location        Name                     ID      Count  Slots
//! Any Slot        Boots of the Long Road +1 177708  1      10
//! Any Slot-Slot1  Empty                     0       0      0
//! ```
//!
//! Only the names, their `+N` grades and the counts are read. The dump is a snapshot the
//! client overwrites, so it answers "what is in the bags now" and nothing
//! about the past.

use crate::items::split_grade;

/// The highest grade the game rolls, and so the highest a trailing `+N` can
/// mean.
///
/// Beyond it the suffix is part of the name. Without the bound, an item
/// legitimately called `... +12` would be filed as a twelfth grade of an item
/// that does not exist, and its real name would never appear.
const MAX_GRADE: u32 = 10;

const SUFFIX: &str = "-Inventory.txt";

/// Whether a file is an inventory dump, by the client's own naming.
pub fn is_inventory(name: &str) -> bool {
    name.rsplit('/').next().unwrap_or(name).ends_with(SUFFIX)
}

/// The character and server a dump belongs to, where its name says so.
///
/// The filename is the only place they are stated, so a file renamed by hand
/// loses them. That is why they are optional rather than a parse failure:
/// the items in the file are still good.
pub fn who(name: &str) -> Option<(String, String)> {
    let n = name.rsplit('/').next().unwrap_or(name);
    let stem = n.strip_suffix(SUFFIX)?;
    let (character, server) = stem.split_once('_')?;
    if character.is_empty() || server.is_empty() {
        return None;
    }
    Some((character.to_string(), server.to_string()))
}

/// One item, as one line of a dump states it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// The name with any grade suffix removed, spelled as the client wrote it.
    pub item: String,
    /// The `+N` on the name, or 0 for none.
    pub grade: u32,
    /// How many are in the slot: the dump's Count column, or 1 where a dump
    /// has none.
    pub count: u32,
}

/// Split a name into its base and grade, bounded by [`MAX_GRADE`].
fn graded(name: &str) -> (String, u32) {
    match split_grade(name) {
        (base, Some(g)) if (1..=MAX_GRADE).contains(&g) && !base.is_empty() => {
            (base.to_string(), g)
        }
        _ => (name.trim().to_string(), 0),
    }
}

/// Read a `/outputfile inventory` dump.
///
/// Fails only when the file is not one: an unreadable *row* is skipped, since
/// a dump is a snapshot and a single malformed line is not a reason to lose
/// the eight hundred beside it. Empty bag slots (named `Empty`, numbered 0)
/// are not items.
pub fn read_inventory(text: &str) -> anyhow::Result<Vec<Reading>> {
    let mut lines = text.lines().map(|l| l.trim_end_matches('\r'));
    let header: Vec<&str> = lines
        .next()
        .map(|h| h.split('\t').map(str::trim).collect())
        .unwrap_or_default();
    let col = |want: &str| header.iter().position(|h| h.eq_ignore_ascii_case(want));
    let count_at = col("Count");
    let (Some(name_at), Some(id_at)) = (col("Name"), col("ID")) else {
        anyhow::bail!("no Name and ID columns; this is not an inventory dump");
    };

    let mut out = Vec::new();
    for line in lines {
        let cells: Vec<&str> = line.split('\t').collect();
        let (Some(name), Some(id)) = (cells.get(name_at), cells.get(id_at)) else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name == "Empty" || id.trim().parse::<u32>().unwrap_or(0) == 0 {
            continue;
        }
        let (item, grade) = graded(name);
        if item.is_empty() {
            continue;
        }
        let count = count_at
            .and_then(|i| cells.get(i))
            .and_then(|c| c.trim().parse::<u32>().ok())
            .unwrap_or(1)
            .max(1);
        out.push(Reading { item, grade, count });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "Location\tName\tID\tCount\tSlots\r\n\
                        Any Slot\tBoots of the Long Road +1\t177708\t1\t10\r\n\
                        Any Slot-Slot1\tEmpty\t0\t0\t0\r\n\
                        Ear\tDiamondine Earring +5\t10165\t1\t10\r\n\
                        Neck\tPotion +12\t5\t1\t0\r\n";

    #[test]
    fn a_dump_gives_names_and_grades_and_skips_empty_slots() {
        let rows = read_inventory(DUMP).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].item, "Boots of the Long Road");
        assert_eq!(rows[0].grade, 1);
        assert_eq!(rows[0].count, 1);
        assert!(rows.iter().all(|r| r.item != "Empty"));
    }

    #[test]
    fn a_grade_beyond_the_game_s_range_is_part_of_the_name() {
        let rows = read_inventory(DUMP).unwrap();
        assert_eq!(rows[2].item, "Potion +12");
        assert_eq!(rows[2].grade, 0);
    }

    #[test]
    fn a_file_of_the_wrong_kind_fails_rather_than_reading_empty() {
        assert!(read_inventory("hello\r\nworld\r\n").is_err());
    }

    #[test]
    fn the_character_comes_from_the_client_s_own_naming() {
        assert!(is_inventory("/games/eq/Tharn_halas-Inventory.txt"));
        assert!(!is_inventory("eqlog_Tharn_freeport.txt"));
        assert_eq!(
            who("Tharn_halas-Inventory.txt"),
            Some(("Tharn".into(), "halas".into()))
        );
        assert_eq!(who("LF_Tharn_freeport.ini"), None);
    }
}
