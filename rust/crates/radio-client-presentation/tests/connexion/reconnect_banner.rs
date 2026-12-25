//! Session expiree avec l'antenne ouverte : un bandeau propose « Se reconnecter », l'ecran de connexion s'ouvre dans un volet a cote de l'antenne, et le jeton neuf
//! repart sur le client de l'antenne, sans fermer la session ni toucher a l'audio. Une session valide ne voit jamais ce bandeau.

use std::{cell::Cell, rc::Rc};

use radio_audio::TimeSpan;
use radio_client_presentation::{
    services::answered,
    shell::{ShellViewModel, shortcut_map},
    shortcuts::shortcut_catalog::parse_keys,
    view_models::{ConnectStep, ConnectViewModel},
};
use radio_contracts::{CuePointsDto, ItemKind, PlaylistEntryDto, api_error_codes, totp_guide};

use super::{
    harness::{DemoPost, Scratch, ms, wait},
    rig::{GOOD_CODE, RECOVERY_CODES, Radio, Rig},
    site::{call, enabled, press, token},
};

fn plain(studio_local: bool, playlist: Vec<PlaylistEntryDto>) -> Rig {
    let rig = Rig::new(
        Radio {
            playlist,
            ..Radio::plain()
        },
        studio_local,
    );
    rig.sign_in(false);
    rig.open_air();
    rig
}

/// « Se reconnecter » : le volet de l'antenne ouverte.
#[track_caller]
fn reconnect(rig: &Rig) -> Rc<ConnectViewModel> {
    press(&rig.main().reconnect_command);
    rig.tick(4);
    rig.shell().reconnection.get().expect("le volet s'ouvre")
}

#[track_caller]
fn password(rig: &Rig, connect: &ConnectViewModel, password: &str) {
    connect.password.set(password);
    rig.finish(&connect.login_command);
}

#[track_caller]
fn code(rig: &Rig, connect: &ConnectViewModel, code: &str) {
    connect.totp_code.set(code);
    rig.finish(&connect.submit_code_command);
}

