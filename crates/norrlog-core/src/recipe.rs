//! A recipe book: what a combine makes, out of what, in which tradeskill.
//!
//! # Why this exists
//!
//! The client never names the tradeskill on a combine line, so
//! [`crate::tradeskill`] infers it from an adjacent skill-up. That works right
//! up until a recipe stops skilling you up — which is exactly when you do most
//! of your combines — and it never works at all for a recipe that has never
//! skilled you up in this log. Those combines are left unattributed, and no
//! amount of cleverness about the log will fix it: the evidence is not there.
//!
//! So it is supplied instead, and a product found in the book is declared
//! rather than guessed at. The recipes come from the game itself: those the
//! item sites have collected (eqldb for Legends, eqdb for EverQuest) and
//! those a local collector has seen. The daemon gathers them into files for
//! the game being played and names each with [`RecipeBook::use_file`];
//! without any, combines are attributed from the log alone. Only the list of
//! tools is built in. Nothing is taken from EQTraders' listings.
//!
//! # Tools are not products
//!
//! A combine hands back the tools it used, and the client announces that with
//! the same line it uses for the thing you actually made:
//!
//! ```text
//! You have fashioned the items together to create something new: Small Piece of High Quality Ore.
//! You have fashioned the items together to create something new: Smithing Chisel.
//! ```
//!
//! Read literally that is two combines, and on one character's log it inflated
//! Blacksmithing by 113 combines that never happened — and worse, put the real
//! combine's components under the chisel. Nothing in the line distinguishes the
//! two cases, so the book carries a list of tools, and a "fashioned" line
//! naming one is the tool coming back.

use crate::game::Game;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

/// What ships with the build: the tools, and no recipes.
const EMBEDDED: &str = include_str!("../assets/recipe-tools.json");

/// Books to read on first use, named by [`RecipeBook::use_file`].
static EXTRA: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// One input to a recipe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Component {
    pub item: String,
    #[serde(default = "one")]
    pub qty: u32,
    /// Sold by a merchant, per the source listing.
    #[serde(default)]
    pub vendor: bool,
}

fn one() -> u32 {
    1
}

fn default_game() -> Game {
    Game::EverQuest
}

/// One way of making one item.
///
/// Everything but the product and the skill is optional, because a hand-written
/// entry may know only which tradeskill a recipe belongs to. An absent
/// `components` means its inputs are not recorded here — which is not the same
/// as a recipe that takes no inputs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub product: String,
    pub skill: String,
    /// Which game this recipe describes. EQTraders documents classic
    /// EverQuest, so an entry that does not say defaults to that rather than
    /// to the game currently being played — the source is what the tag is
    /// about, not the reader.
    #[serde(default = "default_game")]
    pub game: Game,
    #[serde(rename = "yield", alias = "yields", default)]
    pub yields: Option<u32>,
    #[serde(default)]
    pub trivial: Option<u32>,
    #[serde(default)]
    pub containers: Vec<String>,
    #[serde(default)]
    pub components: Option<Vec<Component>>,
    /// Annotations the source hangs off the product name — "TLP Only" and the
    /// like. Kept apart from the name, which has to match what the client
    /// writes, but kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Whether two entries describe the same way of making the same thing: one
/// game, one product, one tradeskill, one yield, and the same components in
/// the same quantities (in any order; names compared without case). Entries
/// whose components are not recorded match only each other. The trivial,
/// containers and notes are what sources disagree on for one recipe, so
/// they do not make two.
fn same_formula(a: &Recipe, b: &Recipe) -> bool {
    fn parts(r: &Recipe) -> Option<Vec<(String, u32)>> {
        r.components.as_ref().map(|cs| {
            let mut v: Vec<(String, u32)> =
                cs.iter().map(|c| (c.item.to_lowercase(), c.qty)).collect();
            v.sort();
            v
        })
    }
    a.game == b.game
        && a.product.to_lowercase() == b.product.to_lowercase()
        && a.skill.to_lowercase() == b.skill.to_lowercase()
        && a.yields == b.yields
        && parts(a) == parts(b)
}

