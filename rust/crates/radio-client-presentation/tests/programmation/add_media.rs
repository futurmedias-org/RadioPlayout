//! Composer une heure depuis la mediatheque : « Ajouter des éléments » et titres glisses (port de LogAddMediaTests, sans la vue).

use std::{rc::Rc, time::Duration};

use radio_client_presentation::{
    programming::{LogAddPickerViewModel, LogRow},
    services::wording,
    shortcuts::{ShortcutScope, shortcut_catalog},
    view_models::{LogEntryViewModel, LogHourViewModel, time_text},
};
use radio_contracts::{ItemKind, MediaItemDto, MediaQueryDto};
use radio_ui::{model::ToValue as _, value::Value};

use super::{
    rig::{Rig, this_hour},
    support::{done, find, plus_hours},
};
use crate::harness::{settle, wait_until};

impl Rig {
    /// Inser ouvre la fenetre, et le clavier va a sa recherche.
    fn open_with_insert(&self) -> Rc<LogAddPickerViewModel> {
        assert!(self.press("Insert"));
        let picker = self.prog.log_page.add_picker.get().expect("Inser ouvre « Ajouter des éléments »");
        picker.search_delay.set(Duration::ZERO);
        self.prog.log_page.focus_in_picker.set(true);
        self.found(&picker);
        wait_until("les categories", || picker.has_categories());
        picker
    }

    fn found(&self, picker: &LogAddPickerViewModel) {
        wait_until("la fin de la recherche", || !picker.is_searching.get());
        settle();
    }

    /// Une touche dans la recherche de la fenetre.
    fn picker_key(&self, gesture: &str) {
        assert!(self.type_key(gesture, true), "{gesture}");
        let picker = self.prog.log_page.add_picker.get();
        if let Some(picker) = picker {
            wait_until("la fin de l'insertion", || !picker.is_placing.get());
        }
        self.rest();
    }

    fn titles(&self, take: usize) -> Vec<MediaItemDto> {
        let media = self.post.shell.session.media.clone();
        let query = MediaQueryDto {
            kind: Some(ItemKind::Music),
            take: take as i32 + 5,
            ..MediaQueryDto::default()
        };
        let page = done!(media.page(&query)).unwrap();
        page.items.into_iter().filter(|item| !item.is_missing).take(take).collect()
    }

    fn row(&self, entry: &Rc<LogEntryViewModel>) -> LogRow {
        LogRow::Line(find_row(self, entry))
    }

    fn drop(&self, ids: &[i64], on: &Rc<LogEntryViewModel>, after: bool) {
        let (page, row, ids) = (self.prog.log_page.clone(), self.row(on), ids.to_vec());
        done!(page.drop_media(&ids, Some(&row), after));
        self.rest();
    }

    fn count(&self) -> usize {
        self.log.entries.len()
    }

    fn line_at(&self, position: i32) -> Rc<LogEntryViewModel> {
        find(&self.log.entries, |line| line.position() == position)
    }

    /// Les titres des `count` lignes qui suivent.
    fn after(&self, position: i32, count: usize) -> Vec<String> {
        (1..=count as i32)
            .map(|step| self.line_at(position + step).title().to_owned())
            .collect()
    }

    fn day_count(&self) -> usize {
        self.log.day_entries.len()
    }

    /// Une heure voisine depliee sans la choisir ; sa premiere ligne hors ecran.
    fn unfold(&self, hour: &Rc<LogHourViewModel>) -> Rc<LogEntryViewModel> {
        hour.is_expanded.set(true);
        self.rest();
        hour.lines().into_iter().find(|line| !line.is_in_screen()).unwrap()
    }
}

fn find_row(rig: &Rig, entry: &Rc<LogEntryViewModel>) -> Rc<radio_client_presentation::programming::LogLineRow> {
    let rows = rig.line_rows();
    rows.into_iter().find(|row| row.entry.id() == entry.id()).expect("ligne repliee")
}

