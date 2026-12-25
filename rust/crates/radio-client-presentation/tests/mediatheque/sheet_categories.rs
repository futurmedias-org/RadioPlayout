//! Les categories secondaires dans la fiche : etiquettes, champ d'ajout, cases a cocher. Chaque geste part tout de suite ; la fiche montre l'etat du serveur,
//! et une reponse perdue n'est jamais un refus.

use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use radio_client_core::{Error, Result, media_store::MediaStore};
use radio_client_presentation::{
    services::demo_media_store::DemoMediaStore,
    view_models::{
        KindValue, MediaDetailViewModel,
        media_browser_view_model::SECONDARY_TOO_OLD,
        media_detail_view_model::{SECONDARY_DISABLED, SECONDARY_NO_RIGHT, SecondaryCategoryCheck},
    },
};
use radio_contracts::{
    CategoryCreateRequest, CategoryDto, ItemKind, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, MediaDeleteRequest,
    MediaDetailDto, MediaHistoryDto, MediaMoveRequest, MediaPageDto, MediaQueryDto, MediaTreeDto, MediaUpdateRequest, UserRole,
    media_category_rules,
};

use crate::{
    harness::{settle, wait, wait_until},
    library::Library,
    support::{can, can_with, done, find, run, run_with, sheet as sheet_of},
};

type Sheet = Rc<MediaDetailViewModel>;
type Check = Rc<SecondaryCategoryCheck>;

fn tags(sheet: &Sheet) -> Vec<String> {
    sheet.secondary_tags.to_vec().iter().map(|tag| tag.name.clone()).collect()
}

fn suggestions(sheet: &Sheet) -> Vec<String> {
    sheet
        .category_suggestions
        .to_vec()
        .iter()
        .map(|suggestion| suggestion.name())
        .collect()
}

fn selected(sheet: &Sheet) -> Option<String> {
    sheet.selected_suggestion.get().map(|suggestion| suggestion.name())
}

fn check(sheet: &Sheet, name: &str) -> Check {
    find(&sheet.category_checks, |check| check.name() == name)
}

fn names_where(sheet: &Sheet, wanted: impl Fn(&Check) -> bool) -> Vec<String> {
    let checks = sheet.category_checks.to_vec();
    checks.iter().filter(|check| wanted(check)).map(|check| check.name()).collect()
}

/// Le geste sur la fiche est fini.
fn rest(sheet: &Sheet) {
    settle();
    wait_until("la fin des gestes", || {
        !sheet.is_secondary_busy.get() && !sheet.is_busy.get() && sheet.sending_check().is_none() && !sheet.has_pending_checks()
    });
}

/// Clic ou Espace : la vue bascule la case, puis lance la commande.
fn click(sheet: &Sheet, check: &Check) {
    check.is_checked.set(!check.is_checked.get());
    run_with(&sheet.toggle_category_check_command, Some(check.clone()));
    rest(sheet);
}

fn says(sheet: &Sheet, parts: &[&str], never: &[&str]) {
    let status = sheet.status.get();
    assert!(parts.iter().all(|part| status.contains(part)), "{status}");
    assert!(!never.iter().any(|part| status.contains(part)), "{status}");
}

fn move_elsewhere(l: &Library, id: i64, category_id: i32) {
    let request = MediaMoveRequest {
        ids: vec![id],
        category_id: Some(category_id),
        confirmed: true,
        ..MediaMoveRequest::default()
    };
    let store = l.store.clone();
    wait(async move { store.move_media(&request).await }).unwrap();
}

fn create(l: &Library, code: &str, name: &str) {
    let request = CategoryCreateRequest {
        code: code.to_owned(),
        name: Some(name.to_owned()),
        ..CategoryCreateRequest::default()
    };
    let store = l.store.clone();
    wait(async move { store.create_category(&request).await }).unwrap();
}

/// Le titre et sa fiche, face a un magasin dont les reponses se perdent.
fn lost_answers(l: &Library) -> (Arc<LostAnswerStore>, Sheet) {
    l.select_named("Gold");
    let store = Arc::new(LostAnswerStore {
        inner: l.store.clone(),
        applies: AtomicBool::new(true),
    });
    let sheet = sheet_of(store.clone(), l.first_rows(1)[0].id(), true, None);
    done!(sheet.load());
    (store, sheet)
}

// ------------------------------------------------------------------ les etiquettes

