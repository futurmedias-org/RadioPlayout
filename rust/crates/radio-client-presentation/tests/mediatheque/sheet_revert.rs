//! Ce que l'operateur fait pendant une relecture de la fiche (echo de synchronisation, y compris de son propre enregistrement) ou pendant un enregistrement
//! n'est jamais tenu pour enregistre quand le serveur ne l'a pas, et n'est jamais perdu.

use std::{
    collections::HashSet,
    rc::Rc,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use radio_client_core::{Error, Result, media_store::MediaStore};
use radio_client_presentation::{
    abstractions::start,
    library::closing_checks_detail,
    view_models::{MediaDetailViewModel, media_detail_view_model::SecondaryCategoryCheck},
};
use radio_contracts::{
    CategoryDto, DateTime, ItemKind, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, MediaCategoryRefusalDto,
    MediaDetailDto, MediaHistoryDto, MediaPageDto, MediaQueryDto, MediaTreeDto, MediaUpdateRequest, media_category_rules,
};
use radio_ui::model::{Command, ToValue};
use tokio::sync::watch;

use crate::{
    harness::{settle, wait_until},
    support::{can_with, category, done, find, run, sheet as sheet_of},
};

type Sheet = Rc<MediaDetailViewModel>;
type Check = Rc<SecondaryCategoryCheck>;

/// Retient les reponses tant qu'elle est fermee.
struct Gate {
    is_closed: watch::Sender<bool>,
    held: Mutex<usize>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            is_closed: watch::Sender::new(false),
            held: Mutex::default(),
        }
    }
}

impl Gate {
    fn close(&self) {
        self.is_closed.send_replace(true);
    }

    fn open(&self) {
        self.is_closed.send_replace(false);
    }

    async fn pass(&self) {
        let mut state = self.is_closed.subscribe();
        *self.held.lock().unwrap() += 1;
        let _ = state.wait_for(|is_closed| !is_closed).await;
        *self.held.lock().unwrap() -= 1;
    }

    #[track_caller]
    fn wait_for_call(&self) {
        wait_until("un appel retenu", || *self.held.lock().unwrap() > 0);
    }
}

/// Le serveur : une fiche, ses categories ; ses reponses peuvent etre retenues pour laisser l'operateur agir pendant.
#[derive(Default)]
struct GatedStore {
    server: Mutex<MediaDetailDto>,
    detail_gate: Gate,
    history_gate: Gate,
    update_gate: Gate,
    secondary_gate: Gate,
    updates: Mutex<Vec<MediaUpdateRequest>>,
    /// Categories que le serveur refuse en secondaire (refus nomme, comme une nature qui ne va pas).
    refused: Mutex<HashSet<i32>>,
}

fn detail(category_id: i32) -> MediaDetailDto {
    let now = DateTime::utc_now();
    MediaDetailDto {
        id: 42,
        station_id: 1,
        kind: ItemKind::Music,
        category_id: Some(category_id),
        title: "Titre".to_owned(),
        artist: "Artiste".to_owned(),
        year: Some(2020),
        is_enabled: true,
        file_path: "/srv/audio/42.mp3".to_owned(),
        duration_ms: 180_000,
        added_at: now.add_ms(-3 * 86_400_000),
        secondary_category_ids: Some(Vec::new()),
        ..MediaDetailDto::default()
    }
}

impl GatedStore {
    fn secondary(&self) -> Vec<i32> {
        self.server.lock().unwrap().secondary_category_ids.clone().unwrap()
    }
}

#[async_trait]
impl MediaStore for GatedStore {
    fn has_secondary_categories(&self) -> bool {
        true
    }

    fn can_move_media(&self) -> bool {
        true
    }

    async fn tree(&self) -> Result<MediaTreeDto> {
        Err(Error::NotSupported("fiche seule".to_owned()))
    }

    async fn page(&self, _query: &MediaQueryDto) -> Result<MediaPageDto> {
        Err(Error::NotSupported("fiche seule".to_owned()))
    }

    async fn detail(&self, _media_item_id: i64) -> Result<Option<MediaDetailDto>> {
        // La fiche telle que le serveur l'a quand la lecture part.
        let read = self.server.lock().unwrap().clone();
        self.detail_gate.pass().await;
        Ok(Some(read))
    }