#[test]
fn an_expired_session_reopens_with_the_password_and_the_code_without_closing_anything() {
    let rig = plain(false, Vec::new());
    let (shell, api) = (rig.shell(), rig.live_client());
    let old_token = token(&rig.config).unwrap();
    let closed = Rc::new(Cell::new(false));
    let told = closed.clone();
    shell.session.own(move || {
        told.set(true);
        answered(())
    });
    let is_same_shell = || rig.root.shell().as_ref() == Some(&shell);

    // Session valide : aucun bandeau.
    assert!(!shell.show_session_expired_banner());

    // Le serveur refuse le jeton : le bandeau, et rien d'autre ne bouge.
    {
        let mut site = rig.server.site();
        site.second_factor = Some(api_error_codes::TOTP_REQUIRED);
        site.recovery_codes_left = Some(7);
    }
    rig.expire_session();
    let main = rig.main();
    assert!(shell.show_session_expired_banner());
    assert_eq!(
        main.session_expired_text(),
        "Session expirée : reconnectez-vous pour reprendre la télécommande."
    );
    assert!(main.session_expired_detail().contains("l'antenne continue sur le serveur"));
    assert!(is_same_shell());

    // Le changement d'antenne reste refuse avec l'ancien jeton, et le dit : rien ne se ferme.
    assert!(rig.switch("ROCK").unwrap().contains("reconnectez-vous"));
    assert!(is_same_shell());
    assert!(!closed.get());

    // « Se reconnecter » : l'ecran s'ouvre dans son volet.
    let connect = reconnect(&rig);
    assert!(shell.is_reconnecting());
    assert!(connect.is_reconnect());
    assert_eq!(connect.heading(), "Reconnexion");
    assert_eq!(connect.username.get(), "julie");
    assert!(is_same_shell(), "la page de la fenetre reste la coquille");
    assert!(!connect.show_demo(), "pas de demonstration sur une antenne ouverte");
    assert!(connect.show_cancel_reconnect());

    // Changer d'antenne attend la fin de la reconnexion, et le dit : rien ne se ferme.
    rig.finish(&shell.antenna().unwrap().use_studio_command);
    assert!(rig.dialogs.current.get().is_none());
    let toasts = rig.toasts.items().to_vec();
    assert!(
        toasts
            .iter()
            .any(|t| t.message == "Antenne inchangée" && t.detail.as_ref().unwrap().contains("reconnexion"))
    );
    assert!(is_same_shell());

    // Mot de passe : le code est demande, sur le client de l'antenne.
    password(&rig, &connect, "secret");
    assert_eq!(connect.step.get(), ConnectStep::Code);
    assert_eq!(connect.password.get(), "", "oublie des cette etape");
    assert!(api.is_session_expired(), "pas de session avant le code");
    assert!(shell.show_session_expired_banner());

    // Mauvais code : ecrit sous le champ, l'ecran reste, l'ancien etat aussi.
    code(&rig, &connect, "000000");
    assert_eq!(connect.status.get(), totp_guide::CODE_INVALID);
    assert!(connect.show_code_error());
    assert!(api.is_session_expired());

    // Bon code : l'ecran se ferme, la session repart, sur la meme coquille et le meme client.
    let polls = rig.server.count("/encoders/status");
    code(&rig, &connect, GOOD_CODE);
    rig.until("l'ecran se ferme", || !shell.is_reconnecting());
    rig.until("la session est rouverte", || !main.is_session_expired.get());
    assert!(!shell.show_session_expired_banner());
    assert!(!api.is_session_expired());
    assert_eq!(
        api.token(),
        rig.server.site().last_issued,
        "le jeton neuf est sur le client de l'antenne"
    );
    let kept = token(&rig.config);
    assert_eq!(kept, api.token());
    assert_ne!(kept.as_deref(), Some(&*old_token));
    assert!(!rig.written_config().contains(&kept.unwrap()), "jamais en clair dans client.json");
    assert!(is_same_shell());
    assert!(!closed.get(), "la session n'a jamais ete fermee");
    assert_eq!(rig.shells_opened(), 1, "aucune antenne n'a ete rouverte");
    assert_eq!(rig.server.count("/control/release"), 0);
    rig.until("le sondage repart", || rig.server.count("/encoders/status") > polls);
    assert!(rig.has_toast("Session rouverte"), "l'operateur le lit");
    let left = totp_guide::recovery_left(7);
    assert!(
        rig.toasts.items().to_vec().iter().any(|toast| toast.message.starts_with(&left)),
        "le code de secours restant se dit aussi"
    );

    // Et le changement d'antenne repart sur le jeton neuf, sans repasser par l'ecran de connexion.
    let rock = shell
        .antenna()
        .unwrap()
        .all()
        .into_iter()
        .find(|chip| chip.code() == "ROCK")
        .unwrap();
    press(&rock.open);
    rig.until("l'autre antenne s'ouvre", || !is_same_shell());
    assert_eq!(rig.shell().session.station_code, "ROCK");
    assert_eq!(rig.shells_opened(), 2);
    assert!(closed.get(), "seul le changement d'antenne ferme l'ancienne session");
    assert!(!rig.shell().show_session_expired_banner());
}

