//! Gardes de l'edition en direct sur l'Antenne : la ligne qui part porte « PART » et ses gestes sont grises avec leur raison ; une ligne a heure fixe ne se
//! deplace pas et le dit ; un depot refuse s'ecrit sur la ligne visee et dans le bandeau. Relie a un controleur qui note, comme face au serveur.

use std::rc::Rc;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::playlist_edit_rules::PlaylistEdit;
use radio_client_presentation::{
    shell::Severity,
    view_models::{ItemStatus, ItemTiming, ItemType, PlaylistItemViewModel, PlayoutMode},
};

use super::{
    harness::{DemoPost, seconds, wait_until},
    support::{Line, RecordingAir, can, first_queued, index, line, press, toasts},
};

/// Poste relie, en AUTO, l'element a l'antenne a `remaining` de l'enchainement.
fn linked(remaining: TimeSpan) -> (DemoPost, Rc<RecordingAir>) {
    let post = DemoPost::new();
    let main = post.main();
    assert_eq!(main.mode.get(), PlayoutMode::Auto, "la demonstration tourne en AUTO");
    let air = Rc::new(RecordingAir::default());
    main.set_air(Some(air.clone()));
    assert!(main.current.get().is_some());
    main.remaining.set(remaining);
    post.tick(26); // une seconde : les gardes sont recalculees
    (post, air)
}

fn sent(air: &RecordingAir, order: &str) -> bool {
    air.calls().iter().any(|call| call.starts_with(order))
}

fn said(post: &DemoPost, words: &[&str]) -> bool {
    toasts(post).iter().any(|message| words.iter().all(|word| message.contains(word)))
}

fn hard(post: &DemoPost) -> Line {
    line(&post.main(), |p| p.is_queued() && p.timing.get() == ItemTiming::Hard)
}

/// Une ligne ordinaire a partir de cet index : ni heure fixe, ni ecran.
fn ordinary(post: &DemoPost, from: usize) -> Line {
    let lines = post.main().playlist.to_vec();
    let mut after = lines.into_iter().skip(from);
    after
        .find(|p| p.is_queued() && p.timing.get() == ItemTiming::Normal && !p.is_in_screen())
        .unwrap()
}

#[test]
fn the_line_leaving_in_less_than_20_s_says_part_and_its_greyed_gestures_say_why() {
    let (post, air) = linked(seconds(10));
    let main = post.main();
    let next = first_queued(&main);
    assert_eq!(next.air_state_label.get(), Some("PART"), "la ligne part dans 10 s");
    assert!(next.air_state_tip.get().unwrap().contains("moins de 20 secondes"));

    main.selected_item.set(Some(next.clone()));
    post.tick(2);
    assert!(!can(&main.remove_selected_command), "une ligne qui part ne se retire plus");
    assert!(!can(&main.move_selected_down_command));
    let tip = main.remove_tool_tip();
    assert!(
        tip.contains(&next.title) && tip.contains("moins de 20 secondes") && tip.contains("retiré"),
        "{tip}"
    );

    // Suppr : rien ne part, la raison s'ecrit dans le bandeau.
    press(&post, "Delete");
    post.tick(3);
    assert!(post.dialogs.current.get().is_none(), "aucune confirmation : le geste est refuse");
    assert!(!sent(&air, "Remove"));
    assert!(said(&post, &[&next.title, "ne peut plus être retiré"]), "{:?}", toasts(&post));
    assert_eq!(post.toasts.items.to_vec().last().unwrap().severity, Severity::Warning);
}

#[test]
fn with_time_left_the_armed_line_says_pret_and_can_still_be_removed() {
    let (post, _) = linked(seconds(120));
    let main = post.main();
    let next = first_queued(&main);
    assert!(
        main.decks.iter().any(|d| d.is_ready() && d.item.get().as_ref() == Some(&next)),
        "le suivant est charge sur un deck"
    );
    assert_eq!(
        next.air_state_label.get(),
        Some("SUIVANT"),
        "en telecommande, le poste ne sait pas ce que le serveur a vraiment charge"
    );
    main.set_holds_air_probe(Some(Rc::new(|| true))); // studio local : les decks sont ceux du moteur du poste
    post.tick(26);
    assert_eq!(next.air_state_label.get(), Some("PRÊT"));
    main.selected_item.set(Some(next));
    post.tick(2);
    assert!(can(&main.remove_selected_command));
    assert!(main.remove_tool_tip().starts_with("Retirer la ligne"));
}

