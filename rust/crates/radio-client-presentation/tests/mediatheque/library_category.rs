//! Gerer les categories depuis la Médiathèque (contrat 1.25) : creation, refus du serveur ecrit tel quel, suppression grisee avec la raison du serveur,
//! confirmation en rouge, serveur trop ancien, compte sans le droit de classer. La demonstration sert de magasin ; celui de l'API est joue devant un faux serveur.

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use radio_client_core::{
    Error,
    api::{
        api_media_store::{ApiMediaStore, CATEGORY_CREATE_TOO_OLD, CATEGORY_DELETE_TOO_OLD},
        transport::HttpResponse,
    },
    media_store::MediaStore,
};
use radio_client_presentation::view_models::{KindValue, MediaBrowserViewModel, media_browser_view_model::CATEGORY_DELETE_TOO_OLD_HINT};
use radio_contracts::{CategoryCreateRequest, CategoryDto, ItemKind, MediaPageDto, MediaTreeDto, MediaTreeNodeDto, UserRole};
use radio_ui::value::Value;

use crate::{
    api_server::{ApiServer, Ask, ok, refusal, served},
    harness::{settle, wait, wait_until},
    library::Library,
    support::{browser, can, category, done, find, rest, run, run_with, tree_node},
};

const NEW_CATEGORY: &str = "Médiathèque : nouvelle catégorie…";

fn categories(l: &Library) -> Vec<CategoryDto> {
    let store = l.store.clone();
    wait(async move { store.categories().await }).unwrap()
}

fn by_code(l: &Library, code: &str) -> Option<CategoryDto> {
    categories(l).into_iter().find(|category| category.code == code)
}

/// La fenetre envoie sa saisie par Entrée, et la reponse est la.
fn submit(l: &Library) {
    l.type_key("Return");
    wait_until("la reponse", || !l.lib.is_creating_category.get());
    l.rest();
}

// ------------------------------------------------------------------ creer

#[test]
fn a_new_category_is_typed_in_a_window_the_server_refusal_is_written_as_is_and_the_category_lands_selected_everywhere() {
    let l = Library::new();
    let lib = &l.lib;
    assert!(lib.can_manage_categories());
    assert!(can(&lib.new_category_command));
    assert!(l.post.shell.palette.all().iter().any(|command| command.title == NEW_CATEGORY));

    let focus = Rc::new(std::cell::Cell::new(0));
    let seen = focus.clone();
    std::mem::forget(lib.focus_category_code_requested.subscribe(move |()| seen.set(seen.get() + 1)));
    run(&lib.new_category_command);
    assert!(lib.is_category_prompt_open.get());
    assert_eq!(focus.get(), 1, "la frappe va au code");
    assert_eq!(
        lib.category_kind.get(),
        KindValue(ItemKind::Music),
        "rien de choisi dans l'arbre : musique"
    );
    assert!(!can(&lib.create_category_command), "un code d'abord");

    // Code deja pris (casse ignoree) : la phrase du serveur, la saisie reste ouverte pour corriger.
    lib.category_code.set("gold");
    submit(&l);
    assert!(lib.is_category_prompt_open.get());
    assert_eq!(
        lib.category_prompt_error.get(),
        "Catégorie non créée : La catégorie gold existe déjà pour cette station."
    );
    assert!(lib.has_category_prompt_error());

    // Couleur mal ecrite : refusee de meme, rien n'est cree.
    let before = categories(&l).len();
    lib.category_code.set("VOIX-OFF");
    assert!(!lib.has_category_prompt_error(), "corriger efface le refus d'avant");
    lib.category_color.set("bleu");
    assert!(!lib.has_category_color_preview());
    submit(&l);
    assert!(lib.category_prompt_error.get().contains("Couleur : format #RRGGBB attendu"));
    assert_eq!(categories(&l).len(), before);

    // La palette remplit le champ ; la meme pastille une seconde fois le vide.
    run_with(&lib.pick_category_color_command, "#10B981");
    assert_eq!(lib.category_color.get(), "#10B981");
    assert!(lib.has_category_color_preview());
    run_with(&lib.pick_category_color_command, "#10B981");
    assert_eq!(lib.category_color.get(), "");
    run_with(&lib.pick_category_color_command, "#10B981");
    lib.category_name.set("Voix off");
    lib.category_kind.set(KindValue(ItemKind::Voicetrack));

    submit(&l);
    assert!(!lib.is_category_prompt_open.get());
    let created = by_code(&l, "VOIX-OFF").unwrap();
    assert_eq!(created.name, "Voix off");
    assert_eq!(created.kind, ItemKind::Voicetrack);
    assert_eq!(created.color.as_deref(), Some("#10B981"));
    assert_eq!(created.parent_id, None, "a la racine");

    // Choisie dans l'arbre (vide : elle se montre quand meme), proposee par la bande AJOUTS et par « Déplacer vers… », et supprimable aussitot.
    let node = l.browser.selected_node.get().unwrap();
    assert_eq!(node.dto().category_id, Some(created.id));
    assert_eq!(node.display_label(), "Voix off");
    assert!(l.is_shown("Voix off"));
    find(&l.browser.imports.categories, |category| category.id == created.id);
    assert!(
        l.status().starts_with("Catégorie « Voix off » créée (Voice track)"),
        "{}",
        l.status()
    );
    assert!(!l.browser.has_error.get());
    assert!(can(&l.browser.delete_category_command), "vide et inutilisee : elle peut repartir");

    l.select_named("Gold");
    l.select_rows(&l.first_rows(1));
    run(&l.browser.move_to_command);
    let picker = lib.move_picker.get().unwrap();
    find(&picker.targets, |row| !row.is_folder() && row.target.id == created.id);
    run(&picker.cancel_command);
    assert!(lib.move_picker.get().is_none());

    // Échap ferme sans rien creer ; la nature proposee suit la categorie choisie.
    l.select_named("Sweepers");
    run(&lib.new_category_command);
    assert_eq!(lib.category_kind.get(), KindValue(ItemKind::Sweeper));
    lib.category_code.set("A-JETER");
    assert!(l.type_key("Escape"));
    assert!(!lib.is_category_prompt_open.get());
    assert!(by_code(&l, "A-JETER").is_none());
}