#[test]
fn a_reset_account_goes_through_the_instructions_and_the_recovery_codes_with_the_antenna_open() {
    let rig = plain(false, Vec::new());
    let shell = rig.shell();
    rig.server.site().second_factor = Some(api_error_codes::TOTP_ENROLLMENT_REQUIRED);
    rig.expire_session();
    let connect = reconnect(&rig);
    password(&rig, &connect, "secret");
    assert_eq!(connect.step.get(), ConnectStep::Enroll);
    assert!(connect.show_enroll_step());
    assert!(connect.show_cancel_reconnect(), "on peut encore remettre a plus tard");

    code(&rig, &connect, GOOD_CODE);
    assert_eq!(connect.step.get(), ConnectStep::RecoveryCodes);
    rig.until("la session est deja rouverte", || !rig.main().is_session_expired.get());

    // Les codes ne se montrent qu'une fois : l'ecran reste, et on n'en sort pas sans les avoir vus.
    assert!(!shell.show_session_expired_banner());
    assert!(shell.is_reconnecting());
    assert!(!connect.show_cancel_reconnect());
    assert!(!enabled(&connect.cancel_reconnect_command));
    assert!(connect.recovery_codes_text.get().contains(RECOVERY_CODES[0]));

    // Changer d'antenne ferait perdre ces codes : refuse tant que le volet est ouvert.
    let rock = shell
        .antenna()
        .unwrap()
        .all()
        .into_iter()
        .find(|chip| chip.code() == "ROCK")
        .unwrap();
    rig.finish(&rock.open);
    assert_eq!(rig.root.shell().as_ref(), Some(&shell));
    assert_eq!(rig.shells_opened(), 1);
    assert_eq!(shell.reconnection.get(), Some(connect.clone()));

    rig.finish(&connect.finish_recovery_codes_command);
    assert!(!shell.is_reconnecting());
    assert_eq!(token(&rig.config), rig.live_client().token());
    assert_eq!(rig.root.shell(), Some(shell));
}

#[test]
fn later_keeps_the_banner_and_the_screen_can_be_opened_again() {
    let rig = plain(false, Vec::new());
    let (shell, main) = (rig.shell(), rig.main());
    rig.server.site().second_factor = Some(api_error_codes::TOTP_REQUIRED);
    rig.expire_session();

    let first = reconnect(&rig);
    press(&first.cancel_reconnect_command);
    assert!(!shell.is_reconnecting());
    assert!(shell.show_session_expired_banner(), "la session reste expiree");
    assert!(main.is_session_expired.get());

    // Sortie en plein code : le jeton court est oublie, et une nouvelle ouverture repart du mot de passe.
    let second = reconnect(&rig);
    assert_ne!(second, first);
    password(&rig, &second, "secret");
    assert_eq!(second.step.get(), ConnectStep::Code);
    press(&second.cancel_reconnect_command);
    rig.tick(3);
    assert!(!shell.is_reconnecting());
    assert_eq!(second.step.get(), ConnectStep::Credentials);

    let third = reconnect(&rig);
    assert_eq!(third.step.get(), ConnectStep::Credentials);
    assert!(third.status.get().starts_with("Session expirée"));

    // Reouverture sans mot de passe bon : refus ecrit, rien d'autre.
    password(&rig, &third, "mauvais");
    assert!(third.show_login_error());
    assert!(main.is_session_expired.get());
    assert_eq!(rig.root.shell(), Some(shell));
}

// ------------------------------------------------------------------ l'audio

/// Un poste qui tient l'antenne et joue « Titre long », une minute de son.
fn on_air() -> Rig {
    let sounds = Scratch::new();
    let file = sounds.dir().join("long.wav");
    // Du silence apres l'en-tete : un fichier creux, sans place sur le disque.
    std::fs::File::create(&file).unwrap().set_len(44 + 60 * 48_000 * 4).unwrap();
    let title = PlaylistEntryDto {
        id: 1,
        media_item_id: Some(11),
        kind: ItemKind::Music,
        title: "Titre long".to_owned(),
        artist: "Artiste".to_owned(),
        file_path: file.to_str().unwrap().to_owned(),
        duration_ms: 60_000,
        cues: CuePointsDto::default(),
        fade_out_ms: 2000,
        ..PlaylistEntryDto::default()
    };
    let rig = plain(true, vec![title]);
    let (session, main) = (rig.shell().session.clone(), rig.main());
    session.own(move || {
        drop(sounds);
        answered(())
    });
    rig.until("le poste prend l'antenne", || session.holds_air());
    rig.until("le titre part", || {
        main.has_current() && main.current_title() == "Titre long" && main.remaining.get() > TimeSpan::ZERO
    });
    rig
}

/// Le moteur joue vraiment : le temps restant descend.
#[track_caller]
fn plays_on(rig: &Rig) {
    let main = rig.main();
    let left = main.remaining.get();
    rig.until("le titre avance", || main.remaining.get() < left - ms(300));
    assert_eq!(main.current_title(), "Titre long");
    assert!(rig.shell().session.holds_air(), "ce poste tient toujours l'antenne");
}

