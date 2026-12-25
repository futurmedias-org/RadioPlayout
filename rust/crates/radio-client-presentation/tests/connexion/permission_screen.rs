//! Le poste suit les droits du compte : un bouton sans droit se cache ou se desactive avec sa raison, aucun mot de role a l'ecran. La programmation et les piges
//! ont leurs propres tests avec leurs ecrans.

use std::{cell::Cell, rc::Rc};

use radio_client_presentation::view_models::{ItemStatus, PlayoutMode};
use radio_contracts::{AccountAccess, PermissionRuleDto, UserRole, perm};
use radio_ui::model::ToValue;

use super::{
    harness::{DemoPost, PostOptions},
    site::{enabled, press},
};

fn rights(codes: &[&str]) -> AccountAccess {
    let rule = |code: &&str| PermissionRuleDto {
        pattern: (*code).to_owned(),
        ..PermissionRuleDto::default()
    };
    AccountAccess::new(true, false, codes.iter().map(rule).collect())
}

fn post_with(codes: &[&str]) -> DemoPost {
    let post = DemoPost::open(PostOptions {
        access: Some(rights(codes)),
        ..PostOptions::default()
    });
    post.tick(5);
    post
}

#[track_caller]
fn no_role_word(text: &str) {
    let lower = text.to_lowercase();
    for word in ["animateur", "observateur", "programmateur", "rôle", "administrateur"] {
        assert!(!lower.contains(word), "{text}");
    }
}

#[test]
fn without_the_right_to_pilot_transport_is_greyed_with_its_reason_and_the_playlist_stays_editable() {
    let post = post_with(&[perm::ANTENNE_VOIR, perm::ANTENNE_PLAYLIST]);
    let air = post.main();
    assert!(!air.may_pilot.get());
    assert!(!enabled(&air.play_next_command));
    assert!(!enabled(&air.stop_all_command));
    assert!(!air.set_mode_command.can_execute(&PlayoutMode::Assist.to_value()));
    assert!(air.play_next_tool_tip().contains("Piloter"));
    assert!(air.may_edit_playlist.get());
    assert!(!air.may_manage_hours.get());
    // La raison ecrite sous la barre de transport est le droit, pas « passez en ASSIST » : ce compte ne le pourrait pas.
    assert!(air.show_transport_lock_hint());
    let hint = air.transport_lock_hint();
    assert!(hint.contains("Piloter") && !hint.contains("ASSIST"), "{hint}");
    assert!(post.shell.antenne.transport_lock_hint().contains("Piloter"));
    assert!(air.decks.iter().all(|deck| deck.transport_tool_tip().unwrap().contains("Piloter")));
    air.mode.set(PlayoutMode::Assist);
    post.tick(2);
    let commands = |deck: &radio_client_presentation::view_models::DeckViewModel| {
        [&deck.play_command, &deck.stop_command, &deck.fade_command]
            .into_iter()
            .any(enabled)
    };
    assert!(
        !air.decks.iter().any(|deck| commands(deck)),
        "le verrou AUTO n'est pas la seule raison"
    );
    assert!(air.show_transport_lock_hint(), "hors AUTO aussi");
    air.mode.set(PlayoutMode::Auto);
    post.tick(2);
    for text in [
        hint,
        air.play_next_tool_tip(),
        air.stop_tool_tip(),
        air.fade_tool_tip(),
        air.control_label(),
        post.shell.user_label(),
    ] {
        no_role_word(&text);
    }
}

#[test]
fn without_the_right_to_edit_the_playlist_lines_do_not_move_and_hours_say_why() {
    let post = post_with(&[perm::ANTENNE_VOIR, perm::ANTENNE_PILOTER]);
    let air = post.main();
    air.mode.set(PlayoutMode::Assist); // en AUTO, le transport est verrouille pour tout le monde
    assert!(enabled(&air.play_next_command), "il peut piloter");
    let line = air
        .playlist
        .to_vec()
        .into_iter()
        .find(|line| line.status.get() == ItemStatus::Queued)
        .unwrap();
    air.selected_item.set(Some(line.clone()));
    assert!(!enabled(&air.remove_selected_command));
    assert!(!enabled(&air.move_selected_up_command));
    assert!(!air.can_move_item(&line));
    press(&air.clear_pending_command);
    assert!(
        air.last_info.get().contains("Charger ou retirer une heure"),
        "{}",
        air.last_info.get()
    );
}

#[test]
fn rights_changed_during_the_session_reach_the_screens_without_cutting_anything() {
    let post = post_with(&[
        perm::ANTENNE_VOIR,
        perm::ANTENNE_STUDIO,
        perm::CARTWALL_MODIFIER,
        perm::PIGES_VOIR,
        perm::PIGES_TELECHARGER,
    ]);
    let (session, main) = (&post.session, post.main());
    assert!(session.can(perm::ANTENNE_STUDIO));
    assert!(session.can(perm::PIGES_TELECHARGER));
    assert!(main.cartwall.can_prepare.get());
    let on_air = main.current.get();
    let told = Rc::new(Cell::new(0));
    let count = told.clone();
    session.access_changed.subscribe(move |()| count.set(count.get() + 1)).forever();
    session.update_access(rights(&[perm::ANTENNE_VOIR]));
    assert_eq!(told.get(), 1);
    assert!(!session.can(perm::ANTENNE_STUDIO));
    assert!(!session.can(perm::PIGES_TELECHARGER));
    assert!(!main.cartwall.can_prepare.get());
    let said = post
        .toasts
        .items()
        .to_vec()
        .iter()
        .filter(|toast| toast.message.contains("droits de votre compte"))
        .count();
    assert_eq!(said, 1);
    post.tick(5);
    assert_eq!(main.current.get(), on_air, "l'antenne continue");
    session.update_access(rights(&[perm::ANTENNE_VOIR]));
    assert_eq!(told.get(), 1, "rien de changé, personne n'est dérangé");
    assert!(!session.can(&perm::application("wiki")));
}

#[test]
fn the_entry_to_the_administration_follows_the_rights_and_no_label_names_a_role() {
    let limited = post_with(&[perm::ANTENNE_VOIR, perm::PROGRAMMATION_GRILLE]);
    assert!(!limited.session.can_open_admin());
    assert!(!limited.session.user_label().contains('·'));
    no_role_word(&limited.session.user_label());
    let with_accounts = post_with(&[perm::ANTENNE_VOIR, perm::COMPTES_VOIR]);
    assert!(with_accounts.session.can_open_admin());
}

#[test]
fn an_old_role_keeps_exactly_its_screens_on_a_server_older_than_the_contract() {
    // Un serveur 1.20 ne donne pas de regles : le poste se replie sur le role.
    let host = DemoPost::of_role(UserRole::Host).session.clone();
    assert!(host.can(perm::ANTENNE_PILOTER));
    assert!(!host.can(perm::ANTENNE_HEURES));
    assert!(!host.can(perm::PROGRAMMATION_GRILLE));
    let programmer = DemoPost::of_role(UserRole::Programmer).session.clone();
    assert!(programmer.can(perm::PROGRAMMATION_GRILLE));
    assert!(!programmer.can_open_admin());
    let admin = DemoPost::of_role(UserRole::Admin).session.clone();
    assert!(admin.access().is_super_admin);
}
