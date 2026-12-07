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

    /// Where declarations are stored between runs.
    pub(super) fn marks_path(&self) -> Option<std::path::PathBuf> {
        // Hand-made state, not derived: this is a correction nothing can
        // regenerate, so it goes to the config directory rather than beside
        // the rebuildable database. See [`Engine::with_settings_dir`].
        self.settings_file("buff-marks.json")
    }

    pub(super) fn load_marks(&mut self) {
        let Some(path) = self.marks_path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(map) = serde_json::from_str::<std::collections::BTreeMap<String, BuffMark>>(&text)
        else {
            eprintln!("[norrlogd] buff-marks.json is unreadable; ignoring it");
            return;
        };
        for (name, mark) in map {
            self.resolver.set_mark(&name, Some(mark));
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
        let Some(text) = self
            .settings_file("actor-classes.json")
            .and_then(|p| std::fs::read_to_string(p).ok())
        else {
            return;
        };
        match serde_json::from_str::<std::collections::BTreeMap<String, String>>(&text) {
            Ok(map) => self.actor_classes = classes_by_name(map),
            Err(_) => eprintln!("[norrlogd] actor-classes.json is unreadable; ignoring it"),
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

    pub(super) fn actor_marks_path(&self) -> Option<std::path::PathBuf> {
        // Hand-made, like the buff marks: a correction nothing regenerates.
        self.settings_file("actor-marks.json")
    }

    pub(super) fn load_actor_marks(&mut self) {
        let Some(path) = self.actor_marks_path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        match serde_json::from_str(&text) {
            Ok(map) => self.actor_marks = map,
            Err(_) => eprintln!("[norrlogd] actor-marks.json is unreadable; ignoring it"),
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
