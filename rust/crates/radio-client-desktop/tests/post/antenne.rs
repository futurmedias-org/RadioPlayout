//! Ecrans Antenne et Cartoucheur a la souris : lignes qui se glissent ou disent pourquoi elles restent, cases qui se remplissent, bandeaux a leur place.

use std::rc::Rc;

use radio_client_presentation::{
    shell::{Severity, ToastShow},
    view_models::{ItemStatus, ItemTiming, PlaylistItemViewModel},
};
use radio_ui::{
    tree::ElementId,
    value::{Point, Rect},
};

use crate::harness::{Post, screen};

type Line = Rc<PlaylistItemViewModel>;

/// Une ligne qui peut encore se glisser.
fn free_lines(post: &Post) -> Vec<Line> {
    let main = post.main();
    let is_free = |line: &Line| {
        line.status.get() == ItemStatus::Queued
            && line.timing.get() == ItemTiming::Normal
            && !line.is_in_screen()
            && main.can_move_item(line)
    };
    main.playlist.to_vec().into_iter().filter(is_free).collect()
}

fn position(post: &Post, line: &Line) -> usize {
    post.main()
        .playlist
        .to_vec()
        .iter()
        .position(|other| Rc::ptr_eq(other, line))
        .unwrap()
}

fn playlist(post: &Post) -> ElementId {
    post.window().named("PlaylistList")
}

#[test]
fn a_dragged_line_lands_where_the_bar_shows() {
    let post = Post::demo();
    let (window, list) = (post.window(), playlist(&post));
    let lines = free_lines(&post);
    let (mover, target) = (lines[lines.len() - 1].clone(), lines[lines.len() - 3].clone());
    let to = window.at(window.row(list, &target), 0.5, 0.1);
    window.drag(window.at(window.row(list, &mover), 0.5, 0.5), to);
    post.tick(1);
    assert_eq!(window.drop_marks(list), [(position(&post, &target), "dropbefore")]);
    window.release(to);
    post.tick(3);
    assert_eq!(position(&post, &mover) + 1, position(&post, &target));
    assert!(window.drop_marks(list).is_empty());

    // Échap annule : rien ne bouge.
    let before: Vec<_> = post.main().playlist.to_vec().iter().map(|line| line.id).collect();
    let to = window.at(window.row(list, &lines[lines.len() - 2]), 0.5, 0.9);
    window.drag(window.at(window.row(list, &mover), 0.5, 0.5), to);
    post.tick(1);
    window.key("Escape");
    window.release(to);
    post.tick(3);
    assert_eq!(post.main().playlist.to_vec().iter().map(|line| line.id).collect::<Vec<_>>(), before);
}

#[test]
fn trying_to_drag_a_hard_time_line_says_why() {
    let post = Post::demo();
    let (window, list) = (post.window(), playlist(&post));
    let lines = post.main().playlist.to_vec();
    let hard = lines
        .iter()
        .find(|line| line.status.get() == ItemStatus::Queued && line.timing.get() == ItemTiming::Hard)
        .unwrap();
    let from = window.at(window.row(list, hard), 0.5, 0.8);
    let to = Point::new(from.x, from.y + 20.0);
    window.drag(from, to);
    window.release(to);
    post.tick(3);
    let toasts = post.toasts();
    assert!(
        toasts.iter().any(|text| text.contains(&hard.title) && text.contains("heure fixe")),
        "{toasts:?}"
    );
}

#[test]
fn four_toasts_never_cover_the_transport_nor_the_decks() {
    for (width, height) in [(1280, 720), (1600, 900)] {
        let post = Post::demo_in(Rc::default(), vec![screen(0, width, height)]);
        let window = post.window();
        window.move_to(0, 0, f64::from(width), f64::from(height));
        post.tick(5);
        for number in 1..=4 {
            let text = format!("Bandeau {number} : une information d'antenne assez longue pour tenir sur deux lignes dans le bandeau");
            post.host
                .toasts
                .show(&text, if number % 2 == 0 { Severity::Warning } else { Severity::Error }, None);
        }
        post.tick(3);
        let layer = window.view("ToastLayer").expect("les bandeaux sont affichés");
        let tree = window.tree.borrow();
        let toasts = tree.window_bounds(layer);
        assert!(toasts.height > 0.0);
        let root = tree.root().unwrap();
        let protected: Vec<_> = radio_client_desktop::views::descendants(&tree, root)
            .filter(|id| {
                let is_button = tree.has_class(*id, "deckstop") || tree.has_class(*id, "deckfade");
                tree.is_effectively_visible(*id) && (is_button || tree.element(*id).name.as_deref() == Some("MicButton"))
            })
            .map(|id| tree.window_bounds(id))
            .collect();
        assert!(protected.len() > 1);
        for area in protected {
            assert!(!overlap(toasts, area), "{width} : {area:?} sous {toasts:?}");
        }
    }
}

fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// L'antenne ouvre l'editeur de cue sur la ligne choisie ; ses touches ne touchent pas l'antenne.
#[test]
fn ctrl_e_opens_the_cue_editor_where_space_never_plays_next() {
    use radio_client_presentation::editors::CueEditorScreenViewModel;
    let post = Post::demo();
    let (window, main) = (post.window(), post.main());
    let line = main
        .playlist
        .to_vec()
        .into_iter()
        .find(|line| line.status.get() == ItemStatus::Queued)
        .unwrap();
    main.selected_item.set(Some(line.clone()));
    post.tick(1);
    window.key("Ctrl+E");
    let screen: Rc<CueEditorScreenViewModel> = post.shell().screen("cue").unwrap();
    post.wait("l'éditeur", |_| {
        screen.editor.get().is_some_and(|editor| editor.duration_ms.get() > 0)
    });
    post.tick(10);
    assert_eq!(post.shell().current_screen().unwrap().base().key, "cue");
    assert_eq!(window.focused_name().as_deref(), Some("Wave"), "les touches vont à l'éditeur");
    let editor = screen.editor.get().unwrap();
    assert_eq!(editor.title.get(), line.title);
    post.assert_views_are_whole();

    // Le curseur a 30 s, puis N : la fin d'intro s'y pose.
    editor.seek(30_000);
    window.key("N");
    post.tick(1);
    assert_eq!(editor.intro_end_ms(), Some(30_000));
    window.key("Shift+Right");
    assert_eq!(editor.playhead_ms.get(), 31_000);
    window.key("S");
    assert_eq!(editor.segue_ms(), Some(31_000));
    window.key("Ctrl+Z");
    post.tick(1);
    assert_ne!(editor.segue_ms(), Some(31_000));

    // Un champ de temps du tableau avance : Échap remet la valeur, Entrée valide.
    editor.show_advanced.set(true);
    post.tick(3);
    let field = {
        let tree = window.tree.borrow();
        let root = tree.root().unwrap();
        radio_client_desktop::views::descendants(&tree, root)
            .find(|id| tree.is_a(*id, radio_ui::registry::types::TEXT_BOX) && tree.is_effectively_visible(*id))
            .expect("un champ de temps")
    };
    let shown = window.text(field);
    window.focus(field);
    window.write("n'importe quoi");
    window.key("Escape");
    post.tick(2);
    assert_eq!(window.text(field), shown);
    assert_eq!(window.focused_name().as_deref(), Some("Wave"));

    // Échap demande : des marqueurs ne sont pas enregistres.
    window.key("Escape");
    post.tick(2);
    let dialog = post.host.dialogs.current.get().expect("une question");
    assert_eq!(dialog.verb(), "Fermer sans enregistrer");
    dialog.cancel_command.execute(&radio_ui::value::Value::Null);
    post.tick(2);
    window.key("Ctrl+S");
    post.wait("l'enregistrement", |_| !editor.is_dirty.get());
    window.key("Enter");
    post.wait("le retour à l'antenne", |post| {
        post.shell().current_screen().unwrap().base().key == "antenne"
    });
    assert!(!screen.has_content());
}

