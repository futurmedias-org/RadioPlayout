use radio_automation::actions::ActionList;
use radio_automation::actions::PlayoutAction::*;
use radio_automation::*;
use radio_contracts::InsertPosition;

use crate::common::assert_contains;

fn all() -> ActionList {
    let actions = vec![
        InsertMedia {
            media_item_id: Some(12),
            file_path: None,
            position: InsertPosition::Top,
            timing: EntryTiming::Hard,
            offset_seconds: -5,
        },
        InsertMedia {
            media_item_id: None,
            file_path: Some("/srv/audio/jingle.wav".to_owned()),
            position: InsertPosition::End,
            timing: EntryTiming::Normal,
            offset_seconds: 0,
        },
        InsertFromSource {
            category_id: Some(4),
            virtual_folder_id: None,
            count: 2,
            position: InsertPosition::Next,
            timing: EntryTiming::Soft,
            offset_seconds: 0,
        },
        InsertHook {
            count: 2,
            position: InsertPosition::Next,
            timing: EntryTiming::Soft,
            offset_seconds: 30,
        },
        PlayNext,
        Fade { seconds: Some(2.5) },
        Stop { fade: false },
        SkipNext,
        Resume,
        SetMode { mode: PlayoutMode::Assist },
        TriggerCart {
            page: Some("JINGLES".to_owned()),
            index: 3,
        },
        StopCarts { fade: true },
        log("Warning", "Top horaire manqué"),
        RunList {
            name: "Habillage".to_owned(),
        },
    ];
    ActionList::new(Some("Tout"), actions)
}

fn log(level: &str, message: &str) -> actions::PlayoutAction {
    Log {
        level: level.to_owned(),
        message: message.to_owned(),
    }
}

#[test]
fn xml_round_trips_every_action_kind() {
    let list = all();
    let xml = list.to_xml().unwrap();
    assert!(xml.starts_with("<ActionList version=\"1\" name=\"Tout\">"));
    assert!(xml.contains("<InsertMedia mediaItemId=\"12\" position=\"Top\" timing=\"Hard\" offsetSeconds=\"-5\" />"));
    assert!(xml.contains("<Log level=\"Warning\" message=\"Top horaire manqué\" />"));
    let back = ActionList::from_xml(&xml).unwrap();
    assert_eq!(back.name.as_deref(), Some("Tout"));
    assert_eq!(back.actions, list.actions);
}

#[test]
fn text_syntax_parses_aliases_quotes_and_round_trips() {
    let text = "InsertMedia id=12 position=top timing=hard offset=-5; PlayNext ; SetMode mode=Auto\nLog level=Info message=\"Top de l'heure\"; InsertFromSource category=4 count=2";
    let list = ActionList::parse_text(text, None).unwrap();
    assert_eq!(list.actions.len(), 5);
    assert_eq!(list.actions[0], all().actions[0]);
    assert_eq!(list.actions[2], SetMode { mode: PlayoutMode::Auto });
    assert_eq!(list.actions[3], log("Info", "Top de l'heure"));
    let source = InsertFromSource {
        category_id: Some(4),
        virtual_folder_id: None,
        count: 2,
        position: InsertPosition::Next,
        timing: EntryTiming::Normal,
        offset_seconds: 0,
    };
    assert_eq!(list.actions[4], source);
    let text = list.to_text();
    assert!(text.contains("Log level=Info message=\"Top de l'heure\""));
    assert_eq!(ActionList::parse_text(&text, None).unwrap().actions, list.actions);
    let from_xml = ActionList::from_xml(&all().to_xml().unwrap()).unwrap();
    assert!(from_xml.to_text().contains("TriggerCart page=JINGLES index=3"));
}

#[test]
fn invalid_definitions_are_refused_with_the_reason() {
    let xml = |text| ActionList::from_xml(text).unwrap_err().0;
    let text = |text| ActionList::parse_text(text, None).unwrap_err().0;
    let unknown = xml("<ActionList version=\"1\"><Teleport to=\"mars\" /></ActionList>");
    assert_contains(Some(&unknown), "Action inconnue : Teleport");
    assert_contains(Some(&text("InsertMedia position=Next")), "mediaItemId ou filePath");
    assert_contains(Some(&text("SetMode mode=Turbo")), "Turbo");
    assert_contains(Some(&xml("<ActionList version=\"7\" />")), "Version");
    assert_contains(Some(&text("PlayNext now")), "cle=valeur");
    assert!(ActionList::from_xml("<ActionList version=\"1\" />").unwrap().actions.is_empty());
}