    async fn set_secondary_category(&self, request: &MediaCategoryMembershipRequest) -> Result<MediaCategoryMembershipResultDto> {
        self.secondary_gate.pass().await;
        if self.refused.lock().unwrap().contains(&request.category_id) {
            return Ok(MediaCategoryMembershipResultDto {
                refused: vec![MediaCategoryRefusalDto {
                    id: 42,
                    label: "Artiste — Titre".to_owned(),
                    reason: media_category_rules::REFUSED_KIND.to_owned(),
                }],
                ..MediaCategoryMembershipResultDto::default()
            });
        }
        let mut server = self.server.lock().unwrap();
        let ids = server.secondary_category_ids.get_or_insert_default();
        ids.retain(|id| *id != request.category_id);
        if !request.remove {
            ids.push(request.category_id);
        }
        Ok(MediaCategoryMembershipResultDto {
            changed: 1,
            changed_ids: Some(vec![42]),
            ..MediaCategoryMembershipResultDto::default()
        })
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        let of = |id, letter| {
            category(
                id,
                &format!("CAT_{letter}"),
                &format!("Catégorie {letter}"),
                ItemKind::Music,
                None,
                None,
            )
        };
        Ok(vec![of(1, 'A'), of(2, 'B'), of(3, 'C')])
    }

    async fn history(&self, _media_item_id: i64, _take: i32) -> Result<Option<MediaHistoryDto>> {
        self.history_gate.pass().await;
        Ok(None)
    }

    async fn update(&self, _media_item_id: i64, request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        self.updates.lock().unwrap().push(request.clone());
        self.update_gate.pass().await;
        let mut server = self.server.lock().unwrap();
        server.category_id = request.category_id;
        Ok(server.clone())
    }
}

fn open() -> (Arc<GatedStore>, Sheet) {
    let store = Arc::new(GatedStore {
        server: Mutex::new(detail(1)),
        ..GatedStore::default()
    });
    let sheet = sheet_of(store.clone(), 42, true, None);
    done!(sheet.load());
    assert_eq!(category_of(&sheet), 1);
    assert!(!sheet.is_dirty());
    (store, sheet)
}

fn category_of(sheet: &Sheet) -> i32 {
    sheet.category.get().unwrap().id
}

fn choose(sheet: &Sheet, id: i32) {
    sheet.category.set(Some(find(&sheet.categories, |category| category.id == id)));
}

fn check(sheet: &Sheet, id: i32) -> Check {
    find(&sheet.category_checks, |check| check.id() == id)
}

/// Un clic sur la case : la vue l'a basculee, la commande part.
fn click(sheet: &Sheet, id: i32) {
    let check = check(sheet, id);
    check.is_checked.set(!check.is_checked.get());
    sheet.toggle_category_check_command.execute(&Some(check).to_value());
}

/// Lance sans attendre.
fn begin(command: &Command, parameter: impl ToValue) {
    assert!(command.execute(&parameter.to_value()));
}

/// Echo de synchronisation : la fiche se relit en silence ; la reponse est retenue par la porte fermee juste avant.
fn echo(sheet: &Sheet, gate: &Gate) {
    gate.close();
    let reread = sheet.clone();
    start(async move { reread.on_external_change().await });
    gate.wait_for_call();
}

fn finish(sheet: &Sheet, gate: &Gate) {
    gate.open();
    rest(sheet);
}

fn rest(sheet: &Sheet) {
    settle();
    wait_until("la fin des gestes", || {
        !sheet.is_busy.get() && !sheet.is_secondary_busy.get() && sheet.sending_check().is_none() && !sheet.has_pending_checks()
    });
    settle();
}

fn tags(sheet: &Sheet) -> Vec<i32> {
    sheet.secondary_tags.to_vec().iter().map(|tag| tag.id).collect()
}

fn says(sheet: &Sheet, parts: &[&str]) {
    let status = sheet.status.get();
    assert!(parts.iter().all(|part| status.contains(part)), "{status}");
}

#[test]
fn a_category_chosen_while_the_sheet_silently_reloads_stays_modified_and_is_not_overwritten() {
    let (store, sheet) = open();
    echo(&sheet, &store.history_gate);
    // Pendant la relecture, l'operateur choisit une autre categorie (la liste reste modifiable).
    choose(&sheet, 2);
    finish(&sheet, &store.history_gate);
    assert_eq!(
        category_of(&sheet),
        2,
        "le choix de l'operateur n'est pas remplace par la relecture"
    );
    assert!(
        sheet.is_dirty(),
        "la categorie choisie n'est pas enregistree : la fiche doit le savoir"
    );

    // L'echo suivant ne doit plus rien ecraser : la fiche modifiee montre le bandeau.
    done!(sheet.on_external_change());
    assert_eq!(category_of(&sheet), 2, "une fiche modifiee n'est jamais relue en silence");
    assert!(sheet.has_external_change.get());
}