#[test]
fn ctrl_shift_x_opens_the_mix_editor_and_its_keys_move_the_handles() {
    use radio_client_presentation::editors::MixEditorScreenViewModel;
    use radio_ui::instruments::MixHandle;
    let post = Post::demo();
    let (window, main) = (post.window(), post.main());
    let line = main
        .playlist
        .to_vec()
        .into_iter()
        .find(|line| line.status.get() == ItemStatus::Queued)
        .unwrap();
    main.selected_item.set(Some(line));
    post.tick(1);
    window.key("Ctrl+Shift+X");
    let screen: Rc<MixEditorScreenViewModel> = post.shell().screen("mix").unwrap();
    post.wait("l'éditeur", |_| screen.editor.get().is_some_and(|editor| editor.is_loaded.get()));
    post.tick(5);
    assert_eq!(window.focused_name().as_deref(), Some("Timeline"));
    post.assert_views_are_whole();
    let mix = screen.editor.get().unwrap();
    let segue = mix.segue_ms();
    window.key("Shift+Right");
    assert_eq!(mix.segue_ms(), segue + 1000);
    window.key("D3");
    assert_eq!(mix.selected_handle.get(), MixHandle::PrevFadeEnd);
    window.key("Ctrl+Z");
    post.tick(1);
    window.key("Escape");
    post.tick(3);
    assert_eq!(post.shell().current_screen().unwrap().base().key, "antenne");
}