#[test]
fn insert_opens_the_window_down_then_enter_inserts_after_the_selected_line_and_the_window_stays_to_compose() {
    let rig = Rig::new();
    let (log, page) = (&rig.log, &rig.prog.log_page);
    let line = rig.music()[0].clone();
    rig.select(&line);
    let (count, at) = (rig.count(), line.position());

    let picker = rig.open_with_insert();
    let hour = rig.hour().label.clone();
    assert_eq!(
        picker.where_text(),
        format!("Heure {hour} · après {}", time_text::item_quoted(line.artist(), line.title()))
    );
    assert!(picker.results.len() > 2);

    rig.picker_key("Down");
    let chosen = picker.selected.get().unwrap();
    assert!(Rc::ptr_eq(&chosen, &picker.results.get(1).unwrap()));

    rig.picker_key("Enter");
    assert_eq!(rig.count(), count + 1);
    let inserted = rig.line_at(at + 1);
    assert!(chosen.headline.contains(inserted.title()), "juste apres la ligne choisie");
    assert!(Rc::ptr_eq(&page.add_picker.get().unwrap(), &picker), "la fenetre reste ouverte");
    assert_eq!(rig.selected().id(), inserted.id(), "la suivante se pose apres elle");
    assert!(picker.where_text().contains(inserted.title()));
    let status = picker.status.get();
    assert!(status.contains("ajouté à l'heure") && status.contains(line.title()), "{status}");

    // Encore Entrée : l'ordre de composition est garde.
    rig.picker_key("Down");
    let second = picker.selected.get().unwrap();
    rig.picker_key("Enter");
    assert_eq!(rig.count(), count + 2);
    assert!(second.headline.contains(rig.line_at(at + 2).title()));

    // Maj+Entrée : en fin d'heure.
    rig.picker_key("Shift+Enter");
    assert_eq!(rig.count(), count + 3);
    assert!(second.headline.contains(log.entries.to_vec().last().unwrap().title()));

    // Échap ferme ; le clavier revient a la liste du jour.
    let returned = Rc::new(std::cell::Cell::new(0));
    let seen = returned.clone();
    let _keep = page.focus_day_list_requested.subscribe(move |()| seen.set(seen.get() + 1));
    rig.picker_key("Escape");
    assert!(page.add_picker.get().is_none() && !page.focus_in_picker.get());
    assert_eq!(returned.get(), 1);
}

#[test]
fn kind_chips_and_the_category_tree_filter_the_search_and_the_button_opens_the_window() {
    let rig = Rig::new();
    let page = &rig.prog.log_page;
    rig.select(&rig.music()[0]);
    assert!(page.open_add_picker_command.execute(&Value::Null));
    let picker = page.add_picker.get().unwrap();
    picker.search_delay.set(Duration::ZERO);
    rig.found(&picker);
    wait_until("les categories", || picker.has_categories());

    let jingles = wording::kind_plural(ItemKind::Jingle);
    let chip = picker.kind_chips.iter().find(|chip| chip.label == jingles).unwrap().clone();
    picker.set_kind_command.execute(&chip.to_value());
    rig.found(&picker);
    let selected: Vec<_> = picker
        .kind_chips
        .iter()
        .filter(|chip| chip.is_selected.get())
        .map(|chip| chip.kind)
        .collect();
    assert_eq!(selected, [Some(ItemKind::Jingle)]);
    let results = picker.results.to_vec();
    assert!(!results.is_empty() && results.iter().all(|row| row.kind_label == wording::kind_name(ItemKind::Jingle)));

    // L'arbre limite la recherche a la categorie prise.
    picker.set_kind_command.execute(&picker.kind_chips[0].to_value());
    rig.found(&picker);
    assert_eq!(picker.category_text(), LogAddPickerViewModel::ALL_MEDIA);
    let media = rig.post.shell.session.media.clone();
    let categories = done!(media.categories()).unwrap();
    let tree = done!(media.tree()).unwrap();
    let counted = |id| tree.nodes.iter().any(|node| node.category_id == Some(id) && node.count > 0);
    let music = categories
        .iter()
        .filter(|category| category.kind == ItemKind::Music && counted(category.id));
    let category = music.min_by_key(|category| category.name.chars().count()).unwrap();
    let tree = &picker.category_picker;
    tree.open_command.execute(&Value::Null);
    assert!(tree.is_open.get());
    tree.search.set(category.name.clone());
    rig.rest();
    if tree.selected.get().is_none() {
        tree.move_selection(1);
    }
    assert!(tree.accept());
    rig.found(&picker);
    assert!(!tree.is_open.get());
    assert_eq!(picker.category.get().unwrap().id, category.id);
    assert!(picker.category_text().contains(&category.code));
    let query = MediaQueryDto {
        category_id: Some(category.id),
        take: LogAddPickerViewModel::PAGE_SIZE,
        ..MediaQueryDto::default()
    };
    let expected = done!(media.page(&query)).unwrap().items;
    let expected: Vec<_> = expected.iter().filter(|item| !item.is_missing).map(|item| item.id).collect();
    assert_eq!(picker.results.to_vec().iter().map(|row| row.id).collect::<Vec<_>>(), expected);
    picker.clear_category_command.execute(&Value::Null);
    rig.found(&picker);
    assert_eq!(picker.category_text(), LogAddPickerViewModel::ALL_MEDIA);
}