#[test]
fn each_secondary_category_is_a_tag_and_its_cross_removes_it_without_touching_the_primary() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[1, 4]);
    assert_eq!(tags(&sheet), ["Nouveautés", "Club"]);
    assert_eq!(
        sheet.secondary_tags.get(1).unwrap().path,
        "Gold › Club",
        "le chemin distingue deux categories de meme nom"
    );
    assert!(sheet.can_edit_secondary());
    assert!(!sheet.has_secondary_read_only_reason());
    assert!(sheet.summary_text().contains("Gold (+ Nouveautés, Club)"));

    let calls = l.store.secondary_calls();
    assert!(run_with(&sheet.remove_secondary_command, sheet.secondary_tags.get(0)));
    l.rest();
    assert_eq!(l.store.secondary_calls(), calls + 1, "un geste, un appel");
    assert_eq!(l.secondary_of(id), [4]);
    assert_eq!(l.detail(id).unwrap().category_id, Some(3), "la categorie principale ne bouge pas");
    assert_eq!(tags(&sheet), ["Club"]);
    says(&sheet, &["retiré de « Nouveautés »", "reste dans sa catégorie principale"], &[]);
    assert!(!sheet.has_error.get());
    assert!(!sheet.is_dirty(), "le geste est parti au serveur : rien a enregistrer");
    // La liste et l'arbre suivent : « +1 » sur la ligne, plus de titre « aussi » dans Nouveautés.
    assert_eq!(find(&l.browser.items, |row| row.id() == id).secondary_count_text(), "+1");
    assert!(!l.node("Nouveautés").count_text().contains('+'));
}

#[test]
fn the_add_field_proposes_only_the_categories_the_nature_admits_with_the_parent_path_and_enter_adds_the_first() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[1]);
    sheet.is_secondary_field_focused.set(true);
    assert!(sheet.is_suggesting(), "le focus ouvre la liste, meme sans frappe");
    // Un titre de musique range dans Gold, deja dans Nouveautés : ni Gold, ni Nouveautés, ni les jingles, la pub, l'info ou les tapis.
    assert_eq!(suggestions(&sheet), ["Émissions spéciales", "Club", "Récurrents"]);
    assert_eq!(find(&sheet.category_suggestions, |s| s.name() == "Club").parent_text(), "dans Gold");
    assert_eq!(selected(&sheet), None, "sans frappe, rien n'est choisi d'avance");

    sheet.new_secondary_text.set("rec");
    assert_eq!(suggestions(&sheet), ["Récurrents"]);
    assert_eq!(selected(&sheet).as_deref(), Some("Récurrents"));

    let calls = l.store.secondary_calls();
    assert!(l.type_key("Return"));
    rest(&sheet);
    l.rest();
    assert_eq!(l.store.secondary_calls(), calls + 1);
    assert_eq!(l.secondary_of(id), [1, 2]);
    assert_eq!(tags(&sheet), ["Nouveautés", "Récurrents"]);
    assert_eq!(sheet.new_secondary_text.get(), "", "le champ est pret pour la suivante");
    says(&sheet, &["ajouté aussi à « Récurrents »", "garde sa catégorie principale"], &[]);
    assert!(l.lib.is_sheet_open(), "Entrée dans le champ n'a rien d'autre a faire");
    assert_eq!(find(&l.browser.items, |row| row.id() == id).secondary_count_text(), "+2");

    // ↓ parcourt les propositions, Entrée ajoute la choisie ; Échap efface la frappe sans fermer la fiche.
    assert_eq!(suggestions(&sheet), ["Émissions spéciales", "Club"]);
    assert!(l.type_key("Down") && l.type_key("Down"));
    assert_eq!(selected(&sheet).as_deref(), Some("Club"));
    assert!(sheet.selected_suggestion.get().unwrap().is_selected.get());
    assert!(!sheet.category_suggestions.get(0).unwrap().is_selected.get());
    assert!(l.type_key("Return"));
    rest(&sheet);
    assert_eq!(tags(&sheet), ["Nouveautés", "Récurrents", "Club"]);
    sheet.new_secondary_text.set("x");
    assert!(sheet.has_no_suggestion());
    assert!(sheet.no_suggestion_text().contains("« x »"));
    assert!(l.type_key("Escape"));
    assert_eq!(sheet.new_secondary_text.get(), "");
    assert!(l.lib.is_sheet_open(), "la premiere Échap efface la frappe");
}

