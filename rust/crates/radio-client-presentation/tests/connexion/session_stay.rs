//! Sessions du poste (contrat 1.23) : « Rester connecté » et la reprise au demarrage, « Se déconnecter », le code du telephone redemande sur l'antenne ouverte.

use std::{cell::Cell, rc::Rc, sync::Arc};

use radio_client_presentation::{
    abstractions::start,
    services::ConfirmSeverity,
    shell::DialogRequestViewModel,
    view_models::{ConnectStep, ConnectViewModel},
};
use radio_contracts::{perm, totp_guide};
use url::Url;

use super::{
    harness::{Scratch, wait_until},
    rig::{GOOD_CODE, RENEWAL, Radio, Rig},
    site::{Server, call, enabled, press},
};

const SECOND: i64 = 1000;
const LOGIN: &str = "/api/auth/login";
const SESSION_CODE: &str = "/api/auth/totp/session";

/// Un poste qui a garde (ou non) sa session, avant son redemarrage.
fn first(site: Radio, stay_signed_in: bool) -> Rig {
    let rig = Rig::new(site, false);
    rig.sign_in(stay_signed_in);
    rig
}

/// Un poste a l'antenne en telecommande.
fn on_air(stay_signed_in: bool) -> Rig {
    let rig = first(Radio::with_sessions(), stay_signed_in);
    rig.open_air();
    rig
}

#[track_caller]
fn code(rig: &Rig, screen: &ConnectViewModel, code: &str) {
    screen.totp_code.set(code);
    rig.finish(&screen.submit_code_command);
}

// ------------------------------------------------------------------ rester connecte

#[test]
fn stay_signed_in_keeps_the_renewal_token_protected_and_the_next_start_opens_without_the_password() {
    let first = Rig::new(Radio::with_sessions(), false);
    assert!(!first.connect.stay_signed_in.get(), "décochée à la première connexion");
    first.sign_in(true);
    assert_eq!(
        first.kept().unwrap().renewal_token.as_deref(),
        Some(RENEWAL),
        "la session est gardée à côté de client.json"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let vault = std::fs::metadata(first.scratch.dir().join("session.dat")).unwrap();
        assert_eq!(vault.permissions().mode() & 0o777, 0o600);
    }
    let json = first.written_config();
    assert!(
        !json.contains(RENEWAL) && !json.contains("sessionToken"),
        "plus aucun jeton en clair dans client.json"
    );
    assert!(json.contains("\"staySignedIn\": true"), "la case reprend ce choix");

    // Le poste redemarre : la session reprend d'elle-meme, sans mot de passe ni code (dans les 2 heures).
    let second = first.restarted();
    assert!(second.connect.stay_signed_in.get());
    second.started("reprise au démarrage", || second.connect.is_authenticated.get());
    assert!(
        second.connect.status.get().contains("Session reprise sans mot de passe"),
        "{}",
        second.connect.status.get()
    );
    assert_eq!(second.server.site().resumes, [None], "aucun code demandé");
    assert_eq!(second.server.count(LOGIN), 1, "le mot de passe n'a servi qu'une fois");
    assert_eq!(second.connect.password.get(), "");
    assert!(second.kept().is_some(), "le même jeton reste gardé");
}

#[test]
fn issue_2_the_relaunched_post_resumes_by_itself_and_never_shows_the_password() {
    let second = first(Radio::with_sessions(), true).restarted();
    second.started("reprise au démarrage, sans geste", || second.connect.is_authenticated.get());
    let connect = &second.connect;
    assert!(!connect.show_credentials(), "ni mot de passe");
    assert!(!connect.show_code_entry(), "ni code dans les 2 heures");
    assert!(connect.has_stations(), "directement le choix de l'antenne");
    assert_eq!(
        connect.selected_station.get().unwrap().code,
        "RADIO",
        "la dernière antenne ouverte sur ce poste"
    );
    second.open_air();
    assert_eq!(second.shell().session.station_code, "RADIO");
    assert_eq!(second.server.site().resumes.len(), 1, "une seule reprise, au lancement");
    assert_eq!(second.server.count(LOGIN), 1);
}