/// Les lignes de la mediatheque attrapees passent au cartoucheur par le rail, et une case vide les prend.
#[test]
fn a_row_of_the_library_drops_on_an_empty_cart_through_the_rail() {
    use radio_client_presentation::library::MediaLibraryScreenViewModel;
    let post = Post::demo();
    let window = post.window();
    post.shell().navigate("mediatheque");
    let library: Rc<MediaLibraryScreenViewModel> = post.shell().screen("mediatheque").unwrap();
    post.wait("la médiathèque", |_| !library.browser.items.is_empty());
    post.tick(5);
    let row = library
        .browser
        .items
        .to_vec()
        .into_iter()
        .find(|row| !row.is_missing() && !row.is_disabled())
        .unwrap();
    let from = window.at(window.row(window.named("Grid"), &row), 0.4, 0.5);
    let rail = {
        let shell = post.shell();
        let entry = shell
            .navigation
            .to_vec()
            .into_iter()
            .find(|entry| entry.key == "cartoucheur")
            .unwrap();
        window.at(window.showing(&entry), 0.5, 0.5)
    };
    window.drag(from, rail);
    post.tick(1);
    assert!(library.is_dragging_rows.get());
    // Le rail attend un vrai moment : la souris reste dessus, tremble un peu.
    for step in 0..100 {
        window.move_mouse(Point::new(rail.x + f64::from(step % 2), rail.y));
        post.tick(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        post.shell().current_screen().unwrap().base().key,
        "cartoucheur",
        "le rail ouvre l'écran visé"
    );
    let page = post.main().cartwall.right.selected_page().unwrap();
    let cell = page.cells.to_vec().into_iter().find(|cell| !cell.has_content.get()).unwrap();
    let to = window.at(window.showing(&cell), 0.5, 0.5);
    window.move_mouse(to);
    post.tick(1);
    window.release(to);
    post.wait("la case remplie", |_| cell.has_content.get());
    post.tick(2);
    assert_eq!(cell.label.get(), row.title());
    assert!(!library.is_dragging_rows.get());
}

/// Le voice track entre deux lignes, mene a Espace, puis la voix posee sur une ligne : prises simulees, sans micro.
#[test]
fn ctrl_t_records_a_voice_track_and_a_voice_over_with_the_keyboard() {
    use radio_client_presentation::editors::VoiceTrackScreenViewModel;
    let post = Post::demo();
    let (window, main) = (post.window(), post.main());
    let line = free_lines(&post).remove(0);
    main.selected_item.set(Some(line.clone()));
    post.tick(1);
    window.key("Ctrl+T");
    let screen: Rc<VoiceTrackScreenViewModel> = post.shell().screen("voicetrack").unwrap();
    post.wait("l'écran", |_| screen.track.get().is_some());
    post.tick(5);
    assert!(window.shows("VoiceTrackScreenView") && screen.is_simulated.get());
    post.assert_views_are_whole();
    let track = screen.track.get().unwrap();
    // L'ecoute de A, le micro, B sous la voix, puis la fin.
    for key in ["Space", "Space", "Space", "F12"] {
        window.key(key);
        for _ in 0..15 {
            post.tick(2);
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    assert!(track.is_done());
    post.assert_views_are_whole();
    let before = main.playlist.len();
    window.key("Ctrl+S");
    post.wait("la voix dans la playlist", |_| main.playlist.len() == before + 1);
    post.tick(3);
    assert_eq!(post.shell().current_screen().unwrap().base().key, "antenne");

    main.selected_item.set(Some(line));
    main.open_voice_over_command.execute(&radio_ui::value::Value::Null);
    post.wait("l'écran", |_| screen.over.get().is_some());
    post.tick(5);
    window.key("M");
    for _ in 0..15 {
        post.tick(2);
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    post.assert_views_are_whole();
    assert!(screen.over.get().unwrap().is_recording());
    window.key("F12");
    post.wait("la fin de la prise", |_| screen.over.get().unwrap().is_done());
    post.tick(3);
    window.key("Escape");
    post.tick(3);
    let dialog = post.host.dialogs.current.get().expect("une question");
    dialog.confirm_command.execute(&radio_ui::value::Value::Null);
    post.wait("le retour à l'antenne", |post| {
        post.shell().current_screen().unwrap().base().key == "antenne"
    });
}

#[test]
fn what_is_on_air_stays_right_after_a_return_to_the_antenna() {
    let post = Post::demo();
    let window = post.window();
    let shown = || {
        let title = window.named("OnAirTitle");
        (window.text(title), post.main().current_title())
    };
    for screen in ["aide", "antenne", "aide"] {
        post.shell().navigate(screen);
        post.tick(10);
    }
    post.shell().navigate("antenne");
    post.tick(3);
    window.key("Ctrl+D2");
    window.key("Space");
    post.tick(20);
    post.shell().navigate("aide");
    post.tick(5);
    let (shown, playing) = shown();
    assert_eq!(shown, playing);
    // Le bandeau est mis en page pour ce titre, et non pour celui d'avant son absence.
    let title = window.named("OnAirTitle");
    let width = window.tree.borrow().window_bounds(title).width;
    window.tree.borrow_mut().invalidate_all();
    post.tick(2);
    assert_eq!(window.tree.borrow().window_bounds(title).width, width);
}

#[test]
fn after_a_resume_the_playlist_goes_to_the_title_on_air() {
    let post = Post::demo_in(Rc::default(), vec![screen(0, 1280, 720)]);
    let (window, main) = (post.window(), post.main());
    window.move_to(0, 0, 1280.0, 720.0);
    post.tick(5);
    let lines = main.playlist.to_vec();
    let (first, last) = (lines[0].clone(), lines[lines.len() - 1].clone());
    let is_seen = |line: &Line| {
        let list = playlist(&post);
        let tree = window.tree.borrow();
        let index = position(&post, line);
        let frame = tree.window_bounds(list);
        tree.container_at(list, index).is_some_and(|row| {
            let row = tree.window_bounds(row);
            row.y >= frame.y - 1.0 && row.y + row.height <= frame.y + frame.height + 1.0
        })
    };
    assert!(is_seen(&first) && !is_seen(&last));
    main.line_to_show.set(Some(last.clone()));
    post.tick(3);
    assert!(is_seen(&last));
    assert!(main.line_to_show.get().is_none());

    // Reprise pendant que l'operateur est ailleurs : la liste y va a son retour.
    post.shell().navigate("aide");
    post.tick(5);
    main.line_to_show.set(Some(first.clone()));
    post.tick(5);
    post.shell().navigate("antenne");
    post.tick(5);
    assert!(is_seen(&first));
    assert!(main.line_to_show.get().is_none());
}

#[test]
fn a_silent_sound_card_is_said_and_stays_in_the_band() {
    let post = Post::demo();
    let window = post.window();
    let is_shown = |text: &str| window.texts().iter().any(|shown| shown == text);
    let lost = || Some("Antenne : « Carte 1 » ne répond plus.".to_owned());
    post.host.show_audio_alert(lost());
    post.host.show_audio_alert(lost());
    post.tick(3);
    let toasts = post.toasts();
    assert_eq!(
        toasts.iter().filter(|text| text.contains("Sortie son coupée")).count(),
        1,
        "{toasts:?}"
    );
    assert!(is_shown("SORTIE SON COUPÉE"), "{:?}", window.texts());
    post.host.show_audio_alert(None);
    post.tick(3);
    assert!(!is_shown("SORTIE SON COUPÉE"));
}