#[track_caller]
fn give_back(shell: &ShellViewModel) {
    wait(shell.session.server.release_air.as_ref().unwrap()()).unwrap();
}

#[test]
fn in_studio_local_the_engine_keeps_playing_the_same_title_through_the_whole_reconnection() {
    let rig = on_air();
    let (shell, main) = (rig.shell(), rig.main());
    rig.server.site().second_factor = Some(api_error_codes::TOTP_REQUIRED);
    rig.expire_session();
    assert!(
        main.session_expired_detail()
            .contains("continue de jouer l'antenne en studio local")
    );

    // Pendant toute la reconnexion, le temps restant descend, sur le meme titre.
    let connect = reconnect(&rig);
    password(&rig, &connect, "secret");
    assert_eq!(connect.step.get(), ConnectStep::Code);
    plays_on(&rig);

    code(&rig, &connect, GOOD_CODE);
    rig.until("session rouverte", || !main.is_session_expired.get());
    plays_on(&rig);
    assert_eq!(rig.server.count("/control/release"), 0, "l'antenne n'a jamais ete rendue");
    assert_eq!(rig.server.count("/control/request"), 1, "ni reprise");
    assert_eq!(rig.root.shell().as_ref(), Some(&shell));
    assert_eq!(rig.shells_opened(), 1);
    give_back(&shell);
}

#[test]
fn with_the_screen_open_the_operator_keeps_the_antenna_at_hand() {
    let rig = on_air();
    let (shell, main) = (rig.shell(), rig.main());
    // Un STOP envoye avant le depart du player n'aurait rien a couper.
    plays_on(&rig);
    rig.expire_session();
    reconnect(&rig);
    assert_eq!(main.current_title(), "Titre long");

    // STOP repond, volet ouvert, et le volet reste.
    let shortcuts = shell.shortcuts();
    let stop = shortcut_map::find(&shortcuts, &parse_keys("F12").unwrap()).unwrap();
    assert!(stop.command.execute(&stop.parameter));
    rig.until("le titre s'arrete", || !main.has_current());
    assert!(shell.is_reconnecting());
    give_back(&shell);
}

// ------------------------------------------------------------------ une session valide ne voit jamais le bandeau

#[test]
fn a_demo_never_offers_to_reconnect_even_if_the_flag_is_raised() {
    let post = DemoPost::new();
    assert!(post.session.server.reconnect.is_none());
    assert!(!post.shell.show_session_expired_banner());
    post.main().is_session_expired.set(true);
    post.tick(2);
    assert!(!post.shell.show_session_expired_banner());
    assert!(!enabled(&post.main().reconnect_command));
}

#[test]
fn a_refusal_that_renewal_fixes_a_network_cut_or_a_server_error_never_show_the_banner() {
    let rig = plain(false, Vec::new());
    let (shell, main, api) = (rig.shell(), rig.main(), rig.live_client());
    let quiet = |what: &str| {
        rig.tick(5);
        assert!(!api.is_session_expired(), "{what}");
        assert!(!main.is_session_expired.get(), "{what}");
        assert!(!shell.show_session_expired_banner(), "{what}");
        assert!(!enabled(&main.reconnect_command), "{what}");
    };
    quiet("session qui vient de s'ouvrir");

    // Un 401 isole : le renouvellement passe, l'appel est rejoue, personne ne doit le voir.
    rig.server.site().refuse_once = true;
    rig.gesture().unwrap();
    quiet("401 repare par le renouvellement");

    // 401 et reseau coupe au renouvellement : on ne conclut pas sur une panne.
    {
        let mut site = rig.server.site();
        (site.refuse_once, site.refresh_cut) = (true, true);
    }
    let _ = rig.gesture();
    quiet("reseau coupe au renouvellement");
    rig.server.site().refresh_cut = false;

    // Serveur en erreur (503) au renouvellement : pas plus.
    rig.server.site().refresh_status = Some(503);
    let renewing = api.clone();
    let _ = call(async move { renewing.refresh().await });
    quiet("serveur en erreur au renouvellement");
}