#[test]
fn unchecked_keeps_nothing_and_the_next_start_asks_for_the_password() {
    let first = first(Radio::with_sessions(), false);
    assert!(first.kept().is_none());
    assert!(!first.written_config().contains("sessionToken"));
    let second = first.restarted();
    second.tick(10);
    second.started("rien à reprendre", || true);
    assert!(!second.connect.is_authenticated.get());
    assert!(second.server.site().resumes.is_empty());
    assert!(second.connect.show_credentials());
}

#[test]
fn a_server_that_refuses_remember_me_says_so_and_nothing_is_kept() {
    let site = Radio {
        remember_refused: true,
        ..Radio::with_sessions()
    };
    let rig = first(site, true);
    assert!(
        rig.connect.status.get().contains("ne permet pas de rester connecté"),
        "{}",
        rig.connect.status.get()
    );
    assert!(rig.kept().is_none());
}

#[test]
fn a_code_due_at_start_asks_for_the_code_never_for_the_password() {
    let first = first(Radio::with_sessions(), true);
    first.server.site().resume_needs_code = true;
    let second = first.restarted();
    let connect = &second.connect;
    second.started("reprise au démarrage, code dû", || connect.step.get() == ConnectStep::SessionCode);
    assert_eq!(connect.heading(), totp_guide::REVERIFY_TITLE);
    assert!(connect.show_code_entry());
    assert!(!connect.show_credentials(), "jamais le mot de passe");
    assert!(connect.show_code_back());
    assert_eq!(connect.code_back_label(), "Changer de compte");

    code(&second, connect, "000000");
    assert!(connect.show_code_error());
    assert_eq!(connect.status.get(), totp_guide::CODE_INVALID);
    code(&second, connect, GOOD_CODE);
    assert!(connect.is_authenticated.get(), "{}", connect.status.get());
    assert_eq!(
        second.server.site().resumes,
        [None, Some("000000".to_owned()), Some(GOOD_CODE.to_owned())]
    );
}

/// Le coffre se lit hors du fil d'interface (en C#, sur place) : ce que l'operateur fait pendant ce temps l'emporte.
#[test]
fn what_is_typed_while_the_vault_is_read_wins_over_the_kept_session() {
    let read = Rc::new(Cell::new(false));
    // Le coffre est parfois lu d'un trait : l'operateur n'a alors rien pu taper pendant la lecture, on recommence.
    let (first, connect) = (0..50)
        .find_map(|_| {
            let first = first(Radio::with_sessions(), true);
            first.stop();
            let connect = first.server.screen(&first.config, None);
            read.set(false);
            let (screen, told) = (connect.clone(), read.clone());
            start(async move {
                screen.start().await;
                told.set(true);
            });
            connect.stay_signed_in.set(false);
            connect.username.set("julie");
            connect.password.set("secret");
            if enabled(&connect.login_command) {
                return Some((first, connect));
            }
            wait_until("la reprise de la session", || read.get());
            None
        })
        .expect("le coffre est toujours lu avant la saisie");
    press(&connect.login_command);
    wait_until("la lecture du coffre", || read.get());
    wait_until("la réponse du serveur", || !connect.login_command.is_running());
    assert!(!connect.stay_signed_in.get());
    assert_eq!(
        connect.step.get(),
        ConnectStep::Code,
        "la connexion lancée à la main suit son cours"
    );
    assert!(first.server.site().resumes.is_empty());
}

