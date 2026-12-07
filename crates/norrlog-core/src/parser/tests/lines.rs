//! Timestamps and the player named by the log file.

use super::*;

#[test]
fn timestamp_splits_and_converts() {
    let (ts, body) = split_timestamp("[Tue Jul 28 14:54:10 2026] Auto attack is on.").unwrap();
    assert_eq!(body, "Auto attack is on.");
    // 2026-07-28T14:54:10Z
    assert_eq!(ts, 1_785_250_450);
}

#[test]
fn days_from_civil_matches_epoch() {
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(days_from_civil(2000, 3, 1), 11_017);
}

#[test]
fn player_inferred_from_filename() {
    assert_eq!(
        Parser::player_from_filename("/logs/eqlog_Tharn_freeport.txt").as_deref(),
        Some("Tharn")
    );
    assert_eq!(Parser::player_from_filename("notalog.txt"), None);

    // Character and server both, since history is keyed on the pair.
    assert_eq!(
        Parser::identity_from_filename("/logs/eqlog_Tharn_freeport.txt"),
        Some(("Tharn".to_string(), "freeport".to_string()))
    );
    // A server name containing an underscore stays whole.
    assert_eq!(
        Parser::identity_from_filename("eqlog_Alt_test_server.txt"),
        Some(("Alt".to_string(), "test_server".to_string()))
    );
    assert_eq!(Parser::identity_from_filename("eqlog_NoServer.txt"), None);

    // A rotated copy is the same server, not a new one.
    assert_eq!(
        Parser::identity_from_filename("eqlog_Faul_rivervale-260808.txt"),
        Some(("Faul".to_string(), "rivervale".to_string()))
    );
    // Only a dash followed by digits alone is a rotation.
    assert_eq!(
        Parser::server_without_rotation("rivervale-2b"),
        "rivervale-2b"
    );
    assert_eq!(Parser::server_without_rotation("-260808"), "-260808");
    assert_eq!(Parser::server_without_rotation("rivervale-"), "rivervale-");
}