#[test]
fn a_click_on_a_proposal_adds_it_and_two_homonyms_are_told_apart_by_their_parent() {
    let l = Library::new();
    // Un « Club » a la racine, en plus de « Gold › Club ».
    create(&l, "CLUB2", "Club");
    let vm = l.browser.clone();
    done!(vm.refresh_tree());
    let (sheet, id) = l.sheet_from("Gold", &[]);

    sheet.new_secondary_text.set("club");
    let mut parents: Vec<_> = sheet.category_suggestions.to_vec().iter().map(|s| s.parent_text()).collect();
    parents.sort();
    assert_eq!(parents, ["", "dans Gold"], "le parent distingue les deux « Club »");
    let root = find(&sheet.category_suggestions, |suggestion| !suggestion.has_parent());
    let root_id = root.category().id;
    assert!(run_with(&sheet.add_secondary_command, Some(root)));

    assert_eq!(l.secondary_of(id), [root_id]);
    assert_eq!(sheet.secondary_tags.len(), 1);
    assert_eq!(sheet.secondary_tags.get(0).unwrap().path, "Club");
    assert_eq!(sheet.new_secondary_text.get(), "");
    sheet.new_secondary_text.set("club");
    assert_eq!(sheet.category_suggestions.len(), 1, "une etiquette deja posee n'est plus proposee");
    assert_eq!(sheet.category_suggestions.get(0).unwrap().parent_text(), "dans Gold");
}

#[test]
fn a_jingle_is_offered_only_jingle_categories() {
    let l = Library::new();
    let (sheet, _) = l.sheet_from("Impacts", &[]);
    sheet.is_secondary_field_focused.set(true);
    let offered = sheet.category_suggestions.to_vec();
    let is_imaging = |kind: ItemKind| matches!(kind, ItemKind::Jingle | ItemKind::Id | ItemKind::Sweeper);
    assert!(offered.iter().all(|suggestion| is_imaging(suggestion.category().kind)));
    let names = suggestions(&sheet);
    assert!(names.iter().all(|name| name != "Nouveautés" && name != "Impacts"));
    let crowd = find(&sheet.category_suggestions, |suggestion| suggestion.name() == "Foule");
    assert_eq!(crowd.parent_text(), "dans Bruitages › Ambiances");
}

#[test]
fn facing_an_older_server_the_tags_are_read_only_and_say_why() {
    let l = Library::new();
    let (sheet, _) = l.sheet_from("Gold", &[1]);
    assert!(sheet.show_category_checks());
    // La demonstration garde ses categories : seul le geste est refuse.
    l.store.configure(|options| options.knows_secondary_categories = false);
    done!(sheet.load());
    assert!(!sheet.can_edit_secondary());
    assert_eq!(sheet.secondary_read_only_reason(), SECONDARY_TOO_OLD);
    assert!(!sheet.show_secondary_add());
    assert!(!can_with(&sheet.remove_secondary_command, sheet.secondary_tags.get(0)));
    assert!(!can(&sheet.add_secondary_command));
    sheet.is_secondary_field_focused.set(true);
    assert!(!sheet.is_suggesting());
}

#[test]
fn without_the_right_to_classify_the_tags_are_read_only_and_say_why() {
    let l = Library::of_role(UserRole::Observer);
    let (sheet, _) = l.sheet_from("Gold", &[]);
    assert!(!sheet.can_edit_secondary());
    assert_eq!(sheet.secondary_read_only_reason(), SECONDARY_NO_RIGHT);
    assert!(sheet.show_no_secondary(), "« Aucune » plutot qu'un vide");
    assert!(!sheet.show_secondary_add());
}

#[test]
fn a_sheet_out_of_rotation_keeps_its_tags_read_only_until_it_is_back() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[1]);
    let store = l.store.clone();
    wait(async move { store.disable(id).await }).unwrap();
    done!(sheet.load());
    assert_eq!(sheet.secondary_read_only_reason(), SECONDARY_DISABLED);
    assert!(run(&sheet.restore_item_command));
    rest(&sheet);
    assert!(sheet.can_edit_secondary());
}

#[test]
fn a_refusal_from_the_server_is_written_and_the_tags_show_the_server_state() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[]);
    sheet.new_secondary_text.set("nouv");
    let news = sheet.selected_suggestion.get().unwrap();
    // Un autre poste deplace le titre dans Nouveautés entre-temps : l'ajout est refuse (deja la principale).
    move_elsewhere(&l, id, 1);
    assert!(run_with(&sheet.add_secondary_command, Some(news)));
    rest(&sheet);
    assert!(sheet.has_error.get());
    says(&sheet, &[media_category_rules::REFUSED_ALREADY_PRIMARY], &[]);
    assert!(sheet.secondary_tags.is_empty());
    assert_eq!(sheet.new_secondary_text.get(), "nouv", "la frappe reste quand rien n'a ete ajoute");
}