#[test]
fn a_session_ended_on_the_server_is_forgotten_and_the_password_is_asked() {
    let first = first(Radio::with_sessions(), true);
    first.server.site().ended = true;
    let second = first.restarted();
    let connect = &second.connect;
    second.started("reprise au démarrage, jeton refusé", || !second.server.site().resumes.is_empty());
    assert!(!connect.is_authenticated.get());
    assert!(connect.status.get().contains("Session terminée"), "{}", connect.status.get());
    assert_eq!(connect.username.get(), "julie");
    assert!(second.kept().is_none(), "une session terminée est oubliée");
    assert!(connect.show_credentials(), "retour normal au mot de passe");
    assert!(!connect.show_code_entry());
}

#[test]
fn a_server_unreachable_at_start_says_so_and_keeps_the_session_for_the_next_start() {
    let first = first(Radio::with_sessions(), true);
    first.server.site().unreachable = true;
    let second = first.restarted();
    let connect = &second.connect;
    second.started("reprise au démarrage, serveur injoignable", || connect.has_error.get());
    assert!(!connect.is_authenticated.get());
    assert!(connect.show_server_error(), "{}", connect.status.get());
    assert!(connect.status.get().starts_with("Serveur injoignable"), "{}", connect.status.get());
    assert!(
        second.kept().is_some(),
        "un serveur injoignable ne termine pas la session : elle reste gardée"
    );
    assert_eq!(connect.username.get(), "julie");
    assert!(connect.show_credentials(), "le mot de passe reste possible");

    second.server.site().unreachable = false;
    let third = second.restarted();
    third.started("reprise au démarrage suivant", || third.connect.is_authenticated.get());
    assert_eq!(
        third.server.site().resumes.len(),
        1,
        "la reprise précédente n'a jamais atteint le serveur"
    );
    assert_eq!(third.server.count(LOGIN), 1, "jamais le mot de passe");
}

#[test]
fn against_an_older_server_only_the_bearer_is_kept_protected_and_follows_its_renewals() {
    let first = first(Radio::older(), true);
    assert!(first.connect.status.get().contains("plus ancien"), "{}", first.connect.status.get());
    let issued = || first.server.site().last_issued.clone();
    let kept = first.kept().unwrap();
    assert_eq!(kept.renewal_token, None);
    assert_eq!(kept.bearer_token, issued());
    // Un renouvellement : le coffre suit le jeton neuf.
    let api = first.live_client();
    call(async move { api.refresh().await }).unwrap();
    assert_ne!(kept.bearer_token, issued());
    first.config.remember_session_token(issued().as_deref());
    assert_eq!(first.kept().unwrap().bearer_token, issued());

    let second = first.restarted();
    second.started("reprise au démarrage, serveur plus ancien", || {
        second.connect.is_authenticated.get()
    });
    assert!(second.server.count("/api/auth/me") > 0, "reprise par le jeton porteur, comme avant");
    assert!(second.server.site().resumes.is_empty(), "ce serveur ne connaît pas la reprise");
}

#[test]
fn a_token_left_in_clear_by_an_older_post_moves_into_the_vault_and_leaves_client_json() {
    let (server, scratch) = (Server::new(Radio::older()), Rc::new(Scratch::new()));
    // Ce qu'un poste 0.4 ecrivait : le jeton en clair.
    let api = server.client(Url::parse("https://serveur.exemple:8443").unwrap(), None);
    let legacy = call(async move { api.login("julie", "secret", Some("STUDIO-1"), false).await })
        .unwrap()
        .token;
    let json = format!(
        r#"{{"configVersion":2,"serverUrl":"https://serveur.exemple:8443","lastUser":"julie","sessionToken":"{legacy}","airMode":"Remote"}}"#
    );
    std::fs::write(scratch.dir().join("client.json"), json).unwrap();

    let rig = Rig::on(&scratch, &server, false);
    rig.started("reprise au démarrage, jeton d'un ancien poste", || {
        rig.connect.is_authenticated.get()
    });
    assert!(rig.connect.stay_signed_in.get(), "il la gardait déjà");
    let json = rig.written_config();
    assert!(!json.contains(&legacy) && !json.contains("sessionToken"));
    assert_eq!(rig.kept().unwrap().bearer_token, Some(legacy));
}