/// A recipe book. Read one with [`RecipeBook::parse`] or any Serde
/// deserializer; both build the same book, with the tools lowercased and the
/// product index made.
///
/// The fields are public to read. After changing `tools` or `recipes` in
/// place, call [`RecipeBook::reindex`], or the lookups answer for the book
/// as it was.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(from = "RecipeBookWire")]
pub struct RecipeBook {
    pub note: String,
    /// Items a combine returns rather than produces, lowercased on load.
    pub tools: Vec<String>,
    pub recipes: Vec<Recipe>,
    /// Product key -> tradeskill, for products whose recipes agree on one.
    #[serde(skip)]
    skill_by_product: HashMap<String, String>,
}

/// A recipe book as written, before it is normalised and indexed.
#[derive(Deserialize)]
struct RecipeBookWire {
    #[serde(default)]
    note: String,
    #[serde(default)]
    tools: Vec<String>,
    #[serde(default)]
    recipes: Vec<Recipe>,
}

impl From<RecipeBookWire> for RecipeBook {
    fn from(w: RecipeBookWire) -> Self {
        let mut b = RecipeBook {
            note: w.note,
            tools: w.tools,
            recipes: w.recipes,
            skill_by_product: HashMap::new(),
        };
        b.reindex();
        b
    }
}

impl RecipeBook {
    pub fn parse(json: &str) -> serde_json::Result<Self> {
        serde_json::from_str(json)
    }

    /// Bring the lookups up to date with `tools` and `recipes` after they
    /// were changed in place: lowercase the tools and rebuild the product
    /// index.
    pub fn reindex(&mut self) {
        for t in &mut self.tools {
            *t = t.to_lowercase();
        }
        self.index();
    }

    /// Build the product -> skill index.
    ///
    /// A product whose recipes disagree about the tradeskill is left out
    /// rather than resolved arbitrarily: attribution is meant to be the part
    /// that is known for certain, and a coin toss would undermine that.
    fn index(&mut self) {
        let mut seen: HashMap<String, Option<String>> = HashMap::new();
        for r in &self.recipes {
            let key = r.product.to_lowercase();
            match seen.get(&key) {
                None => {
                    seen.insert(key, Some(r.skill.clone()));
                }
                Some(Some(s)) if !s.eq_ignore_ascii_case(&r.skill) => {
                    seen.insert(key, None);
                }
                Some(_) => {}
            }
        }
        self.skill_by_product = seen
            .into_iter()
            .filter_map(|(k, v)| Some((k, v?)))
            .collect();
    }

    /// Read a book from `path` as well, if there is one there. Each call
    /// adds one: the books are merged in the order named. Takes effect only
    /// before the first [`RecipeBook::embedded`].
    pub fn use_file(path: std::path::PathBuf) {
        if let Ok(mut v) = EXTRA.lock() {
            if !v.contains(&path) {
                v.push(path);
            }
        }
    }

