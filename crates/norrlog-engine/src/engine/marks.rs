//! Hand-made marks on buffs and actors, and where they are saved.

use super::*;

impl Engine {
    /// Declare how an effect should be classified, and persist it.
    ///
    /// Held by the daemon rather than the GUI so the overlay — which has no
    /// access to GUI config — classifies identically.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn set_buff_mark(&mut self, name: &str, mark: Option<BuffMark>) -> anyhow::Result<()> {
        self.resolver.set_mark(name, mark);
        let key = name.to_lowercase();
        let saved = self.update_settings(
            "buff-marks.json",
            std::collections::BTreeMap::new,
            |marks: &mut std::collections::BTreeMap<String, BuffMark>| match mark {
                Some(m) => {
                    marks.insert(key, m);
                }
                None => {
                    marks.remove(&key);
                }
            },
        )?;
        // What the file holds now, other engines' edits included.
        if let Some(marks) = saved {
            self.replace_buff_marks(marks);
        }
        Ok(())
    }

    pub fn buff_marks(&self) -> Vec<(String, BuffMark)> {
        self.resolver.marks()
    }

    pub(super) fn load_marks(&mut self) {
        if let Loaded::Read(map) =
            self.load_settings::<std::collections::BTreeMap<String, BuffMark>>("buff-marks.json")
        {
            for (name, mark) in map {
                self.resolver.set_mark(&name, Some(mark));
            }
        }
    }

    // -- Actor marks --------------------------------------------------------

    /// Say what `name` is, and whose: "player", "mercenary" or "pet", with
    /// the owner for the last two. `None` takes the mark back, and the log's
    /// own evidence applies again. Saved at once, and applied to every fight,
    /// past ones included, since the meter reads it when it is built.    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn set_actor_mark(&mut self, name: &str, mark: Option<ActorMark>) -> anyhow::Result<()> {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            return Ok(());
        }
        let edit = |marks: &mut std::collections::BTreeMap<String, ActorMark>| match mark {
            Some(m) => {
                marks.insert(key, m);
            }
            None => {
                marks.remove(&key);
            }
        };
        (edit.clone())(&mut self.actor_marks);
        let saved = self.update_settings("actor-marks.json", Default::default, edit)?;
        if let Some(marks) = saved {
            self.actor_marks = marks;
        }
        Ok(())
    }

    /// Say what class `name` is, or take it back with `None`. Saved at once
    /// and applied to every fight, as the marks are.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn set_actor_class(
        &mut self,
        name: &str,
        class: Option<norrlog_core::class::Class>,
    ) -> anyhow::Result<()> {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            return Ok(());
        }
        match class {
            Some(c) => {
                self.actor_classes.insert(key.clone(), c);
            }
            None => {
                self.actor_classes.remove(&key);
            }
        }
        // Saved by class name; a name this build does not know is kept.
        let saved = self.update_settings(
            "actor-classes.json",
            Default::default,
            |named: &mut std::collections::BTreeMap<String, String>| match class {
                Some(c) => {
                    named.insert(key, c.name().to_string());
                }
                None => {
                    named.remove(&key);
                }
            },
        )?;
        if let Some(named) = saved {
            self.actor_classes = classes_by_name(named);
        }
        Ok(())
    }

    pub(super) fn load_actor_classes(&mut self) {
        if let Loaded::Read(map) = self.load_settings("actor-classes.json") {
            self.actor_classes = classes_by_name(map);
        }
    }

    /// The class to show for a meter row: yours as the log says it, anyone
    /// else's as you marked it.
    pub(super) fn class_of(&self, key: &str, name: &str) -> Option<String> {
        let class = if key == "you" {
            self.active_class()
        } else {
            self.actor_classes.get(&name.to_lowercase()).copied()
        };
        class.map(|c| c.name().to_string())
    }

    pub fn actor_marks(&self) -> Vec<(String, ActorMark)> {
        self.actor_marks
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// What `name` is: the user's mark, else what the log showed.
    pub fn actor_role(&self, name: &str) -> (Option<norrlog_core::roster::Role>, Option<String>) {
        match self.actor_marks.get(&name.to_lowercase()) {
            Some(m) => (Some(m.role), m.owner.clone()),
            None => (self.roster.role(name), None),
        }
    }

    pub(super) fn load_actor_marks(&mut self) {
        if let Loaded::Read(map) = self.load_settings("actor-marks.json") {
            self.actor_marks = map;
        }
    }
}

/// `actor-classes.json` as read: the names this build knows as classes.
fn classes_by_name(
    named: std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, norrlog_core::class::Class> {
    named
        .into_iter()
        .filter_map(|(k, c)| Some((k, norrlog_core::class::parse_class_name(&c)?)))
        .collect()
}