#[test]
fn a_title_deleted_elsewhere_gets_no_tag_and_the_sheet_says_so() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[]);
    sheet.new_secondary_text.set("nouv");
    let news = sheet.selected_suggestion.get().unwrap();
    let request = MediaDeleteRequest {
        ids: vec![id],
        confirmed: true,
    };
    let store = l.store.clone();
    wait(async move { store.delete(&request).await }).unwrap();
    assert!(run_with(&sheet.add_secondary_command, Some(news)));
    assert!(sheet.has_error.get());
    says(&sheet, &["introuvable"], &[]);
    assert!(sheet.secondary_tags.is_empty(), "le serveur n'a rien ajoute");
}

#[test]
fn without_an_answer_the_sheet_says_maybe_rereads_and_never_says_refused() {
    let l = Library::new();
    let (store, sheet) = lost_answers(&l);
    sheet.new_secondary_text.set("nouv");
    assert!(run(&sheet.add_secondary_command));
    says(&sheet, &["n'a pas répondu à temps", "la fiche relue le confirme"], &["impossible"]);
    assert!(!sheet.has_error.get());
    assert_eq!(tags(&sheet), ["Nouveautés"]);

    store.applies.store(false, Ordering::SeqCst);
    assert!(run_with(&sheet.remove_secondary_command, sheet.secondary_tags.get(0)));
    says(
        &sheet,
        &["n'a pas répondu à temps", "toujours dans « Nouveautés »"],
        &["impossible"],
    );
    assert!(sheet.has_error.get(), "rien n'a change : a recommencer");
    assert_eq!(sheet.secondary_tags.len(), 1);
}

#[test]
fn saving_the_sheet_never_sends_or_drops_the_tags() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[1]);
    sheet.comment.set("Version radio");
    sheet.new_secondary_text.set("réc");
    assert!(run(&sheet.save_command));
    assert_eq!(l.secondary_of(id), [1]);
    assert_eq!(tags(&sheet), ["Nouveautés"]);
    assert!(!sheet.is_dirty(), "la frappe du champ d'ajout n'est pas un champ de la fiche");
}

// ------------------------------------------------------------------ les cases

#[test]
fn checking_a_box_adds_the_category_at_once_and_unchecking_removes_it_without_saving() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[1]);
    // Les categories de musique, dans l'ordre de l'arbre ; ni les jingles, ni la pub, ni l'info, ni les tapis.
    assert!(sheet.show_category_checks());
    assert_eq!(
        names_where(&sheet, |_| true),
        ["Émissions spéciales", "Gold", "Club", "Nouveautés", "Récurrents"]
    );
    assert_eq!(names_where(&sheet, |check| check.is_primary), ["Gold"]);
    assert_eq!(
        names_where(&sheet, |check| check.is_checkable),
        ["Émissions spéciales", "Club", "Nouveautés", "Récurrents"],
        "la principale ne se coche pas"
    );
    assert_eq!(
        names_where(&sheet, |check| check.is_checked.get()),
        ["Nouveautés"],
        "deja une categorie secondaire"
    );
    assert_eq!(check(&sheet, "Club").path(), "Gold › Club", "le chemin distingue deux homonymes");

    let calls = l.store.secondary_calls();
    click(&sheet, &check(&sheet, "Récurrents"));
    l.rest();
    assert_eq!(l.store.secondary_calls(), calls + 1, "un geste, un appel");
    assert_eq!(l.secondary_of(id), [1, 2]);
    assert!(check(&sheet, "Récurrents").is_checked.get());
    assert_eq!(tags(&sheet), ["Nouveautés", "Récurrents"], "l'etiquette suit la case");
    says(&sheet, &["ajouté aussi à « Récurrents »", "garde sa catégorie principale"], &[]);
    assert!(!sheet.is_dirty(), "rien a enregistrer : le geste est parti");
    assert_eq!(find(&l.browser.items, |row| row.id() == id).secondary_count_text(), "+2");

    click(&sheet, &check(&sheet, "Nouveautés"));
    assert_eq!(l.store.secondary_calls(), calls + 2);
    assert_eq!(l.secondary_of(id), [2]);
    assert_eq!(l.detail(id).unwrap().category_id, Some(3), "la principale ne bouge pas");
    assert!(!check(&sheet, "Nouveautés").is_checked.get());
    assert_eq!(tags(&sheet), ["Récurrents"]);
    says(&sheet, &["retiré de « Nouveautés »", "reste dans sa catégorie principale"], &[]);
    assert!(!sheet.is_dirty());
}