// ------------------------------------------------------------------ code redemande, antenne ouverte

/// Le volet du code, ouvert de lui-meme sur l'antenne.
#[track_caller]
fn code_panel(rig: &Rig) -> Rc<ConnectViewModel> {
    let shell = rig.shell();
    assert!(shell.is_code_due.get());
    assert!(shell.show_code_due_banner());
    let screen = shell.reconnection.get().expect("le volet s'ouvre de lui-même");
    assert_eq!(screen.step.get(), ConnectStep::SessionCode);
    assert!(screen.show_code_entry());
    assert!(!screen.show_credentials());
    assert!(!rig.main().is_session_expired.get(), "rien n'expire");
    screen
}

#[test]
fn when_the_code_is_due_the_panel_asks_for_it_beside_the_air_and_the_code_brings_everything_back() {
    let rig = on_air(true);
    let shell = rig.shell();
    let due = rig.live_client().second_factor_due_utc().unwrap();
    rig.utc_now.set(due.add_ms(-180 * SECOND));
    rig.tick(30);
    assert!(!shell.is_code_due.get());
    assert!(
        rig.has_toast("Code de votre téléphone dans quelques minutes"),
        "prévenu cinq minutes avant"
    );
    assert!(!shell.is_reconnecting());

    rig.utc_now.set(due.add_ms(SECOND));
    rig.tick(30);
    let screen = code_panel(&rig);
    assert!(!screen.show_code_back(), "« Plus tard » suffit sur l'antenne ouverte");
    assert!(screen.show_session_code_waiting());

    // « Plus tard » : le bandeau reste, il rouvre le volet.
    press(&screen.cancel_reconnect_command);
    rig.tick(5);
    assert!(!shell.is_reconnecting());
    assert!(shell.show_code_due_banner());
    press(&shell.enter_code_command);
    let screen = code_panel(&rig);

    rig.server.site().due_after_code = Some(rig.utc_now.get().add_ms(7200 * SECOND));
    code(&rig, &screen, GOOD_CODE);
    assert_eq!(rig.server.count(SESSION_CODE), 1);
    assert_eq!(rig.server.count(LOGIN), 1, "jamais le mot de passe");
    assert!(!shell.is_reconnecting());
    rig.tick(30);
    assert!(!shell.is_code_due.get(), "l'échéance repart de deux heures");
    assert!(!shell.show_code_due_banner());
    assert!(rig.has_toast("Code accepté"));
}

/// Un geste que le serveur refuse tant que le code n'est pas donne.
#[track_caller]
fn refused_gesture(rig: &Rig) {
    rig.server.site().code_due = true;
    rig.gesture().expect_err("le geste est refusé");
    rig.tick(30);
}

#[test]
fn a_gesture_refused_for_the_code_opens_the_panel_even_before_the_announced_time() {
    let rig = on_air(false);
    refused_gesture(&rig);
    code_panel(&rig);
}

/// Changer d'antenne : client neuf sur le meme jeton, donc la meme session sur le serveur.
#[track_caller]
fn switch_antenna(rig: &Rig) {
    let before = rig.live_client();
    assert_eq!(rig.switch("RADIO"), None, "le changement aboutit");
    assert!(!Arc::ptr_eq(&rig.live_client(), &before), "la nouvelle antenne a son propre client");
}