#[test]
fn a_category_chosen_while_the_sheet_is_being_read_is_not_put_back_under_the_operators_eyes() {
    let (store, sheet) = open();
    echo(&sheet, &store.detail_gate);
    choose(&sheet, 2);
    finish(&sheet, &store.detail_gate);
    assert_eq!(
        category_of(&sheet),
        2,
        "la liste ne repasse pas a l'ancienne categorie sous les yeux de l'operateur"
    );
    assert!(sheet.is_dirty());
    assert!(
        sheet.has_external_change.get(),
        "la version du serveur n'a pas ete appliquee : le bandeau le dit"
    );
}

#[test]
fn a_secondary_tag_added_while_the_sheet_silently_reloads_stays_on_the_sheet() {
    let (store, sheet) = open();
    let suggestion = find(&sheet.category_suggestions, |suggestion| suggestion.category().id == 2);
    // L'ajout de l'etiquette B part ; avant sa reponse, un echo lance une relecture (qui lit la fiche sans B), retenue sur l'historique.
    store.secondary_gate.close();
    begin(&sheet.add_secondary_command, Some(suggestion));
    store.secondary_gate.wait_for_call();
    echo(&sheet, &store.history_gate);
    // Le serveur repond a l'ajout pendant la relecture, puis la relecture finit.
    store.secondary_gate.open();
    wait_until("la reponse a l'ajout", || !sheet.add_secondary_command.is_running());
    finish(&sheet, &store.history_gate);
    assert!(
        tags(&sheet).contains(&2),
        "le serveur a B : la relecture commencee avant l'ajout ne l'efface pas"
    );
}

#[test]
fn a_box_checked_while_the_sheet_silently_reloads_stays_checked() {
    let (store, sheet) = open();
    // La case B est cochee ; avant la reponse, un echo lance une relecture qui lit la fiche sans B.
    store.secondary_gate.close();
    click(&sheet, 2);
    store.secondary_gate.wait_for_call();
    echo(&sheet, &store.history_gate);
    store.secondary_gate.open();
    wait_until("la reponse a la case", || sheet.sending_check().is_none());
    finish(&sheet, &store.history_gate);
    assert!(
        check(&sheet, 2).is_checked.get(),
        "le serveur a B : la relecture commencee avant la case ne la decoche pas"
    );
    assert_eq!(tags(&sheet), [2]);
}

#[test]
fn a_box_checked_during_a_silent_reload_waits_and_is_sent_when_the_reload_ends() {
    let (store, sheet) = open();
    echo(&sheet, &store.history_gate);
    click(&sheet, 2);
    settle();
    assert!(check(&sheet, 2).is_checked.get(), "la case montre l'intention de l'operateur");
    says(&sheet, &["« Catégorie B » cochée", "dès que la fiche a fini"]);
    assert!(store.secondary().is_empty(), "rien ne part pendant la relecture");

    finish(&sheet, &store.history_gate);
    assert_eq!(store.secondary(), [2], "le geste part a la fin de la relecture, il n'est pas perdu");
    assert!(check(&sheet, 2).is_checked.get());
    assert_eq!(tags(&sheet), [2]);
    says(&sheet, &["Catégorie B"]);
}

#[test]
fn a_box_unchecked_during_a_save_waits_and_is_sent_when_the_save_ends() {
    let (store, sheet) = open();
    store.server.lock().unwrap().secondary_category_ids = Some(vec![3]);
    done!(sheet.load());
    sheet.comment.set("Version radio");

    store.update_gate.close();
    begin(&sheet.save_command, radio_ui::value::Value::Null);
    store.update_gate.wait_for_call();
    click(&sheet, 3);
    assert!(!check(&sheet, 3).is_checked.get());
    says(&sheet, &["« Catégorie C » décochée"]);
    finish(&sheet, &store.update_gate);

    assert!(store.secondary().is_empty(), "le retrait part a la fin de l'enregistrement");
    assert!(!check(&sheet, 3).is_checked.get());
    // Le commentaire n'est pas dans la reponse du serveur fictif : la fiche relue est propre.
    assert!(!sheet.is_dirty());
}

#[test]
fn a_box_on_its_way_is_named_so_that_closing_the_sheet_says_its_answer_will_not_be_shown() {
    let (store, sheet) = open();
    assert_eq!(sheet.sending_check(), None);
    store.secondary_gate.close();
    click(&sheet, 2);
    store.secondary_gate.wait_for_call();
    assert!(!sheet.has_pending_checks(), "la case est deja partie : la file est vide");
    assert_eq!(
        sheet.sending_check().as_deref(),
        Some("Catégorie B"),
        "fermer la fiche doit pourtant le dire"
    );
    let detail = closing_checks_detail(&sheet);
    assert!(detail.contains("« Catégorie B » est en cours d'envoi") && !detail.contains("attendent encore"));

    finish(&sheet, &store.secondary_gate);
    assert_eq!(sheet.sending_check(), None);
    assert_eq!(closing_checks_detail(&sheet), "");
}