    /// The tools compiled into this build, plus every book [`use_file`]
    /// named that exists.
    ///
    /// [`use_file`]: RecipeBook::use_file
    pub fn embedded() -> &'static RecipeBook {
        static BOOK: OnceLock<RecipeBook> = OnceLock::new();
        BOOK.get_or_init(|| {
            let mut book = RecipeBook::parse(EMBEDDED).unwrap_or_else(|e| {
                // Shipping a broken asset is a build-time mistake, caught by
                // the test below; carry on without it rather than taking the
                // daemon down over reference data.
                eprintln!("recipe-tools.json is not valid: {e}");
                RecipeBook::default()
            });
            let paths = EXTRA.lock().map(|v| v.clone()).unwrap_or_default();
            for path in paths.iter().filter(|p| p.is_file()) {
                match std::fs::read_to_string(path)
                    .map_err(|e| e.to_string())
                    .and_then(|s| RecipeBook::parse(&s).map_err(|e| e.to_string()))
                {
                    Ok(extra) => book.merge(extra),
                    Err(e) => eprintln!("{} is not a usable recipe book: {e}", path.display()),
                }
            }
            // The few recipes the unit tests are written against, in place of
            // the book a user would have.
            #[cfg(test)]
            book.merge(RecipeBook::parse(include_str!("../assets/test-recipes.json")).unwrap());
            book
        })
    }

    /// [`RecipeBook::embedded`] narrowed to the recipes of one game, for
    /// attributing and costing that game's combines. Every tool is kept.
    /// [`Game::Unknown`] is the whole book, every game's recipes in it.
    pub fn embedded_for(game: Game) -> &'static RecipeBook {
        static EVERQUEST: OnceLock<RecipeBook> = OnceLock::new();
        static LEGENDS: OnceLock<RecipeBook> = OnceLock::new();
        let cell = match game {
            Game::EverQuest => &EVERQUEST,
            Game::EverQuestLegends => &LEGENDS,
            Game::Unknown => return RecipeBook::embedded(),
        };
        cell.get_or_init(|| RecipeBook::embedded().for_game(game))
    }

    /// This book with only `game`'s recipes ([`Game::Unknown`]: all of
    /// them), indexed on its own: a product one game makes in Baking is
    /// not attributed for the other, and two games disagreeing on a
    /// product no longer leave it unattributed in both.
    pub fn for_game(&self, game: Game) -> RecipeBook {
        let mut b = RecipeBook {
            note: self.note.clone(),
            tools: self.tools.clone(),
            recipes: self
                .recipes
                .iter()
                .filter(|r| game == Game::Unknown || r.game == game)
                .cloned()
                .collect(),
            skill_by_product: HashMap::new(),
        };
        b.reindex();
        b
    }

    /// Fold another book's tools and recipes into this one.
    ///
    /// A recipe this book already has (the same formula: see
    /// [`same_formula`]) is not added twice; it fills in what the one held
    /// lacks. Two books from different sources often list the same recipe,
    /// and a duplicate would make the product look as if it had two ways
    /// of being made, which the costing refuses to choose between.
    pub(crate) fn merge(&mut self, other: RecipeBook) {
        for t in other.tools {
            if !self.tools.contains(&t) {
                self.tools.push(t);
            }
        }
        for r in other.recipes {
            match self.recipes.iter_mut().find(|h| same_formula(h, &r)) {
                Some(held) => {
                    if held.trivial.is_none() {
                        held.trivial = r.trivial;
                    }
                    for c in r.containers {
                        if !held.containers.contains(&c) {
                            held.containers.push(c);
                        }
                    }
                    for n in r.notes {
                        if !held.notes.contains(&n) {
                            held.notes.push(n);
                        }
                    }
                }
                None => self.recipes.push(r),
            }
        }
        self.reindex();
    }

    /// The tradeskill that makes this item, when the book knows it.
    pub fn skill_for(&self, item: &str) -> Option<&str> {
        self.skill_by_product
            .get(&item.to_lowercase())
            .map(String::as_str)
    }

    /// Whether a "fashioned" line naming this item is a tool being handed back
    /// rather than something made.
    pub fn is_tool(&self, item: &str) -> bool {
        self.tools.contains(&item.to_lowercase())
    }

    /// Every recorded way of making an item.
    pub fn recipes_for(&self, item: &str) -> impl Iterator<Item = &Recipe> {
        let key = item.to_lowercase();
        self.recipes
            .iter()
            .filter(move |r| r.product.to_lowercase() == key)
    }

    /// Every product the book can attribute, as (item, skill).
    pub fn products(&self) -> impl Iterator<Item = (&str, &str)> {
        self.skill_by_product
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recipe as an item site serves it (eqldb's `/api/recipes`), with
    /// fields the book does not keep, reads as a book entry.
    #[test]
    fn a_site_recipe_reads_as_a_book_entry() {
        let b = RecipeBook::parse(
            r#"{"recipes": [{"product": "Potion of Lesser Cohesion", "skill": "Alchemy",
                "game": "everquest-legends", "trivial": 17, "yields": 2,
                "containers": ["Medicine Bag"], "components_known": true,
                "source": "stated",
                "components": [{"item": "Fenugreek", "qty": 1, "vendor": false}]}]}"#,
        )
        .unwrap();
        let r = &b.recipes[0];
        assert_eq!(
            (r.game, r.yields, r.trivial),
            (Game::EverQuestLegends, Some(2), Some(17))
        );
        assert_eq!(b.skill_for("potion of lesser cohesion"), Some("Alchemy"));
    }

    /// The shipped tools have to parse, since [`RecipeBook::embedded`]
    /// deliberately does not panic when they do not, and the build carries
    /// no recipes of anybody else's.
    #[test]
    fn the_embedded_book_is_valid() {
        let b = RecipeBook::parse(EMBEDDED).expect("assets/recipe-tools.json should parse");
        assert!(b.is_tool("Smithing Chisel"));
        assert!(b.recipes.is_empty(), "recipes are not shipped");
        for r in &RecipeBook::embedded().recipes {
            assert!(!r.product.is_empty(), "a recipe with no product: {r:?}");
            assert!(
                crate::tradeskill::is_tradeskill(&r.skill),
                "{} is attributed to {:?}, which is not a tradeskill the client \
                 reports — check the import tool's alias table",
                r.product,
                r.skill
            );
        }
    }

    /// The gap this whole file exists to close, on the recipes that prompted
    /// it: ore that never skills you up, and a chisel that is not a product.
    #[test]
    fn the_book_attributes_the_high_quality_ore_line() {
        let b = RecipeBook::embedded();
        assert_eq!(
            b.skill_for("Small Brick of High Quality Ore"),
            Some("Blacksmithing")
        );
        assert_eq!(
            b.skill_for("small piece of high quality ore"),
            Some("Blacksmithing"),
            "lookup is case-insensitive"
        );
        assert_eq!(b.skill_for("Water Flask"), Some("Brewing"));
        assert!(b.is_tool("Smithing Chisel"));
        assert!(!b.is_tool("Small Brick of High Quality Ore"));
        assert_eq!(b.skill_for("Nothing In Particular"), None);
    }

    /// Every recipe has to say which game it describes, or the whole book is
    /// unusable to anyone who later has data from both.
    #[test]
    fn every_shipped_recipe_names_its_game() {
        for r in &RecipeBook::embedded().recipes {
            assert_ne!(
                r.game,
                Game::Unknown,
                "{} does not say which game it is from",
                r.product
            );
        }
    }

    /// An untagged entry is an EQTraders import that predates the tag, so it
    /// describes classic EverQuest — not whatever is being played now.
    #[test]
    fn an_untagged_recipe_defaults_to_classic() {
        let b = RecipeBook::parse(r#"{"recipes":[{"product":"X","skill":"Baking"}]}"#).unwrap();
        assert_eq!(b.recipes[0].game, Game::EverQuest);
        let b = RecipeBook::parse(
            r#"{"recipes":[{"product":"X","skill":"Baking","game":"everquest-legends"}]}"#,
        )
        .unwrap();
        assert_eq!(b.recipes[0].game, Game::EverQuestLegends);
    }

    /// A hand-written entry knows only the tradeskill, and must not be read as
    /// a recipe that takes no components.
    #[test]
    fn a_partial_entry_records_ignorance_rather_than_emptiness() {
        let b = RecipeBook::parse(
            r#"{"recipes":[{"product":"Kilva's Skin of Flame","skill":"Alchemy"}]}"#,
        )
        .unwrap();
        assert_eq!(b.skill_for("Kilva's Skin of Flame"), Some("Alchemy"));
        let r = b.recipes_for("Kilva's Skin of Flame").next().unwrap();
        assert!(r.components.is_none(), "unknown, not empty");
        assert_eq!(r.trivial, None);
    }

    /// One item, two tradeskills, no answer — better than a coin toss.
    #[test]
    fn a_product_two_skills_disagree_on_is_not_attributed() {
        let b = RecipeBook::parse(
            r#"{"recipes":[
                 {"product":"Ambiguous Thing","skill":"Alchemy"},
                 {"product":"Ambiguous Thing","skill":"Baking"}]}"#,
        )
        .unwrap();
        assert_eq!(b.skill_for("Ambiguous Thing"), None);
        assert_eq!(b.recipes_for("Ambiguous Thing").count(), 2);
    }

    #[test]
    fn components_default_to_one_and_not_vendor_sold() {
        let b = RecipeBook::parse(
            r#"{"recipes":[{"product":"X","skill":"Baking",
                 "components":[{"item":"Flour"},{"item":"Egg","qty":4,"vendor":true}]}]}"#,
        )
        .unwrap();
        let c = b
            .recipes_for("X")
            .next()
            .unwrap()
            .components
            .as_ref()
            .unwrap();
        assert_eq!((c[0].qty, c[0].vendor), (1, false));
        assert_eq!((c[1].qty, c[1].vendor), (4, true));
    }

    /// A book read through Serde rather than `parse` is the same book: it
    /// used to come back with no index, so `skill_for` and `products` knew
    /// nothing, and tools kept their case.
    #[test]
    fn a_book_read_through_serde_answers_like_a_parsed_one() {
        let json = r#"{"tools":["Smithing Chisel"],"recipes":[
            {"product":"Water Flask","skill":"Brewing"}]}"#;
        let parsed = RecipeBook::parse(json).unwrap();
        let plain: RecipeBook = serde_json::from_str(json).unwrap();
        let again: RecipeBook =
            serde_json::from_str(&serde_json::to_string(&parsed).unwrap()).unwrap();
        for b in [&parsed, &plain, &again] {
            assert_eq!(b.skill_for("water flask"), Some("Brewing"));
            assert_eq!(
                b.products().collect::<Vec<_>>(),
                [("water flask", "Brewing")]
            );
            assert!(b.is_tool("Smithing Chisel"));
            assert_eq!(b.tools, ["smithing chisel"]);
        }
    }

    /// Changed in place, a book answers for the change once reindexed.
    #[test]
    fn a_book_changed_in_place_is_reindexed() {
        let mut b = RecipeBook::parse(r#"{"recipes":[{"product":"X","skill":"Baking"}]}"#).unwrap();
        b.recipes[0].skill = "Brewing".into();
        b.recipes.push(Recipe {
            product: "Y".into(),
            skill: "Pottery".into(),
            game: Game::EverQuest,
            yields: None,
            trivial: None,
            containers: Vec::new(),
            components: None,
            notes: Vec::new(),
        });
        b.tools.push("Spit".into());
        b.reindex();
        assert_eq!(b.skill_for("x"), Some("Brewing"));
        assert_eq!(b.skill_for("y"), Some("Pottery"));
        assert!(b.is_tool("spit"));
    }

    /// A product one game makes in Baking and the other in Brewing: each
    /// game's book attributes its own, where one book for both left it
    /// unattributed everywhere, and a product only one game has is not
    /// attributed in the other.
    #[test]
    fn recipes_are_scoped_to_their_game() {
        let b = RecipeBook::parse(
            r#"{"recipes":[
                 {"product":"Spiced Bread","skill":"Baking","game":"everquest"},
                 {"product":"Spiced Bread","skill":"Brewing","game":"everquest-legends"},
                 {"product":"Clay Jar","skill":"Pottery","game":"everquest-legends"}]}"#,
        )
        .unwrap();
        assert_eq!(b.skill_for("Spiced Bread"), None, "both games together");
        let eq = b.for_game(Game::EverQuest);
        assert_eq!(eq.skill_for("Spiced Bread"), Some("Baking"));
        assert_eq!(eq.skill_for("Clay Jar"), None);
        assert_eq!(eq.recipes_for("Clay Jar").count(), 0);
        let legends = b.for_game(Game::EverQuestLegends);
        assert_eq!(legends.skill_for("Spiced Bread"), Some("Brewing"));
        assert_eq!(legends.skill_for("Clay Jar"), Some("Pottery"));
        assert_eq!(b.for_game(Game::Unknown).recipes.len(), 3);
    }

    /// Two books listing one recipe (a local collector's and a site's)
    /// give one recipe, not two the costing cannot choose between. A real
    /// alternative, and the same formula in the other game, stay apart.
    #[test]
    fn the_same_formula_from_two_books_is_kept_once() {
        let local = RecipeBook::parse(
            r#"{"recipes":[{"product":"Spiced Bread","skill":"Baking","game":"everquest",
                 "components":[{"item":"Flour","qty":1},{"item":"Spice","qty":2}]}]}"#,
        )
        .unwrap();
        let site = RecipeBook::parse(
            r#"{"recipes":[
                 {"product":"spiced bread","skill":"baking","game":"everquest","trivial":54,
                  "containers":["Oven"],
                  "components":[{"item":"spice","qty":2},{"item":"flour","qty":1}]},
                 {"product":"Spiced Bread","skill":"Baking","game":"everquest",
                  "components":[{"item":"Flour","qty":1},{"item":"Pepper","qty":1}]},
                 {"product":"Spiced Bread","skill":"Baking","game":"everquest-legends",
                  "components":[{"item":"Flour","qty":1},{"item":"Spice","qty":2}]}]}"#,
        )
        .unwrap();
        let mut b = RecipeBook::default();
        b.merge(local);
        b.merge(site);
        assert_eq!(b.recipes.len(), 3);
        let eq = b.for_game(Game::EverQuest);
        let held: Vec<&Recipe> = eq.recipes_for("Spiced Bread").collect();
        assert_eq!(
            held.len(),
            2,
            "the shared formula once, and the alternative"
        );
        assert_eq!(held[0].trivial, Some(54), "filled in from the second book");
        assert_eq!(held[0].containers, ["Oven"]);
        assert_eq!(b.for_game(Game::EverQuestLegends).recipes.len(), 1);
    }
}