// ------------------------------------------------------------------ supprimer

#[test]
fn delete_is_greyed_with_the_server_reason_written_while_something_is_inside_and_an_empty_category_goes_after_a_red_confirmation() {
    let l = Library::new();
    let browser = &l.browser;
    assert_eq!(browser.selected_node.get().unwrap().key(), "all");
    l.select_named("Gold");

    // Gold : des elements, et une sous-categorie (Club). Grise, les raisons du serveur ecrites sous le geste et en infobulle.
    let server = by_code(&l, "GOLD").unwrap().delete_blockers.unwrap();
    assert_eq!(server.len(), 2);
    assert!(browser.shows_category_delete());
    assert!(!can(&browser.delete_category_command));
    assert_eq!(browser.delete_category_blockers().unwrap(), server);
    assert!(
        server[0].starts_with("La catégorie GOLD porte encore ")
            && server[0].ends_with(" élément(s) : déplacez-les ou supprimez-les d'abord.")
    );
    assert_eq!(server[1], "La catégorie GOLD a des sous-catégories : supprimez-les d'abord.");
    assert_eq!(browser.delete_category_label(), "Supprimer la catégorie « Gold »…");
    let hint = browser.delete_category_hint();
    assert!(hint.contains(&server[0]) && hint.contains(&server[1]));
    assert!(browser.has_delete_category_reason(), "la raison est aussi ecrite, sans survol");
    let reason = browser.delete_category_reason();
    assert!(reason.contains("porte encore") && reason.contains("sous-catégories"));

    // Une categorie vide que rien n'utilise : le geste est la, rien n'est ecrit dessous.
    l.select_named("Émissions spéciales");
    assert!(can(&browser.delete_category_command));
    assert!(!browser.has_delete_category_reason());

    // « Garder la catégorie » : rien ne part.
    assert!(l.begin(&browser.delete_category_command));
    let dialog = l.dialog();
    assert_eq!(dialog.question(), "Supprimer la catégorie « Émissions spéciales » ?");
    assert_eq!(dialog.request.verb, "Supprimer la catégorie");
    assert!(dialog.is_destructive(), "definitif : verbe en rouge, focus sur le choix sur");
    assert_eq!(dialog.request.safe_choice, "Garder la catégorie");
    assert!(dialog.request.detail.contains("aucun élément") && dialog.request.detail.contains("définitif"));
    dialog.cancel_command.execute(&Value::Null);
    wait_until("la fin", || !browser.delete_category_command.is_running());
    assert_eq!(l.store.category_delete_calls(), 0);
    assert!(l.has_node("Émissions spéciales"));

    l.run_answering(&browser.delete_category_command, true);
    assert_eq!(l.store.category_delete_calls(), 1);
    assert!(by_code(&l, "EMISSIONS").is_none());
    assert!(!l.has_node("Émissions spéciales"), "l'arbre se relit");
    let offered = browser.imports.categories.to_vec();
    assert!(offered.iter().all(|category| category.code != "EMISSIONS"), "la bande AJOUTS aussi");
    assert_eq!(browser.selected_node.get().unwrap().key(), "all");
    assert_eq!(l.status(), "Catégorie « Émissions spéciales » supprimée");
    assert!(!browser.has_error.get());
}