#[test]
fn after_changing_antenna_the_code_is_still_asked_at_the_due_time_and_brings_every_gesture_back() {
    let rig = on_air(true);
    let due = rig.live_client().second_factor_due_utc();
    switch_antenna(&rig);
    let api = rig.live_client();
    assert!(api.server_has_sessions(), "même session, même serveur 1.23");
    assert_eq!(
        api.second_factor_due_utc(),
        due,
        "l'échéance de la session suit le changement d'antenne"
    );
    assert_eq!(api.second_factor_minutes(), Some(120));
    let shell = rig.shell();
    assert!(
        shell.session.server.enter_code.is_some(),
        "le volet du code reste possible sur la nouvelle antenne"
    );
    assert_eq!(
        rig.server.count("/api/auth/refresh"),
        0,
        "rien de plus demandé au serveur pour le savoir"
    );

    rig.utc_now.set(due.unwrap().add_ms(SECOND));
    rig.tick(30);
    let screen = code_panel(&rig);
    rig.server.site().due_after_code = Some(rig.utc_now.get().add_ms(7200 * SECOND));
    code(&rig, &screen, GOOD_CODE);
    assert_eq!(rig.server.count(SESSION_CODE), 1);
    assert_eq!(rig.server.count(LOGIN), 1, "jamais le mot de passe");
    rig.tick(30);
    assert!(!shell.is_code_due.get(), "l'échéance repart de deux heures");
    assert!(!shell.show_code_due_banner());
}

#[test]
fn after_changing_antenna_a_gesture_refused_for_the_code_opens_the_panel_instead_of_leaving_the_post_stuck() {
    let rig = on_air(false);
    switch_antenna(&rig);
    refused_gesture(&rig);
    code(&rig, &code_panel(&rig), GOOD_CODE);
    rig.gesture().expect("le geste se refait après le code");
}

#[test]
fn a_code_accepted_gives_the_rights_back_even_when_the_websocket_missed_the_change() {
    let rig = on_air(false);
    let session = rig.shell().session.clone();
    let full = session.access();
    assert!(full.can(perm::ANTENNE_PILOTER, Some("RADIO")), "le compte de test pilote");
    // Echeance passee : le message « access » du WebSocket a reduit la session aux lectures. Puis le socket se rouvre : le serveur ne redit les droits qu'a un
    // changement vu par la connexion ouverte, leur retour apres le code n'arrive donc jamais par lui.
    session.update_access(full.within(perm::KEPT_WHILE_CODE_DUE));
    assert!(!session.can(perm::ANTENNE_PILOTER));
    refused_gesture(&rig);
    code(&rig, &code_panel(&rig), GOOD_CODE);
    rig.tick(10);
    assert!(
        session.can(perm::ANTENNE_PILOTER),
        "le code rend à la session tous les droits du compte, sans attendre le WebSocket"
    );
    assert_eq!(session.access().fingerprint(), full.fingerprint());
}

// ------------------------------------------------------------------ se deconnecter

/// « Se déconnecter » : rend la confirmation, pas encore repondue.
#[track_caller]
fn sign_out(rig: &Rig) -> Rc<DialogRequestViewModel> {
    let command = rig.shell().antenna().unwrap().sign_out_command.clone();
    assert!(enabled(&command));
    press(&command);
    wait_until("une confirmation", || rig.dialogs.current.get().is_some());
    rig.dialogs.current.get().unwrap()
}

#[test]
fn signing_out_ends_the_session_on_the_server_forgets_it_here_and_comes_back_to_the_login_screen() {
    let rig = on_air(true);
    assert!(rig.kept().is_some());
    assert!(rig.shell().antenna().unwrap().can_sign_out(), "visible dans la barre de titre");
    let dialog = sign_out(&rig);
    assert_eq!(dialog.request.question, "Se déconnecter ?");
    assert!(dialog.request.detail.contains("Le serveur continue l'antenne"));
    press(&dialog.confirm_command);
    rig.until("retour à l'écran de connexion", || rig.root.is_connecting());

    {
        let site = rig.server.site();
        let [logout] = &site.logouts[..] else {
            panic!("{} fins de session", site.logouts.len())
        };
        assert!(logout.bearer.is_some(), "la session du jeton porteur");
        assert!(logout.body.contains(RENEWAL), "et celle du jeton de renouvellement");
    }
    let connect = &rig.connect;
    assert!(rig.kept().is_none(), "plus rien de gardé");
    assert!(!connect.is_authenticated.get());
    assert_eq!(connect.password.get(), "");
    assert!(connect.status.get().contains("le serveur continue l'antenne"));
    assert_eq!(rig.server.count("/control/release"), 0, "en télécommande, rien à rendre");
    assert!(connect.show_credentials());
}

