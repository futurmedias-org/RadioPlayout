//! Evenements, liaisons et listes d'actions d'une station.

#[path = "../common/mod.rs"]
mod common;

mod event_service;
mod free_hour_event_host;
mod server_action_host;

use radio_automation::actions::ActionList;

/// Liste d'actions ecrite comme au poste.
fn actions(text: &str) -> ActionList {
    ActionList::parse_text(text, None).unwrap()
}

fn xml(text: &str) -> String {
    actions(text).to_xml().unwrap()
}