#[test]
fn a_line_of_a_screen_inserts_after_the_whole_screen_and_a_closed_hour_says_why() {
    let rig = Rig::new();
    let screen = rig.first_screen();
    let lines = rig.log.entries.to_vec();
    let of_screen = lines
        .iter()
        .filter(|line| line.dto.screen_list_id == screen.first.dto.screen_list_id);
    let last = of_screen.map(|line| line.position()).max().unwrap();
    rig.select(&screen.first);
    let count = rig.count();
    let picker = rig.open_with_insert();
    let text = format!("après l'écran « {}", screen.first.screen_name().unwrap());
    assert!(picker.where_text().contains(&text), "{}", picker.where_text());
    rig.picker_key("Enter");
    assert_eq!(rig.count(), count + 1);
    assert!(!rig.line_at(last + 1).is_in_screen(), "l'ecran n'est pas coupe");

    // Une heure passee : la fenetre le dit, et Entrée n'insere rien.
    assert!(rig.press("Alt+Up"));
    assert_eq!(rig.hour().hour_start_utc, plus_hours(this_hour(), -1));
    assert!(picker.is_where_refused() && picker.where_text().contains("passée"));
    let before = rig.count();
    rig.picker_key("Enter");
    assert_eq!(rig.count(), before);
    assert!(picker.is_refused.get());
    assert_eq!(
        picker.status.get(),
        format!("Insertion refusée : heure {} passée", rig.hour().label)
    );
}

#[test]
fn several_titles_dropped_on_a_line_enter_after_it_in_their_order() {
    let rig = Rig::new();
    let line = rig.music()[1].clone();
    rig.select(&line);
    let titles = rig.titles(3);
    let (count, at) = (rig.count(), line.position());

    let ids: Vec<_> = titles.iter().map(|title| title.id).collect();
    rig.drop(&ids, &line, true);
    assert_eq!(rig.count(), count + 3);
    assert_eq!(rig.after(at, 3), titles.iter().map(|title| title.title.clone()).collect::<Vec<_>>());
    let start = format!("3 éléments ajoutés à l'heure {}, après", rig.hour().label);
    assert!(rig.status().starts_with(&start), "{}", rig.status());

    // Moitie haute d'une ligne : avant elle.
    let target = rig.music()[0].clone();
    let at = target.position();
    rig.drop(&ids[..1], &target, false);
    assert_eq!(rig.count(), count + 4);
    assert_eq!(rig.line_at(at).title(), titles[0].title);
}

#[test]
fn a_title_dropped_inside_an_ad_screen_goes_to_its_edge() {
    let rig = Rig::new();
    let first = rig.first_screen().first.clone();
    let of_screen = |line: &Rc<LogEntryViewModel>| line.dto.screen_list_id == first.dto.screen_list_id;
    let screen: Vec<_> = rig.log.entries.to_vec().into_iter().filter(of_screen).collect();
    assert!(screen.len() >= 2);
    rig.select(&screen[0]);
    let title = rig.titles(1).remove(0);
    let (count, at) = (rig.count(), screen[0].position());

    rig.drop(&[title.id], &screen[1], false);
    assert_eq!(rig.count(), count + 1);
    let inserted = rig.line_at(at);
    assert!(inserted.title() == title.title && !inserted.is_in_screen());
    let places: Vec<_> = rig
        .log
        .entries
        .to_vec()
        .iter()
        .filter(|line| of_screen(line))
        .map(|line| line.position())
        .collect();
    let expected: Vec<_> = (at + 1..=at + screen.len() as i32).collect();
    assert_eq!(places, expected, "l'ecran reste d'un seul tenant");
    let why = format!("placé avant l'écran « {} », pour ne pas le couper", first.screen_name().unwrap());
    assert!(rig.status().contains(&why), "{}", rig.status());
}

