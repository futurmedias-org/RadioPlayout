//! Choisir plusieurs lignes du LOG et les retirer d'un coup.

use std::{rc::Rc, sync::Arc};

use radio_client_core::log_store::LogStore as _;
use radio_client_presentation::view_models::LogEntryViewModel;
use radio_contracts::log_bulk_removal::{self, TOO_OLD};

use super::{
    rig::{Rig, generate_screens, opening, planned_hour, utc},
    support::{can, done, plus_hours, run_with},
};

type Entry = Rc<LogEntryViewModel>;

fn ids(entries: &[Entry]) -> Vec<i64> {
    entries.iter().map(|entry| entry.id()).collect()
}

/// Pourquoi le serveur garde la ligne, d'une heure planifiee.
fn refusal(entry: &Entry) -> Option<&'static str> {
    log_bulk_removal::line_refusal(&entry.dto, 0, utc(opening()))
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// Lignes de l'heure choisie hors ecran pub.
fn own_lines(rig: &Rig) -> Vec<Entry> {
    rig.hour().lines().into_iter().filter(|line| !line.is_in_screen()).collect()
}

/// Lignes que le serveur retirerait.
fn removable(rig: &Rig, count: usize) -> Vec<Entry> {
    own_lines(rig)
        .into_iter()
        .filter(|line| refusal(line).is_none())
        .take(count)
        .collect()
}

fn marked_rows(rig: &Rig) -> usize {
    rig.line_rows().iter().filter(|row| row.is_marked.get()).count()
}

fn open() -> Rig {
    Rig::at(planned_hour(), |_| ())
}

#[test]
fn ctrl_a_then_delete_removes_the_hour_in_one_call_and_says_which_lines_stay_and_why() {
    let rig = open();
    let log = &rig.log;
    let (hour, lines) = (rig.hour(), rig.hour().lines());
    let label = hour.label.clone();
    let screen = lines
        .iter()
        .find(|line| line.is_in_screen())
        .expect("la demonstration integre des ecrans pub");
    let (go, stay): (Vec<_>, Vec<_>) = lines.iter().cloned().partition(|line| refusal(line).is_none());
    assert!(go.len() > 5);

    assert!(rig.press("Ctrl+A"));
    assert!(log.has_multi_selection());
    assert_eq!(log.marked_count(), lines.len());
    assert_eq!(marked_rows(&rig), lines.len());
    assert_eq!(log.remove_label(), format!("Retirer {} lignes", lines.len()));
    assert_eq!(
        rig.prog.log_page.selected_line_text(),
        format!("{} lignes choisies · {label}", lines.len())
    );
    assert!(!can(&log.replace_selected_command), "les gestes d'une seule ligne sont grises");
    assert!(!can(&log.move_up_command));
    assert!(can(&log.remove_selected_command));

    rig.press("Delete");
    let ask = rig.question();
    assert_eq!(ask.question, format!("Retirer {} lignes de l'heure {label} ?", go.len()));
    let detail = &ask.detail;
    assert!(
        detail.starts_with("Elles quittent le log. Dans l'heure, les lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe"),
        "{detail}"
    );
    for wanted in [
        format!("{label} : « {} »", go[0].label()),
        format!(
            "{} lignes ne seront pas retirées. {} : « {} » ({label})",
            stay.len(),
            capitalized(refusal(&stay[0]).unwrap()),
            stay[0].label()
        ),
        format!(
            "Ligne d'un écran pub (elle se retire avec l'écran ou dans sa liste) : « {} » ({label})",
            screen.label()
        ),
    ] {
        assert!(detail.contains(&wanted), "{wanted}\n{detail}");
    }
    assert_eq!(ask.verb, format!("Retirer {} lignes", go.len()));
    assert_eq!(ask.safe_choice, "Garder les lignes");
    assert!(rig.post.dialogs.current.get().unwrap().is_destructive());
    assert_eq!(rig.demo.calls().bulk_removals, 0, "rien avant la confirmation");
    rig.answer(true);

    let calls = rig.demo.calls();
    assert_eq!(calls.bulk_removals, 1, "une seule demande au serveur");
    assert_eq!(calls.last_bulk_removal, ids(&go), "seules les lignes annoncees partent");
    assert_eq!(ids(&rig.hour().lines()), ids(&stay));
    assert_eq!(rig.status(), format!("{} lignes retirées ({label})", go.len()));
    assert!(!log.has_error.get());
    assert!(!log.has_multi_selection(), "la selection revient a une ligne");
    assert!(!rig.has_question(), "tout ce qui etait annonce est parti");
    assert_eq!(marked_rows(&rig), 0);
}