#[test]
fn a_hard_time_line_does_not_move_and_says_why_on_ctrl_up() {
    let (post, air) = linked(seconds(120));
    let main = post.main();
    let hard = hard(&post);
    main.selected_item.set(Some(hard.clone()));
    post.tick(2);
    assert!(!can(&main.move_selected_up_command));
    assert!(!main.can_move_item(&hard), "la ligne ne part pas a la souris non plus");
    assert!(main.move_tool_tip().contains("heure fixe"));
    assert!(can(&main.remove_selected_command), "une heure fixe se retire");
    assert!(
        !can(&main.play_selected_next_command),
        "« jouer ensuite » deplace la ligne : refuse a heure fixe"
    );
    assert!(main.play_selected_next_tool_tip().contains("heure fixe"));

    press(&post, "Ctrl+Up");
    post.tick(3);
    assert!(!sent(&air, "Move"));
    assert!(said(&post, &[&hard.title, "heure fixe"]), "{:?}", toasts(&post));
}

#[test]
fn a_drop_in_front_of_the_leaving_line_is_refused_on_the_target_and_said_on_release() {
    let (post, air) = linked(seconds(10));
    let main = post.main();
    let next = first_queued(&main);
    // Une ligne ordinaire plus bas, qu'on remonte devant la ligne qui part.
    let at = index(&main, &next);
    let mover = ordinary(&post, at + 1);
    assert!(main.can_move_item(&mover));
    let refusal = main.drop_refusal(&mover, at as i32).unwrap();
    assert!(
        refusal.contains(&next.title) && refusal.contains("plus rien ne peut passer avant lui"),
        "{refusal}"
    );
    assert_eq!(
        main.drop_index_for(&mover, at as i32),
        -1,
        "la ligne visee porte l'etiquette « Dépôt refusé »"
    );

    main.say_refusal(&refusal);
    post.tick(3);
    assert!(!sent(&air, "Move"), "le depot est refuse");
    assert!(said(&post, &["plus rien ne peut passer avant lui"]));
}

#[test]
fn a_hard_time_command_has_no_start_and_creates_no_false_refusal() {
    let (post, _) = linked(seconds(120));
    let main = post.main();
    let next = first_queued(&main);
    // Une Commande a heure fixe dans 10 s, juste apres le suivant : elle ne prend jamais l'antenne.
    let zero = TimeSpan::ZERO;
    let command = PlaylistItemViewModel::new(9001, ItemType::Command, "", "Commande de test", zero, zero, zero, "");
    command.timing.set(ItemTiming::Hard);
    command.fixed_at.set(Some(post.now() + TimeDelta::seconds(10)));
    command.air_length.set(zero);
    let at = index(&main, &next) + 1;
    main.playlist.insert(at, command.clone());
    let after = main.playlist.get(at + 1).unwrap();
    post.tick(26);
    assert_eq!(
        command.air_state_label.get(),
        None,
        "une commande n'a pas de depart estime : pas de PART"
    );
    assert_ne!(
        after.air_state_label.get(),
        Some("PART"),
        "la commande ne relance pas l'estimation de la suite a son heure"
    );
    assert_eq!(main.edit_refusal(&command, PlaylistEdit::Remove), None);
    assert_eq!(main.edit_refusal(&after, PlaylistEdit::Remove), None);
    // Une ligne ordinaire plus bas se glisse juste devant la commande : une commande a heure fixe ne fait pas barriere (garde de 45 s).
    let mover = ordinary(&post, at + 1);
    assert_eq!(
        main.drop_refusal(&mover, at as i32),
        None,
        "rien ne fait barriere devant une commande"
    );
    assert_eq!(main.drop_index_for(&mover, at as i32), at as i32);
}

#[test]
fn in_assist_the_post_prejudges_hard_times_only_when_it_knows_they_fire() {
    let (post, air) = linked(seconds(120));
    let main = post.main();
    main.mode.set(PlayoutMode::Assist);
    let hard = hard(&post);
    hard.fixed_at.set(Some(post.now() + TimeDelta::seconds(10)));
    main.selected_item.set(Some(hard.clone()));

    // Relie au serveur : le poste ne sait pas si l'automation tire les heures fixes en ASSIST ; il ne pre-juge rien, le serveur tranche.
    main.set_assist_hard_times_probe(Some(Rc::new(|| None)));
    post.tick(26);
    assert_ne!(hard.air_state_label.get(), Some("PART"));
    assert!(
        can(&main.remove_selected_command),
        "aucun refus annonce sans savoir : la raison du serveur s'affichera"
    );
    assert!(can(&main.play_selected_next_command));

    // Studio local (ou demonstration) dont l'automation tire les heures fixes en ASSIST : l'heure fixe dans 10 s est gardee.
    main.set_assist_hard_times_probe(Some(Rc::new(|| Some(true))));
    post.tick(26);
    assert_eq!(hard.air_state_label.get(), Some("PART"));
    assert!(!can(&main.remove_selected_command));
    assert!(main.remove_tool_tip().contains("moins de 20 secondes"));

    // Automation qui ne les tire pas : rien n'est garde.
    main.set_assist_hard_times_probe(Some(Rc::new(|| Some(false))));
    post.tick(26);
    assert_ne!(hard.air_state_label.get(), Some("PART"));
    assert!(can(&main.remove_selected_command));
    assert!(air.calls().is_empty());
}