#[test]
fn signing_out_after_a_resume_forgets_the_kept_session_and_the_next_start_asks_for_the_password() {
    let second = first(Radio::with_sessions(), true).restarted();
    second.started("reprise au démarrage", || second.connect.is_authenticated.get());
    second.open_air();
    press(&sign_out(&second).confirm_command);
    second.until("retour à l'écran de connexion", || second.root.is_connecting());
    second.tick(10);
    {
        let site = second.server.site();
        assert_eq!(site.logouts.len(), 1);
        assert!(
            site.logouts[0].body.contains(RENEWAL),
            "la session gardée se termine sur le serveur"
        );
        assert_eq!(site.resumes.len(), 1, "l'écran revenu ne reprend rien");
    }
    assert!(second.kept().is_none(), "plus rien de gardé");
    assert!(!second.connect.is_authenticated.get());
    assert!(second.connect.show_credentials());

    let third = second.restarted();
    third.tick(10);
    third.started("rien à reprendre", || true);
    assert!(!third.connect.is_authenticated.get());
    assert_eq!(third.server.site().resumes.len(), 1, "rien à reprendre au démarrage suivant");
    assert!(third.connect.show_credentials());
    assert_eq!(third.connect.username.get(), "julie", "compte prérempli");
}

#[test]
fn signing_out_in_studio_local_gives_the_air_back_to_the_server_first() {
    let rig = Rig::new(Radio::with_sessions(), true);
    rig.sign_in(false);
    rig.open_air();
    let shell = rig.shell();
    rig.until("le poste tient l'antenne", || shell.session.holds_air());
    let dialog = sign_out(&rig);
    assert!(dialog.request.question.contains("Rendre l'antenne de RADIO"));
    assert_eq!(dialog.request.verb, "Rendre l'antenne et se déconnecter");
    assert_eq!(dialog.request.severity, ConfirmSeverity::Destructive);

    // Rester connecte : rien ne bouge.
    press(&dialog.cancel_command);
    rig.tick(5);
    assert_eq!(rig.root.shell(), Some(shell));
    assert_eq!(rig.server.count("/control/release"), 0);

    press(&sign_out(&rig).confirm_command);
    rig.until("retour à l'écran de connexion", || rig.root.is_connecting());
    let paths = rig.server.paths();
    let release = paths
        .iter()
        .position(|path| path.ends_with("/control/release"))
        .expect("l'antenne est rendue au serveur");
    let logout = paths.iter().position(|path| path == "/api/auth/logout").unwrap();
    assert!(logout > release, "avant la fin de la session");
    assert!(rig.connect.status.get().contains("le serveur a repris l'antenne"));
}

/// Sans equivalent en C# : des semaines de changements d'antenne ne doivent rien laisser en memoire.
#[test]
fn changing_antenna_frees_the_one_that_was_open() {
    let rig = on_air(false);
    let (shell, api) = (rig.shell(), Arc::downgrade(&rig.live_client()));
    let old = Rc::downgrade(&shell);
    let main = Rc::downgrade(&shell.session.main);
    let session = Rc::downgrade(&shell.session);
    drop(shell);
    switch_antenna(&rig);
    rig.until("l'ancienne antenne est liberee", || {
        old.strong_count() + main.strong_count() + session.strong_count() == 0
    });
    // Le client de l'ancienne antenne ne reste que dans la liste du banc d'essai.
    rig.until("ses taches de fond sont finies", || api.strong_count() <= 1);
}