#[test]
fn shift_arrows_ctrl_click_and_shift_click_build_the_selection_across_two_hours_and_escape_returns_to_one_line() {
    let rig = open();
    let log = &rig.log;
    let (hour, next) = (rig.hour(), rig.next_hour());
    next.is_expanded.set(true);
    rig.rest();
    let lines = own_lines(&rig);
    rig.select(&lines[1]);
    rig.rest();
    rig.press("Shift+Down");
    rig.press("Shift+Down");
    let day = log.day_entries.to_vec();
    let first = day.iter().position(|line| Rc::ptr_eq(line, &lines[1])).unwrap();
    assert_eq!(ids(&log.marked_entries()), ids(&day[first..first + 3]), "trois lignes de suite");
    assert!(Rc::ptr_eq(&rig.selected(), &day[first + 2]));
    rig.press("Shift+Up");
    assert_eq!(ids(&log.marked_entries()), ids(&day[first..first + 2]), "revient vers l'ancre");

    // Ctrl+clic ajoute une ligne plus loin, puis l'enleve.
    let far = lines.last().unwrap();
    log.toggle_mark(far);
    rig.rest();
    let mut with_far = ids(&day[first..first + 2]);
    with_far.push(far.id());
    assert_eq!(ids(&log.marked_entries()), with_far);
    let row = rig.line_rows().into_iter().find(|row| Rc::ptr_eq(&row.entry, far)).unwrap();
    assert!(row.is_marked.get());
    log.toggle_mark(far);
    assert_eq!(ids(&log.marked_entries()), ids(&day[first..first + 2]));

    // Maj+clic dans l'heure suivante : par-dessus le changement d'heure.
    let target = next.lines().into_iter().find(|line| !line.is_in_screen()).unwrap();
    log.extend_to(&target);
    rig.rest();
    let marked = log.marked_entries();
    let of = |line: &Entry| line.hour().unwrap().label.clone();
    assert_eq!(of(&marked[0]), hour.label);
    assert!(Rc::ptr_eq(marked.last().unwrap(), &target));
    let text = rig.prog.log_page.selected_line_text();
    assert!(text.ends_with(&format!(" · {} et {}", hour.label, next.label)), "{text}");
    let ask = rig.ask(&log.remove_selected_command);
    assert!(
        ask.question.ends_with(&format!("des heures {} et {} ?", hour.label, next.label)),
        "{}",
        ask.question
    );
    rig.answer(false);
    assert_eq!(rig.demo.calls().bulk_removals, 0);
    assert!(log.has_multi_selection(), "la selection reste apres « Garder »");

    rig.press("Escape");
    assert!(
        !log.has_multi_selection(),
        "revient a une seule ligne, sans quitter la Programmation"
    );
    assert_eq!(rig.screen_key(), "programmation");
    assert!(can(&log.remove_selected_command));

    // Un clic simple revient aussi a une seule ligne.
    rig.press("Ctrl+A");
    assert!(log.has_multi_selection());
    rig.click(&lines[2]);
    rig.rest();
    assert!(!log.has_multi_selection());
    assert_eq!(rig.selected().id(), lines[2].id());
}