/// La vue garde le focus parce que les lignes restent les memes objets d'un geste a l'autre.
#[test]
fn a_box_is_checked_and_unchecked_with_the_space_bar_and_keeps_the_focus() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[]);
    let club = check(&sheet, "Club");
    click(&sheet, &club);
    assert_eq!(l.secondary_of(id), [4]);
    assert!(club.is_checked.get());
    assert!(Rc::ptr_eq(&check(&sheet, "Club"), &club), "la case garde le focus pour la suivante");
    click(&sheet, &club);
    assert!(l.secondary_of(id).is_empty());
    assert!(!club.is_checked.get());
    assert!(sheet.secondary_tags.is_empty());
}

#[test]
fn a_refusal_puts_the_box_back_and_is_written() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[]);
    // Un autre poste range le titre dans Nouveautés entre-temps : la case est refusee (deja la principale).
    move_elsewhere(&l, id, 1);
    click(&sheet, &check(&sheet, "Nouveautés"));
    assert!(sheet.has_error.get());
    says(&sheet, &[media_category_rules::REFUSED_ALREADY_PRIMARY], &[]);
    assert!(sheet.secondary_tags.is_empty());
    assert!(!check(&sheet, "Nouveautés").is_checked.get(), "la case revient a l'etat du serveur");
}

#[test]
fn a_jingle_sees_only_the_categories_its_nature_admits_with_their_parents_as_context() {
    let l = Library::new();
    let (sheet, _) = l.sheet_from("Impacts", &[]);
    let all = names_where(&sheet, |_| true);
    assert!(
        ["Bruitages", "Ambiances", "Foule", "Impacts"]
            .iter()
            .all(|name| all.iter().any(|shown| shown == name))
    );
    assert!(all.iter().all(|name| name != "Nouveautés" && name != "Gold"));
    assert!(check(&sheet, "Foule").is_checkable);
    assert!(!check(&sheet, "Impacts").is_checkable, "Impacts est sa principale");
    assert_eq!(check(&sheet, "Foule").path(), "Bruitages › Ambiances › Foule");
}

#[test]
fn without_the_right_to_classify_there_is_no_box_and_the_reason_is_written() {
    let l = Library::of_role(UserRole::Observer);
    let (sheet, _) = l.sheet_from("Gold", &[]);
    assert!(!sheet.can_edit_secondary());
    assert!(sheet.has_secondary_read_only_reason());
    assert!(!sheet.show_category_checks(), "pas de case qu'on ne pourrait pas cocher");
}

#[test]
fn facing_an_older_server_there_is_no_box_and_the_reason_is_written() {
    let l = Library::new();
    let (sheet, _) = l.sheet_from("Gold", &[1]);
    assert!(sheet.show_category_checks());
    l.store.configure(|options| options.knows_secondary_categories = false);
    done!(sheet.load());
    assert_eq!(sheet.secondary_read_only_reason(), SECONDARY_TOO_OLD);
    assert!(!sheet.show_category_checks());
    assert_eq!(tags(&sheet), ["Nouveautés"], "les etiquettes restent lisibles");
}

#[test]
fn without_an_answer_the_box_shows_what_the_reread_found_and_never_says_refused() {
    let l = Library::new();
    let (store, sheet) = lost_answers(&l);
    // Le serveur a fait l'ajout mais la reponse se perd : la relecture le confirme, la case reste cochee.
    click(&sheet, &check(&sheet, "Nouveautés"));
    says(
        &sheet,
        &["n'a pas répondu à temps", "la fiche relue le confirme"],
        &["impossible", "refus"],
    );
    assert!(!sheet.has_error.get());
    assert!(check(&sheet, "Nouveautés").is_checked.get());

    // Le retrait ne passe pas et la reponse se perd : la case revient cochee, la fiche dit ce que la relecture montre.
    store.applies.store(false, Ordering::SeqCst);
    click(&sheet, &check(&sheet, "Nouveautés"));
    says(
        &sheet,
        &["n'a pas répondu à temps", "toujours dans « Nouveautés »"],
        &["impossible"],
    );
    assert!(
        check(&sheet, "Nouveautés").is_checked.get(),
        "la case montre l'etat relu, pas l'etat espere"
    );
}