#[test]
fn delete_follows_the_tree_when_this_post_fills_or_empties_a_category() {
    let l = Library::new();
    l.select_named("Gold");
    l.drop_on(&l.first_rows(1), &l.node("Émissions spéciales"));
    l.select_named("Émissions spéciales");
    assert!(!can(&l.browser.delete_category_command), "un element vient d'y etre range");
    assert_eq!(
        l.browser.delete_category_reason(),
        "La catégorie EMISSIONS porte encore 1 élément(s) : déplacez-les ou supprimez-les d'abord."
    );

    run(&l.browser.undo_last_command);
    l.rest();
    l.select_named("Émissions spéciales");
    assert!(can(&l.browser.delete_category_command), "Ctrl+Z l'a videe : elle peut partir");
}

#[test]
fn a_refusal_arriving_after_the_list_was_read_is_written_as_the_server_says_it_and_greys_the_gesture() {
    const CLOCK: &str = "La catégorie EMISSIONS sert dans les horloges MATIN : changez ces créneaux d'abord.";
    let l = Library::new();
    let browser = &l.browser;
    l.select_named("Émissions spéciales");
    assert!(can(&browser.delete_category_command));

    // Entre la lecture et le geste, une horloge s'est mise a tirer dedans (autre poste, administration) : le serveur refuse.
    l.store.configure(|options| {
        options.category_refusals.insert(14, CLOCK.to_owned());
    });
    assert!(l.begin(&browser.delete_category_command));
    l.post.answer(true);
    wait_until("la phrase du serveur en entier", || l.is_asking() && l.dialog().is_info);
    let info = l.dialog();
    assert_eq!(info.question(), "Catégorie « Émissions spéciales » non supprimée");
    assert_eq!(info.request.detail, CLOCK);
    info.confirm_command.execute(&Value::Null);
    wait_until("la fin", || !browser.delete_category_command.is_running());
    l.rest();
    assert_eq!(l.status(), format!("Catégorie « Émissions spéciales » non supprimée : {CLOCK}"));
    assert!(browser.has_error.get());
    assert!(l.has_node("Émissions spéciales"));
    assert!(!can(&browser.delete_category_command), "la liste relue dit maintenant pourquoi");
    assert_eq!(browser.delete_category_reason(), CLOCK);
    // Un refus n'est pas une panne : la liste ne dit pas « La médiathèque ne répond pas ».
    assert!(!browser.load_failed.get());
    assert!(l.lib.show_empty(), "la categorie est vide, la liste le dit");
}

#[test]
fn a_server_older_than_1_25_offers_no_delete_and_says_it_is_too_old() {
    // Comme un serveur 1.24 : pas de `delete_blockers`.
    let l = Library::with_store(|store| store.configure(|options| options.deletes_categories = false));
    l.select_named("Émissions spéciales");
    assert_eq!(l.browser.delete_category_blockers(), None);
    assert!(
        !can(&l.browser.delete_category_command),
        "ce serveur ne sait pas supprimer une categorie"
    );
    assert_eq!(l.browser.delete_category_reason(), CATEGORY_DELETE_TOO_OLD_HINT);
    for part in ["trop ancien", "1.25", "mettez-le à jour"] {
        assert!(CATEGORY_DELETE_TOO_OLD_HINT.contains(part));
    }
    assert!(can(&l.lib.new_category_command), "creer existe depuis le contrat 1.14");
    assert_eq!(l.store.category_delete_calls(), 0);
}

#[test]
fn without_the_right_to_classify_nothing_is_offered() {
    let l = Library::of_role(UserRole::Host);
    l.select_named("Émissions spéciales");
    assert!(!l.lib.can_manage_categories());
    assert!(!can(&l.lib.new_category_command));
    assert!(!l.browser.shows_category_delete());
    assert!(!can(&l.browser.delete_category_command));
    assert!(!l.browser.has_delete_category_reason());
    assert!(l.post.shell.palette.all().iter().all(|command| command.title != NEW_CATEGORY));
}