#[test]
fn a_server_older_than_1_32_greys_the_group_with_its_reason_and_one_line_still_goes_as_before() {
    let rig = Rig::at(planned_hour(), |demo| demo.configure(|options| options.bulk_removal = false));
    let log = &rig.log;
    rig.press("Ctrl+A");
    assert!(log.has_multi_selection());
    assert!(!can(&log.remove_selected_command));
    assert_eq!(log.remove_hint(), capitalized(TOO_OLD));
    rig.press("Delete");
    assert!(!rig.has_question());
    assert_eq!(
        rig.demo.calls().bulk_removals,
        0,
        "jamais la route d'un serveur qui ne la connait pas"
    );

    rig.press("Escape");
    let one = rig.selected();
    assert!(!one.is_in_screen());
    let before = rig.hour().lines().len();
    rig.press("Delete");
    rig.answer(true);
    assert_eq!(rig.hour().lines().len(), before - 1, "une ligne seule part par l'ancienne route");
    assert_eq!(rig.status(), format!("Retiré : {}", one.label()));
}

#[test]
fn without_an_answer_the_log_is_reread_and_the_post_never_says_refused() {
    for removed_anyway in [true, false] {
        let rig = open();
        let log = &rig.log;
        let go = removable(&rig, 3);
        rig.select(&go[0]);
        log.toggle_mark(&go[1]);
        log.toggle_mark(&go[2]);
        rig.demo.configure(|options| options.lose_next_bulk_answer = Some(removed_anyway));
        rig.run_and_answer(&log.remove_selected_command, true);

        assert_eq!(rig.demo.calls().bulk_removals, 1, "le poste ne redemande pas de lui-meme");
        assert!(!rig.status().to_lowercase().contains("refus"), "{}", rig.status());
        let shown = ids(&log.day_entries.to_vec());
        let gone = go.iter().filter(|line| !shown.contains(&line.id())).count();
        assert_eq!(log.has_error.get(), !removed_anyway);
        if removed_anyway {
            assert_eq!(gone, 3);
            assert_eq!(
                rig.status(),
                "Le serveur n'a pas répondu à temps, mais le log relu le confirme : les 3 lignes sont retirées."
            );
            assert!(!rig.has_question());
        } else {
            assert_eq!(gone, 0);
            assert_eq!(
                rig.status(),
                "Le serveur n'a pas répondu à temps. Les 3 lignes sont toujours dans le log relu : recommencez si elles doivent partir."
            );
            assert_eq!(rig.question().question, "Retrait : pas de réponse du serveur");
        }
    }
}

#[test]
fn lines_the_server_keeps_are_named_with_its_reason() {
    // Le poste croit les lignes a venir ; l'horloge du serveur les dit passees.
    let late = plus_hours(utc(opening()), 72);
    let rig = Rig::at(planned_hour(), |demo| {
        demo.configure(|options| options.bulk_now = Some(Arc::new(move || late)));
    });
    let go = removable(&rig, 2);
    rig.select(&go[0]);
    rig.log.toggle_mark(&go[1]);
    rig.run_and_answer(&rig.log.remove_selected_command, true);
    let label = rig.hour().label.clone();
    assert_eq!(
        rig.status(),
        format!(
            "Aucune ligne retirée. 2 lignes n'ont pas été retirées. Déjà passée : « {} » ({label}), « {} » ({label}).",
            go[0].label(),
            go[1].label()
        )
    );
    assert!(rig.log.has_error.get());
    assert_eq!(rig.question().detail, rig.status(), "la phrase s'ecrit en entier");
}