#[test]
fn the_primary_category_has_no_box_and_saving_the_sheet_sends_no_secondary_category() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[4]);
    let gold = check(&sheet, "Gold");
    assert!(gold.is_primary && !gold.is_checkable);
    assert!(gold.hint().contains("catégorie principale"));
    run_with(&sheet.toggle_category_check_command, Some(gold));
    rest(&sheet);
    assert_eq!(l.secondary_of(id), [4]);

    let calls = l.store.secondary_calls();
    sheet.comment.set("Version radio");
    assert!(run(&sheet.save_command));
    assert_eq!(l.store.secondary_calls(), calls, "Enregistrer n'envoie aucune case");
    assert_eq!(l.secondary_of(id), [4]);
    assert!(check(&sheet, "Club").is_checked.get());
}

#[test]
fn a_primary_or_a_nature_chosen_but_not_saved_hides_the_boxes_and_says_why() {
    let l = Library::new();
    let (sheet, id) = l.sheet_from("Gold", &[]);
    let choose = |code: &str| {
        let category = find(&sheet.categories, |category| category.name == code);
        sheet.category.set(Some(category));
    };
    assert!(sheet.show_category_checks());
    let club = check(&sheet, "Club");

    // Club choisi comme principale, pas encore enregistre : cocher Club l'enverrait en secondaire alors que la liste le montre en principale.
    choose("Club");
    assert!(!sheet.show_category_checks(), "l'arbre suit la principale enregistree");
    assert!(sheet.has_category_checks_reason());
    assert_eq!(
        sheet.category_checks_reason(),
        "Enregistrez d'abord la nouvelle catégorie principale : les cases suivent la catégorie enregistrée."
    );
    let calls = l.store.secondary_calls();
    click(&sheet, &club);
    assert_eq!(l.store.secondary_calls(), calls, "rien ne part");
    assert!(!club.is_checked.get());

    // Retour a la principale enregistree : l'arbre revient. Une autre nature, non enregistree : meme chose.
    choose("Gold");
    assert!(sheet.show_category_checks());
    sheet.kind.set(KindValue(ItemKind::Jingle));
    assert!(!sheet.show_category_checks());
    assert_eq!(
        sheet.category_checks_reason(),
        "Enregistrez d'abord la nouvelle nature : les catégories possibles en dépendent."
    );
    assert!(l.secondary_of(id).is_empty());
}

/// Une categorie de musique creee ailleurs : l'arbre change de forme et se reconstruit a la relecture. Remettre le focus revient a la vue.
#[test]
fn a_category_created_elsewhere_joins_the_boxes_when_the_sheet_is_reread() {
    let l = Library::new();
    let (sheet, _) = l.sheet_from("Gold", &[]);
    create(&l, "ZOUK", "Zouk");
    done!(sheet.load());
    assert!(check(&sheet, "Zouk").is_checkable);
}

/// Magasin dont la reponse a un ajout ou un retrait se perd (delai) ; `applies` : le serveur l'a quand meme fait.
struct LostAnswerStore {
    inner: Arc<DemoMediaStore>,
    applies: AtomicBool,
}

#[async_trait]
impl MediaStore for LostAnswerStore {
    fn can_move_media(&self) -> bool {
        true
    }

    fn has_secondary_categories(&self) -> bool {
        true
    }

    async fn set_secondary_category(&self, request: &MediaCategoryMembershipRequest) -> Result<MediaCategoryMembershipResultDto> {
        if self.applies.load(Ordering::SeqCst) {
            self.inner.set_secondary_category(request).await?;
        }
        Err(Error::Timeout("délai dépassé".to_owned()))
    }

    async fn tree(&self) -> Result<MediaTreeDto> {
        self.inner.tree().await
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        self.inner.page(query).await
    }

    async fn detail(&self, media_item_id: i64) -> Result<Option<MediaDetailDto>> {
        self.inner.detail(media_item_id).await
    }

    async fn history(&self, media_item_id: i64, take: i32) -> Result<Option<MediaHistoryDto>> {
        self.inner.history(media_item_id, take).await
    }

    async fn update(&self, media_item_id: i64, request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        self.inner.update(media_item_id, request).await
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        self.inner.categories().await
    }
}