// ------------------------------------------------------------------ le magasin de l'API devant un faux serveur

const CATEGORIES: &str = "/api/stations/RADIO/categories";
const VIDE: &str = "/api/stations/RADIO/categories/5";

type Shelves = Arc<Mutex<(Vec<CategoryDto>, Vec<MediaTreeNodeDto>)>>;

fn empty_category(blockers: Option<Vec<String>>) -> CategoryDto {
    CategoryDto {
        delete_blockers: blockers,
        ..category(5, "VIDE", "Vide", ItemKind::Music, None, None)
    }
}

fn leaf(id: i32, label: &str) -> MediaTreeNodeDto {
    MediaTreeNodeDto {
        category_id: Some(id),
        ..tree_node(&format!("cat:{id}"), Some("categories"), label, 0)
    }
}

/// Un serveur de ce contrat : une station, sa categorie vide « Vide », n° 5, et ce que `more` ajoute.
fn server(
    contract: &str,
    category: CategoryDto,
    mut more: impl FnMut(&Ask, &Shelves) -> Option<HttpResponse> + Send + 'static,
) -> Arc<ApiServer> {
    let shelves: Shelves = Arc::new(Mutex::new((vec![category], vec![leaf(5, "VIDE · Vide")])));
    ApiServer::new(contract, move |ask| {
        if let Some(answer) = more(ask, &shelves) {
            return Some(answer);
        }
        if ask.method != "GET" {
            return None;
        }
        let shelves = shelves.lock().unwrap();
        match ask.path.as_str() {
            "/api/stations/RADIO/media/tree" => {
                let all = MediaTreeNodeDto {
                    filter: Some("live".to_owned()),
                    ..tree_node("all", None, "Tout", 0)
                };
                let mut nodes = vec![all, tree_node("categories", None, "Catégories", 0)];
                nodes.extend(shelves.1.iter().cloned());
                ok(&MediaTreeDto {
                    station_id: 1,
                    nodes,
                    ..MediaTreeDto::default()
                })
            }
            CATEGORIES => ok(&shelves.0),
            path if path.starts_with("/api/stations/RADIO/media/page?") => ok(&MediaPageDto::default()),
            _ => None,
        }
    })
}

fn connect(server: &Arc<ApiServer>) -> (Arc<ApiMediaStore>, Rc<MediaBrowserViewModel>) {
    let store = server.store();
    let vm = browser(store.clone(), |options| {
        options.can_edit = true;
        options.can_classify = true;
    });
    done!(vm.initialize());
    rest(&vm);
    vm.selected_node.set(find(&vm.nodes, |node| node.dto().category_id == Some(5)));
    rest(&vm);
    (store, vm)
}

#[test]
fn through_the_api_a_409_after_the_list_was_read_is_written_with_the_server_detail() {
    const DETAIL: &str = "La catégorie VIDE porte encore 3 élément(s) : déplacez-les ou supprimez-les d'abord.";
    let server = server("1.25", empty_category(Some(Vec::new())), |ask, _| {
        (ask.method == "DELETE" && ask.path == VIDE).then(|| refusal(409, "opération refusée", DETAIL))?
    });
    let (store, vm) = connect(&server);
    assert!(store.can_manage_categories());
    assert_eq!(
        vm.selected_category().unwrap().delete_blockers,
        Some(Vec::new()),
        "le serveur 1.25 dit qu'elle peut partir"
    );
    assert!(can(&vm.delete_category_command));

    run(&vm.delete_category_command);
    wait_until("la fin", || !vm.delete_category_command.is_running());
    rest(&vm);
    let deletes = server.asked("DELETE");
    assert_eq!(deletes.len(), 1);
    assert_eq!(deletes[0].path, VIDE);
    assert_eq!(
        vm.status.get(),
        format!("Catégorie « Vide » non supprimée : {DETAIL}"),
        "le detail du serveur, tel quel"
    );
    assert!(vm.has_error.get());
    find(&vm.nodes, |node| node.dto().category_id == Some(5));
    let refused = served(async move { store.delete_category(5).await }).unwrap_err();
    assert_eq!(refused.api().unwrap().status, 409);
}