#[test]
fn a_reread_keeps_the_marked_lines_that_still_exist() {
    let rig = open();
    let log = &rig.log;
    let lines = own_lines(&rig);
    rig.select(&lines[0]);
    for line in &lines[1..4] {
        log.toggle_mark(line);
    }
    assert_eq!(rig.selected().id(), lines[3].id());
    // Un autre poste retire l'une des lignes choisies ; la journee se relit.
    let (demo, gone) = (rig.demo.clone(), lines[1].id());
    done!(demo.remove_entry(1, gone)).unwrap();
    rig.press("F5");

    assert_eq!(ids(&log.marked_entries()), [lines[0].id(), lines[2].id(), lines[3].id()]);
    assert_eq!(rig.selected().id(), lines[3].id(), "la ligne courante reste la meme");
    assert!(log.is_marked(&rig.selected()));
    assert_eq!(marked_rows(&rig), 3);
    assert_eq!(log.remove_label(), "Retirer 3 lignes");
    assert!(can(&log.remove_selected_command));
}

#[test]
fn a_plain_click_on_the_current_line_after_shift_click_returns_to_one_line_and_only_then_it_can_be_dragged() {
    let rig = open();
    let log = &rig.log;
    let lines = own_lines(&rig);
    rig.click(&lines[1]);
    log.extend_to(&lines[4]);
    rig.rest();
    assert!(log.has_multi_selection());
    assert!(Rc::ptr_eq(&rig.selected(), &lines[4]));
    assert!(
        !log.can_drag_entry(Some(&lines[4])),
        "on ne glisse pas une seule des lignes choisies"
    );

    rig.click(&lines[4]);
    rig.rest();
    assert!(!log.has_multi_selection());
    assert_eq!(rig.selected().id(), lines[4].id());
    assert_eq!(marked_rows(&rig), 0);
    assert!(log.can_drag_entry(Some(&rig.selected())));
}

#[test]
fn in_a_screen_list_ctrl_a_and_delete_names_the_spots_and_their_campaigns() {
    let mut hours = Vec::new();
    let rig = Rig::with(Default::default(), |demo| hours = generate_screens(demo));
    let log = &rig.log;
    let list = super::support::find(&log.lists, |list| list.0.id == 1);
    log.selected_list.set(Some(list));
    rig.rest();
    rig.go(hours[0]);
    let spots = rig.hour().lines();
    assert!(spots.len() > 1);

    rig.press("Ctrl+A");
    rig.press("Delete");
    let ask = rig.question();
    let campaign: String = spots[0].source().chars().skip(6).collect();
    let wanted = format!(
        "Écran « {} » : {} spots quittent l'écran, « {} » (campagne « {campaign} »)",
        log.list_name(),
        spots.len(),
        spots[0].label()
    );
    assert!(ask.detail.contains(&wanted), "{wanted}\n{}", ask.detail);
    assert!(
        ask.detail
            .ends_with("Les campagnes gardent leurs réservations : le relevé comptera un passage de moins."),
        "{}",
        ask.detail
    );
    rig.answer(true);
    assert_eq!(rig.demo.calls().bulk_removals, 1);
    assert!(rig.hour().lines().is_empty());
}

#[test]
fn a_reread_keeps_a_shift_selection_whose_current_line_is_not_the_first_of_the_hour() {
    let rig = open();
    let log = &rig.log;
    let lines = own_lines(&rig);
    rig.click(&lines[1]);
    run_with(&log.extend_selection_command, 1);
    run_with(&log.extend_selection_command, 1);
    let day = log.day_entries.to_vec();
    let first = day.iter().position(|line| line.id() == lines[1].id()).unwrap();
    let expected = ids(&day[first..first + 3]);
    assert_eq!(ids(&log.marked_entries()), expected);
    let current = rig.selected().id();

    rig.press("F5");
    assert_eq!(ids(&log.marked_entries()), expected, "la relecture garde la selection");
    assert_eq!(rig.selected().id(), current, "et la ligne courante");
    assert_eq!(marked_rows(&rig), 3);
    // Encore Maj+↓ : la plage repart de la meme ancre.
    rig.press("Shift+Down");
    assert_eq!(log.marked_entries().len(), 4);
}
