//! Coin: what came in from corpses, auto-sold loot and merchants, and what
//! went out to merchants, by day, zone and kind.

use crate::{Event, LogEntry};
use std::collections::BTreeMap;

/// Where coin came from, or went.
///
/// Corpse coin includes a group's split ("You receive … as your split"):
/// the parser files both as [`crate::Event::CoinLoot`], and either way it is coin
/// off something you killed. `Spent` is merchant purchases, kept apart so
/// the income figures are what came in, not a net.
#[derive(
    serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
pub enum CoinKind {
    Corpse,
    AutoSold,
    Merchant,
    Spent,
}

impl CoinKind {
    pub const ALL: [CoinKind; 4] = [
        CoinKind::Corpse,
        CoinKind::AutoSold,
        CoinKind::Merchant,
        CoinKind::Spent,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CoinKind::Corpse => "corpse",
            CoinKind::AutoSold => "autosold",
            CoinKind::Merchant => "merchant",
            CoinKind::Spent => "spent",
        }
    }

    pub fn parse(s: &str) -> Option<CoinKind> {
        CoinKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Whether it is money in rather than money out.
    pub fn income(self) -> bool {
        self != CoinKind::Spent
    }
}

/// One day's coin of one kind in one zone.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoinTotal {
    pub copper: u64,
    pub times: u64,
    pub first: i64,
    pub last: i64,
}

/// The day a log timestamp falls on, as days since 1970-01-01.
///
/// Log timestamps are the client's local wall time read as though it were
/// UTC, so dividing them by a day gives the local date the player saw.
pub fn log_day(ts: i64) -> i64 {
    ts.div_euclid(86_400)
}

/// Every coin moved, by day, zone and kind, and each income in order for
/// rates.
///
/// Coin arriving before any zone was announced is filed under an empty zone
/// rather than dropped: it is still coin you made.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default)]
pub struct CoinCollector {
    #[serde(with = "crate::statics::pairs")]
    totals: BTreeMap<(i64, String, CoinKind), CoinTotal>,
    /// Every coin moved, oldest first: what a session's split and a
    /// per-hour rate over any window are computed from.
    moves: Vec<(i64, CoinKind, u64)>,
}

impl CoinCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every (day, zone, kind) with its total.
    pub fn totals(&self) -> &BTreeMap<(i64, String, CoinKind), CoinTotal> {
        &self.totals
    }

    /// Income since `since`, inclusive, in copper.
    pub fn income_since(&self, since: i64) -> u64 {
        self.by_kind_since(since)
            .into_iter()
            .filter(|(k, _)| k.income())
            .map(|(_, c)| c)
            .sum()
    }

    /// Each kind's total from `since` on, in copper.
    pub fn by_kind_since(&self, since: i64) -> BTreeMap<CoinKind, u64> {
        let at = self.moves.partition_point(|(t, _, _)| *t < since);
        let mut out = BTreeMap::new();
        for (_, kind, copper) in &self.moves[at..] {
            *out.entry(*kind).or_default() += copper;
        }
        out
    }

    fn add(&mut self, at: i64, zone: Option<&str>, kind: CoinKind, copper: u64) {
        if copper == 0 {
            return;
        }
        let zone = zone
            .map(|z| crate::zone::Zone::parse(z).name)
            .unwrap_or_default();
        let row = self
            .totals
            .entry((log_day(at), zone, kind))
            .or_insert(CoinTotal {
                first: at,
                ..Default::default()
            });
        row.copper += copper;
        row.times += 1;
        row.last = at;
        // Lines arrive in order, so this is a push; the search keeps it
        // sorted if one ever does not.
        let i = self.moves.partition_point(|(t, _, _)| *t <= at);
        self.moves.insert(i, (at, kind, copper));
    }
}

impl CoinCollector {
    /// File one line's coin, if it moved any. `zone` is the client's zone
    /// label at the time.
    pub fn on_entry(&mut self, entry: &LogEntry, zone: Option<&str>) {
        let (kind, coin) = match &entry.event {
            Event::CoinLoot { coin } => (CoinKind::Corpse, coin),
            Event::MerchantSale { coin, .. } => (CoinKind::Merchant, coin),
            Event::ItemPurchased { coin, .. } => (CoinKind::Spent, coin),
            Event::Loot {
                disposition: crate::event::LootDisposition::Sold(coin),
                ..
            } => (CoinKind::AutoSold, coin),
            _ => return,
        };
        self.add(entry.timestamp, zone, kind, coin.as_copper());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind reads back from the word it is stored as, and nothing
    /// else reads as a kind.
    #[test]
    fn a_coin_kind_round_trips_through_its_word() {
        for k in CoinKind::ALL {
            assert_eq!(CoinKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(CoinKind::parse("Corpse"), None, "stored lower-case");
        assert!(CoinKind::Corpse.income() && !CoinKind::Spent.income());
    }

    #[test]
    fn coin_is_filed_by_day_zone_and_kind() {
        let mut c = CoinCollector::new();
        let day = 20_000 * 86_400;
        c.add(
            day + 60,
            Some("The Plane of Valor"),
            CoinKind::Corpse,
            12_034,
        );
        c.add(
            day + 120,
            Some("The Plane of Valor"),
            CoinKind::Corpse,
            2_000,
        );
        c.add(
            day + 180,
            Some("The Plane of Valor"),
            CoinKind::Spent,
            4_000,
        );
        c.add(day + 86_400 + 600, None, CoinKind::Corpse, 1_000);
        let pov = "The Plane of Valor".to_string();
        let corpse = c.totals()[&(20_000, pov, CoinKind::Corpse)];
        assert_eq!((corpse.copper, corpse.times), (14_034, 2));
        assert_eq!(c.income_since(0), 15_034, "spending is not income");
        assert_eq!(c.income_since(day + 86_400), 1_000);
    }
}
