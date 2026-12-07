use super::*;
use crate::event::Event;

fn who(body: &str) -> (u32, String, String, String) {
    match Parser::new("Tharn").parse_body(body) {
        Event::WhoEntry {
            level,
            classes,
            title,
            name,
            ..
        } => (level, classes, title, name),
        other => panic!("{body:?} parsed as {other:?}"),
    }
}

#[test]
fn legends_abbreviations_still_parse() {
    let (l, c, t, n) =
        who("[50 WAR/BRD/SHM] Tharn (Ogre) <Iron Lantern> ZONE: The Plane of Sky (airplane)");
    assert_eq!(
        (l, c.as_str(), t.as_str(), n.as_str()),
        (50, "WAR/BRD/SHM", "", "Tharn")
    );
}

#[test]
fn everquest_writes_the_class_and_a_title_past_fifty() {
    let (l, c, t, _) = who("[30 Beastlord] Tharn (Iksar)  ZONE: The Field of Bone (fieldofbone)");
    assert_eq!((l, c.as_str(), t.as_str()), (30, "Beastlord", ""));
    let (l, c, t, n) = who(
        "[130 Imperator (Warrior)] Orrin (Skeleton) <Iron Lantern> ZONE: Crescent Reach (crescent)",
    );
    assert_eq!(
        (l, c.as_str(), t.as_str(), n.as_str()),
        (130, "Warrior", "Imperator", "Orrin")
    );
    let (_, c, _, _) = who("[60 Shadow Knight LFG] Orrin (Dark Elf)");
    assert_eq!(c, "Shadow Knight", "LFG is not part of the class");
    assert_eq!(
        crate::class::parse_class_list(&c),
        [crate::class::Class::ShadowKnight]
    );
}

/// An NPC "told you" is not a tell: the Tells tab is for players.
#[test]
fn an_npc_told_you_is_chat_not_a_tell() {
    match Parser::new("Tharn").parse_body("a personal banker told you, 'Welcome to my bank!'") {
        Event::Chat {
            channel, message, ..
        } => {
            assert_eq!(
                (channel.as_str(), message.as_str()),
                ("told you", "Welcome to my bank!")
            )
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        Parser::new("Tharn").parse_body("Orrin tells you, 'inc'"),
        Event::Tell { .. }
    ));
}

/// Live EverQuest's logon line went unread, so its logs had no
/// sessions stated and buff timers ran on through every camp.
#[test]
fn both_games_logon_lines_are_logons() {
    for line in ["Welcome to EverQuest Legends!", "Welcome to EverQuest!"] {
        assert!(
            matches!(Parser::new("Tharn").parse_body(line), Event::LoggedOn),
            "{line}"
        );
    }
    assert!(!matches!(
        Parser::new("Tharn").parse_body("Welcome to level 7!"),
        Event::LoggedOn
    ));
}

#[test]
fn the_channel_roster_keeps_names_only() {
    match Parser::new("Tharn")
        .parse_body("Channels: 1=General(399), 2=Shadowknight(26), 3=Antonica(33)")
    {
        Event::ChannelRoster { channels } => {
            assert_eq!(channels, ["General", "Shadowknight", "Antonica"])
        }
        other => panic!("{other:?}"),
    }
}