#[test]
fn through_the_api_a_deleted_category_comes_back_as_the_server_returns_it() {
    let server = server("1.25", empty_category(Some(Vec::new())), |ask, _| {
        (ask.method == "DELETE" && ask.path == VIDE).then(|| ok(&empty_category(None)))?
    });
    let (store, _vm) = connect(&server);
    let deleted = served(async move { store.delete_category(5).await }).unwrap();
    assert_eq!(deleted.code, "VIDE", "200 avec la categorie supprimee (contrat 1.25)");
}

#[test]
fn a_server_older_than_1_25_is_never_asked_to_delete_and_the_post_says_why() {
    // Un serveur 1.24 ne connait pas `deleteBlockers`.
    let server = server("1.24", empty_category(None), |_, _| None);
    let (store, vm) = connect(&server);
    assert_eq!(vm.selected_category().unwrap().delete_blockers, None);
    assert!(vm.shows_category_delete(), "le geste se voit, grise, avec la raison");
    assert!(!can(&vm.delete_category_command));
    assert_eq!(vm.delete_category_reason(), CATEGORY_DELETE_TOO_OLD_HINT);
    let refused = served(async move { store.delete_category(5).await }).unwrap_err();
    assert!(matches!(refused, Error::NotSupported(_)));
    assert_eq!(refused.to_string(), CATEGORY_DELETE_TOO_OLD);
    assert!(server.asked("DELETE").is_empty(), "jamais de route inconnue d'un serveur ancien");
}

#[test]
fn through_the_api_creation_posts_the_form_and_a_refusal_is_the_server_sentence() {
    let server = server("1.25", empty_category(Some(Vec::new())), |ask, shelves| {
        if ask.method != "POST" || ask.path != CATEGORIES {
            return None;
        }
        if ask.body.contains("\"VIDE\"") {
            return refusal(409, "opération refusée", "La catégorie VIDE existe déjà pour cette station.");
        }
        if ask.body.contains("\"bleu\"") {
            return refusal(400, "requête invalide", "Couleur : format #RRGGBB attendu (ex. #6C9CFF).");
        }
        let created = category(6, "JINGLES", "Jingles", ItemKind::Jingle, Some("#F59E0B"), None);
        let mut shelves = shelves.lock().unwrap();
        shelves.0.push(CategoryDto {
            delete_blockers: Some(Vec::new()),
            ..created.clone()
        });
        shelves.1.push(leaf(6, "JINGLES · Jingles"));
        ok(&created)
    });
    let (_store, vm) = connect(&server);
    let request = |code: &str| CategoryCreateRequest {
        code: code.to_owned(),
        ..CategoryCreateRequest::default()
    };

    let taken = CategoryCreateRequest {
        name: Some("Autre".to_owned()),
        ..request("VIDE")
    };
    assert_eq!(
        done!(vm.create_category(taken)).unwrap_err(),
        "La catégorie VIDE existe déjà pour cette station."
    );
    let badly_colored = CategoryCreateRequest {
        color: Some("bleu".to_owned()),
        ..request("JINGLES")
    };
    assert_eq!(
        done!(vm.create_category(badly_colored)).unwrap_err(),
        "Couleur : format #RRGGBB attendu (ex. #6C9CFF)."
    );
    let jingles = CategoryCreateRequest {
        name: Some("Jingles".to_owned()),
        kind: ItemKind::Jingle,
        color: Some("#F59E0B".to_owned()),
        ..request("JINGLES")
    };
    assert_eq!(done!(vm.create_category(jingles)).unwrap().id, 6);
    settle();
    let sent = server.asked("POST").pop().unwrap();
    for part in [
        r#""code":"JINGLES""#,
        r#""name":"Jingles""#,
        r#""kind":1"#,
        r##""color":"#F59E0B""##,
    ] {
        assert!(sent.body.contains(part), "{}", sent.body);
    }
    assert_eq!(
        vm.selected_category().unwrap().id,
        6,
        "les categories se relisent et la nouvelle est choisie"
    );
}

#[test]
fn a_server_older_than_1_14_cannot_create_and_the_post_says_why() {
    // `POST …/categories` y est inconnu : 404 sans corps.
    let store = ApiServer::new("1.13", |_| None).store();
    let request = CategoryCreateRequest {
        code: "X".to_owned(),
        ..CategoryCreateRequest::default()
    };
    let refused = served(async move { store.create_category(&request).await }).unwrap_err();
    assert!(matches!(refused, Error::NotSupported(_)));
    assert_eq!(refused.to_string(), CATEGORY_CREATE_TOO_OLD);
}
