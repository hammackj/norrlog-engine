//! Hand-made marks on buffs and actors, and where they are saved.

use super::*;

impl Engine {
    /// Declare how an effect should be classified, and persist it.
    ///
    /// Held by the daemon rather than the GUI so the overlay — which has no
    /// access to GUI config — classifies identically.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// stays in effect, and is saved with the next edit of the same file
    /// that saves (see "Saving" on [`Engine::with_settings_dir`]); the file
    /// keeps what it last held until then.
    pub fn set_buff_mark(&mut self, name: &str, mark: Option<BuffMark>) -> anyhow::Result<()> {
        self.resolver.set_mark(name, mark);
        let saved = self.save_edit(
            "buff-marks.json",
            |u| &mut u.buff_marks,
            std::collections::BTreeMap::new,
            name.to_lowercase(),
            mark,
            put,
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
        let marks = match self.load_settings("buff-marks.json") {
            Loaded::Read(map) => map,
            Loaded::Absent | Loaded::Failed => Default::default(),
        };
        self.replace_buff_marks(marks);
    }

    // -- Actor marks --------------------------------------------------------

    /// Say what `name` is, and whose: "player", "mercenary" or "pet", with
    /// the owner for the last two. `None` takes the mark back, and the log's
    /// own evidence applies again. Saved at once, and applied to every fight,
    /// past ones included, since the meter reads it when it is built.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// stays in effect, and is saved with the next edit of the same file
    /// that saves (see "Saving" on [`Engine::with_settings_dir`]); the file
    /// keeps what it last held until then.
    pub fn set_actor_mark(&mut self, name: &str, mark: Option<ActorMark>) -> anyhow::Result<()> {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            return Ok(());
        }
        put(&mut self.actor_marks, &key, mark.clone());
        let saved = self.save_edit(
            "actor-marks.json",
            |u| &mut u.actor_marks,
            Default::default,
            key,
            mark,
            put,
        )?;
        if let Some(marks) = saved {
            self.actor_marks = marks;
        }
        Ok(())
    }

    /// Say what class `name` is, or take it back with `None`. Saved at once
    /// and applied to every fight, as the marks are.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// stays in effect, and is saved with the next edit of the same file
    /// that saves (see "Saving" on [`Engine::with_settings_dir`]); the file
    /// keeps what it last held until then.
    pub fn set_actor_class(
        &mut self,
        name: &str,
        class: Option<norrlog_core::class::Class>,
    ) -> anyhow::Result<()> {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            return Ok(());
        }
        put(&mut self.actor_classes, &key, class);
        // Saved by class name; a name this build does not know is kept.
        let saved = self.save_edit(
            "actor-classes.json",
            |u| &mut u.actor_classes,
            Default::default,
            key,
            class.map(|c| c.name().to_string()),
            put,
        )?;
        if let Some(named) = saved {
            self.actor_classes = classes_by_name(named);
        }
        Ok(())
    }

    pub(super) fn load_actor_classes(&mut self) {
        self.actor_classes = match self.load_settings("actor-classes.json") {
            Loaded::Read(map) => classes_by_name(map),
            Loaded::Absent | Loaded::Failed => Default::default(),
        };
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
        self.actor_marks = match self.load_settings("actor-marks.json") {
            Loaded::Read(map) => map,
            Loaded::Absent | Loaded::Failed => Default::default(),
        };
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

/// Set `key` in `map` to `value`, or remove it for `None`.
pub(super) fn put<V>(map: &mut std::collections::BTreeMap<String, V>, key: &str, value: Option<V>) {
    match value {
        Some(v) => {
            map.insert(key.to_string(), v);
        }
        None => {
            map.remove(key);
        }
    }
}