#[test]
fn adding_after_the_on_air_line_goes_after_the_leaving_line_and_says_so() {
    let (post, air) = linked(seconds(10));
    let main = post.main();
    let next = first_queued(&main);
    assert_eq!(next.air_state_label.get(), Some("PART"));
    main.selected_item.set(main.current.get());
    post.tick(2);
    press(&post, "Insert");
    post.tick(3);
    let antenne = &post.shell.antenne;
    let picker = antenne.add_picker.get().unwrap();
    wait_until("la recherche", || !picker.media.is_searching.get());
    press(&post, "Enter");
    wait_until("l'insertion", || !antenne.is_add_picker_open());

    let screen = |at: usize| main.playlist.get(at).and_then(|p| p.screen.get());
    let mut expected = index(&main, &next) + 1;
    while screen(expected).is_some() && screen(expected) == screen(expected - 1) {
        expected += 1;
    }
    // Rien ne s'insere devant la ligne qui part : juste apres elle (et apres un ecran qui la suivrait).
    assert_eq!(air.calls(), [format!("InsertAt:{expected}")]);
    assert!(said(&post, &["ajouté", "placé après"]), "{:?}", toasts(&post));
}

#[test]
fn nothing_on_air_in_remote_control_gives_no_false_part() {
    let (post, _) = linked(seconds(10));
    let main = post.main();
    // L'antenne du serveur s'est arretee : des lignes deja jouees, plus rien a l'antenne. Rien n'enchaine, aucune heure fixe n'est tiree.
    main.current.set(None);
    hard(&post).fixed_at.set(Some(post.now() + TimeDelta::seconds(10)));
    post.tick(26);
    let lines = main.playlist.to_vec();
    assert!(lines.iter().any(|p| p.is_played()));
    assert!(
        lines
            .iter()
            .filter(|p| p.is_queued())
            .all(|p| p.air_state_label.get() != Some("PART"))
    );
    main.selected_item.set(Some(first_queued(&main)));
    post.tick(2);
    assert!(can(&main.remove_selected_command));
}

#[test]
fn ctrl_up_that_would_fall_back_in_place_at_the_edge_of_a_started_screen_says_why() {
    let (post, air) = linked(seconds(120));
    let main = post.main();
    // L'ecran a commence (la ligne a l'antenne en fait partie) ; une ligne ordinaire juste apres lui ne peut pas y remonter.
    let next = first_queued(&main);
    let screen = Some("Écran test".to_owned());
    main.current.get().unwrap().screen.set(screen.clone());
    next.screen.set(screen);
    let zero = TimeSpan::ZERO;
    let line = PlaylistItemViewModel::new(9002, ItemType::Music, "Artiste", "Ligne ordinaire", seconds(180), zero, zero, "");
    assert_eq!(line.status.get(), ItemStatus::Queued);
    main.playlist.insert(index(&main, &next) + 1, line.clone());
    main.selected_item.set(Some(line));
    post.tick(26);
    assert!(
        !can(&main.move_selected_up_command),
        "recalee au bord de l'ecran, elle retomberait a sa place"
    );
    press(&post, "Ctrl+Up");
    post.tick(3);
    assert!(!sent(&air, "Move"));
    assert!(said(&post, &["Ligne ordinaire", "ne se coupe pas"]), "{:?}", toasts(&post));
}

#[test]
fn trying_to_drag_a_hard_time_line_says_why() {
    let (post, _) = linked(seconds(120));
    let main = post.main();
    let hard = hard(&post);
    assert!(!main.can_move_item(&hard));
    main.say_refusal(&main.move_refusal(&hard).unwrap());
    post.tick(3);
    assert!(said(&post, &[&hard.title, "heure fixe"]), "{:?}", toasts(&post));
}