#[test]
fn a_refused_drop_says_why_on_the_line_and_in_the_status_line() {
    let rig = Rig::new();
    let page = &rig.prog.log_page;
    let current = rig.hour();
    let title = rig.titles(1).remove(0);

    // Autre heure : la suivante, depliee sans y avoir clique.
    let next = rig.next_hour();
    let line = rig.unfold(&next);
    assert!(Rc::ptr_eq(&rig.hour(), &current));
    let day = rig.day_count();
    let refusal = format!("autre heure : cliquez d'abord dans l'heure {}", next.label);
    assert_eq!(page.drop_refusal(Some(&rig.row(&line)), true), Some(refusal.clone()));
    rig.drop(&[title.id], &line, true);
    assert_eq!(rig.status(), format!("Dépôt refusé : {refusal}"));
    assert!(rig.log.has_error.get());
    assert_eq!(rig.day_count(), day, "rien n'entre");

    // Heure passee.
    let previous = rig.hour_at(plus_hours(current.hour_start_utc, -1));
    let line = rig.unfold(&previous);
    rig.drop(&[title.id], &line, true);
    assert_eq!(rig.status(), format!("Dépôt refusé : heure {} passée", previous.label));
    assert_eq!(rig.day_count(), day);

    // Hors d'une ligne.
    assert_eq!(
        page.drop_refusal(None, false).unwrap(),
        "posez les titres sur une ligne d'une heure"
    );
}

#[test]
fn a_loaded_hour_refuses_the_drop_and_says_it_changes_on_air() {
    let next = plus_hours(this_hour(), 1);
    // Serveur de moins de 1.35 : une heure chargee reste en lecture seule.
    let rig = Rig::at(next, |demo| {
        demo.configure(|options| options.edits_loaded = false);
        demo.mark_loaded(next);
    });
    let hour = rig.hour();
    assert!(hour.is_loaded());
    let title = rig.titles(1).remove(0);
    let day = rig.day_count();
    let line = hour.lines().into_iter().find(|line| !line.is_in_screen()).unwrap();
    rig.drop(&[title.id], &line, true);
    let expected = format!(
        "Dépôt refusé : heure {} chargée dans la playlist : elle se modifie à l'antenne",
        hour.label
    );
    assert_eq!(rig.status(), expected);
    assert_eq!(rig.day_count(), day);
}

#[test]
fn titles_chosen_in_the_window_are_dragged_together_in_list_order_to_the_hour() {
    let rig = Rig::new();
    let line = rig.music()[0].clone();
    rig.select(&line);
    let (count, at) = (rig.count(), line.position());
    let picker = rig.open_with_insert();
    let rows = picker.results.to_vec();
    picker.set_selected_rows(&[rows[3].clone(), rows[0].clone(), rows[2].clone()]);
    assert!(picker.selection_text().starts_with("3 choisis"), "{}", picker.selection_text());

    let ids = |rows: &[Rc<_>]| {
        rows.iter()
            .map(|row: &Rc<radio_client_presentation::antenne::CartPickRow>| row.id)
            .collect::<Vec<_>>()
    };
    let expected = [rows[0].id, rows[2].id, rows[3].id];
    let dragged = ids(&picker.rows_to_drag(&rows[2]));
    assert_eq!(dragged, expected, "toute la selection, dans l'ordre de la liste");
    assert_eq!(
        ids(&picker.rows_to_drag(&rows[1])),
        [rows[1].id],
        "une ligne hors de la selection part seule"
    );

    rig.drop(&dragged, &line, true);
    assert_eq!(rig.count(), count + 3);
    let inserted: Vec<_> = (1..=3).map(|step| rig.line_at(at + step).dto.media_item_id).collect();
    assert_eq!(inserted, expected.map(Some));
}

#[test]
fn the_media_side_panel_is_a_drag_source_too() {
    let rig = Rig::new();
    let line = rig.music()[0].clone();
    rig.select(&line);
    assert!(rig.press("Ctrl+M"));
    let media = rig.prog.log_page.media.clone().unwrap();
    wait_until("la mediatheque du volet", || media.items.len() > 2);
    rig.rest();
    let rows: Vec<_> = media
        .items
        .to_vec()
        .into_iter()
        .filter(|row| !row.is_missing() && !row.is_disabled())
        .take(2)
        .collect();
    media.set_selected_rows(&[rows[1].clone(), rows[0].clone()]);
    let ids: Vec<_> = media.selected_rows().iter().map(|row| row.id()).collect();
    assert_eq!(ids, [rows[0].id(), rows[1].id()], "dans l'ordre de la liste");

    let (count, at) = (rig.count(), line.position());
    rig.drop(&ids, &line, true);
    assert_eq!(rig.count(), count + 2);
    let inserted: Vec<_> = (1..=2).filter_map(|step| rig.line_at(at + step).dto.media_item_id).collect();
    assert_eq!(inserted, ids);
}

#[test]
fn insert_is_in_the_keys_of_the_log() {
    let uses = shortcut_catalog::uses_in(ShortcutScope::Log);
    assert!(
        uses.iter()
            .any(|key| key.gesture == "Insert" && key.action.starts_with("Ajouter des éléments"))
    );
}