#[test]
fn a_second_box_ticked_while_the_first_is_on_its_way_is_sent_after_it() {
    let (store, sheet) = open();
    store.secondary_gate.close();
    click(&sheet, 2);
    store.secondary_gate.wait_for_call();
    assert!(
        can_with(&sheet.toggle_category_check_command, Some(check(&sheet, 3))),
        "la commande ne se desactive pas : la case garderait mal le focus"
    );
    click(&sheet, 3);
    assert!(check(&sheet, 3).is_checked.get(), "la case montre l'intention, en attente");
    says(&sheet, &["« Catégorie C » cochée", "le geste en cours"]);
    finish(&sheet, &store.secondary_gate);

    assert_eq!(store.secondary(), [2, 3]);
    let checks = sheet.category_checks.to_vec();
    assert!(checks.iter().filter(|check| check.is_checkable).all(|check| check.is_checked.get()));
}

#[test]
fn two_waiting_boxes_one_refused_the_success_of_the_other_does_not_hide_the_refusal() {
    let (store, sheet) = open();
    store.refused.lock().unwrap().insert(2);
    // Relecture en cours : l'operateur coche B puis C ; le serveur refusera B.
    echo(&sheet, &store.history_gate);
    click(&sheet, 2);
    click(&sheet, 3);
    finish(&sheet, &store.history_gate);

    assert_eq!(store.secondary(), [3], "C est ajoutee, B refusee");
    assert!(!check(&sheet, 2).is_checked.get(), "B revient a l'etat du serveur");
    assert!(check(&sheet, 3).is_checked.get());
    let status = sheet.status.get();
    let refusal = status.find(media_category_rules::REFUSED_KIND).expect("le refus de B reste ecrit");
    let success = status.find("« Catégorie C »").expect("le succes de C aussi");
    assert!(refusal < success, "le refus d'abord");
    assert!(sheet.has_error.get(), "un refus reste une erreur, meme suivi d'un succes");
}

#[test]
fn a_double_click_on_the_same_box_ends_on_the_last_click() {
    let (store, sheet) = open();
    store.secondary_gate.close();
    click(&sheet, 2);
    store.secondary_gate.wait_for_call();
    // Deuxieme clic, avant la reponse au premier.
    click(&sheet, 2);
    assert!(!check(&sheet, 2).is_checked.get());
    says(&sheet, &["« Catégorie B » décochée", "le geste en cours"]);
    finish(&sheet, &store.secondary_gate);

    assert!(
        store.secondary().is_empty(),
        "le dernier clic l'emporte : l'ajout fait, le retrait suit"
    );
    assert!(!check(&sheet, 2).is_checked.get());
    says(&sheet, &["retiré de « Catégorie B »"]);
}

#[test]
fn a_category_chosen_while_saving_is_not_taken_as_saved() {
    let (store, sheet) = open();
    choose(&sheet, 2);
    store.update_gate.close();
    begin(&sheet.save_command, radio_ui::value::Value::Null);
    store.update_gate.wait_for_call();
    // Pendant l'enregistrement de B, l'operateur passe a C.
    choose(&sheet, 3);
    finish(&sheet, &store.update_gate);

    let sent: Vec<_> = store.updates.lock().unwrap().iter().map(|update| update.category_id).collect();
    assert_eq!(sent, [Some(2)], "c'est B qui est parti au serveur");
    assert_eq!(category_of(&sheet), 3);
    assert!(sheet.is_dirty(), "C n'a pas ete enregistree : la fiche reste modifiee");

    // L'echo de notre propre enregistrement ne remet pas B en silence.
    done!(sheet.on_external_change());
    assert_eq!(category_of(&sheet), 3, "le choix non enregistre de l'operateur reste");
}

#[test]
fn a_clean_sheet_still_reloads_silently_and_an_explicit_reload_still_replaces_the_fields() {
    let (store, sheet) = open();
    // Change ailleurs, fiche propre : relue en silence.
    *store.server.lock().unwrap() = detail(3);
    done!(sheet.on_external_change());
    assert_eq!(category_of(&sheet), 3);
    assert!(!sheet.is_dirty());
    assert!(!sheet.has_external_change.get());

    // « Recharger » demande par l'operateur : la version du serveur remplace ses champs (pas de confirmation sans fenetre).
    choose(&sheet, 1);
    assert!(sheet.is_dirty());
    assert!(run(&sheet.reload_command));
    assert_eq!(category_of(&sheet), 3);
    assert!(!sheet.is_dirty());
}
