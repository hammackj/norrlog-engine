//! Helpers for writing trackers into a checkpoint and reading them back.
//!
//! A few trackers hold `&'static str`s: a name out of a built-in table, a
//! mode from a fixed set. A checkpoint writes them as strings, and reading
//! one back has to produce a `'static` again: [`known`] finds it in the set
//! it came from. Nothing read from a checkpoint is kept beyond the value
//! that holds it, so a corrupt or hostile one cannot grow the process.
//!
//! And JSON keys must be strings, so a map keyed by a tuple or a struct is
//! written as a list of pairs: [`pairs`].

use serde::{Deserialize, Deserializer};
use std::collections::HashMap;

/// `s` as the member of `set` it equals, or `None` if it is none of them.
pub fn known(s: &str, set: &[&'static str]) -> Option<&'static str> {
    set.iter().copied().find(|k| *k == s)
}

/// `s` from `set`, or a deserialisation error naming what was expected:
/// for a field whose every value comes from a fixed set, where an unknown
/// one means the checkpoint is not one this build wrote.
pub fn known_or_err<E: serde::de::Error>(s: &str, set: &[&'static str]) -> Result<&'static str, E> {
    known(s, set).ok_or_else(|| E::unknown_variant(s, &[]))
}

/// A `HashMap<&'static str, V>` read back with its keys taken from `set`.
/// A key outside it is dropped: it named something this build no longer
/// has, which it can do nothing with.
pub fn key_map_in<'de, D, V>(
    d: D,
    set: &[&'static str],
) -> Result<HashMap<&'static str, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    Ok(HashMap::<String, V>::deserialize(d)?
        .into_iter()
        .filter_map(|(k, v)| Some((known(&k, set)?, v)))
        .collect())
}

/// `#[serde(with = "crate::statics::pairs")]`, for a map whose keys are not
/// strings or numbers (a tuple, a struct): JSON keys must be strings, so the
/// map is written as a list of `[key, value]` pairs instead, in key order
/// so the same map is always written the same way.
pub mod pairs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<'a, M, K, V, S>(map: &'a M, s: S) -> Result<S::Ok, S::Error>
    where
        &'a M: IntoIterator<Item = (&'a K, &'a V)>,
        K: Serialize + Ord + 'a,
        V: Serialize + 'a,
        S: Serializer,
    {
        let mut all: Vec<(&K, &V)> = map.into_iter().collect();
        all.sort_by(|a, b| a.0.cmp(b.0));
        s.collect_seq(all)
    }

    pub fn deserialize<'de, M, K, V, D>(d: D) -> Result<M, D::Error>
    where
        M: FromIterator<(K, V)>,
        K: Deserialize<'de>,
        V: Deserialize<'de>,
        D: Deserializer<'de>,
    {
        Ok(Vec::<(K, V)>::deserialize(d)?.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET: [&str; 2] = ["open", "solo"];

    #[test]
    fn a_value_comes_back_as_the_member_of_its_set() {
        let read = String::from("solo");
        let got = known(&read, &SET).unwrap();
        assert!(std::ptr::eq(got, SET[1]), "the set's copy, not a new one");
        assert_eq!(known("guild hall", &SET), None);
        let e: Result<_, serde_json::Error> = known_or_err("guild hall", &SET);
        assert!(e.is_err());
    }

    #[test]
    fn a_key_outside_the_set_is_dropped_not_kept() {
        let mut d = serde_json::Deserializer::from_str(r#"{"open": 1, "anything at all": 2}"#);
        let m: HashMap<&'static str, u32> = key_map_in(&mut d, &SET).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m["open"], 1);
    }
}
