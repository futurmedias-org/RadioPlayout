//! Le second facteur a l'ecran : ce que chaque etape montre et cache. Le deroulement lui-meme est dans `connect_second_factor`.

use radio_client_presentation::view_models::{ConnectStep, ConnectViewModel};
use radio_contracts::{
    ApiErrorDto, LoginResponse, TotpEnrollConfirmRequest, TotpEnrollConfirmResponse, TotpEnrollRequest, TotpEnrollmentDto,
    TotpVerifyRequest, api_error_codes, contract_version, json, totp_guide,
};

use super::{
    connect_second_factor::{Bench, GOOD_CODE, RECOVERY, submit},
    site::{enabled, press, run},
};

/// L'ecran apres le mot de passe, et ses textes : ni jargon ni numero de contrat.
fn after_password(next: &'static str) -> (Bench, std::rc::Rc<ConnectViewModel>) {
    let bench = Bench::new(Some(next));
    let vm = bench.screen();
    run(&vm.login_command);
    for text in [
        vm.heading().to_owned(),
        vm.subheading(),
        vm.info_text(),
        vm.status.get(),
        vm.second_factor_account(),
    ] {
        assert!(!text.contains("TOTP"), "pas de jargon a l'ecran : {text}");
        assert!(!text.contains(&contract_version::full()), "pas de numero de contrat : {text}");
    }
    assert!(!vm.show_demo(), "une seule chose a faire");
    assert!(!vm.show_credentials());
    (bench, vm)
}

#[test]
fn first_connection_walks_through_the_instructions_the_qr_code_and_the_recovery_codes() {
    let (_bench, vm) = after_password(api_error_codes::TOTP_ENROLLMENT_REQUIRED);
    assert_eq!(vm.step.get(), ConnectStep::Enroll);
    assert!(vm.show_enroll_step());
    assert!(vm.show_code_entry());
    assert!(!vm.show_code_step());
    assert_eq!(vm.enrollment_key(), "ABCD EFGH IJKL MNOP QRST");
    assert!(!enabled(&vm.submit_code_command), "pas de code saisi");

    submit(&vm, "000000");
    assert!(vm.show_code_error());
    assert_eq!(vm.status.get(), totp_guide::ENROLL_INVALID);

    // Bon code : les codes de secours, la session n'est pas encore ouverte a l'ecran.
    submit(&vm, GOOD_CODE);
    assert_eq!(vm.step.get(), ConnectStep::RecoveryCodes);
    assert!(!vm.show_enroll_step());
    assert!(!vm.show_code_entry());
    assert!(vm.show_recovery_step());
    let codes = vm.recovery_codes_text.get();
    assert!(codes.contains(RECOVERY) && codes.contains("AAAA-BBBB-CCCC-DDDD"));
    assert_eq!(vm.heading(), totp_guide::RECOVERY_TITLE);

    // On entre : le choix de l'antenne, comme toute connexion.
    run(&vm.finish_recovery_codes_command);
    assert!(vm.is_authenticated.get());
    assert!(vm.has_stations());
    assert!(!vm.show_recovery_step());
}

#[test]
fn later_connections_ask_the_code_with_the_focus_in_the_field_and_enter_validates() {
    let (_bench, vm) = after_password(api_error_codes::TOTP_REQUIRED);
    assert_eq!(vm.step.get(), ConnectStep::Code);
    assert_eq!(vm.heading(), totp_guide::CODE_TITLE);
    assert!(vm.show_code_step());
    assert!(vm.show_code_entry());
    assert!(!vm.show_enroll_step());

    // Mauvais code : erreur sous le champ, champ vide.
    submit(&vm, "000000");
    assert_eq!(vm.status.get(), totp_guide::CODE_INVALID);
    assert_eq!(vm.totp_code.get(), "");
    assert!(vm.show_code_error());

    // Bon code : on entre.
    submit(&vm, GOOD_CODE);
    assert!(vm.is_authenticated.get(), "{}", vm.status.get());
    assert!(vm.has_stations());
}

#[test]
fn back_returns_to_the_password_screen() {
    let (_bench, vm) = after_password(api_error_codes::TOTP_REQUIRED);
    assert!(vm.show_code_back());
    press(&vm.cancel_second_factor_command);
    assert!(vm.show_credentials());
    assert!(vm.show_demo());
    assert!(!vm.show_code_entry());
    assert_eq!(vm.heading(), "Radio Playout");
}

#[test]
fn the_generated_json_context_alone_handles_the_second_factor_messages() {
    // Requetes du poste.
    let verify = TotpVerifyRequest {
        challenge: "c".to_owned(),
        code: "123456".to_owned(),
        client_name: Some("poste".to_owned()),
        remember: None,
    };
    assert_eq!(
        json::WEB.to_string(&verify).unwrap(),
        r#"{"challenge":"c","code":"123456","clientName":"poste"}"#
    );
    let enroll = TotpEnrollRequest { challenge: "c".to_owned() };
    assert_eq!(json::WEB.to_string(&enroll).unwrap(), r#"{"challenge":"c"}"#);
    let confirm = TotpEnrollConfirmRequest {
        challenge: "c".to_owned(),
        code: "1".to_owned(),
        client_name: Some("p".to_owned()),
        remember: None,
    };
    assert_eq!(
        json::WEB.to_string(&confirm).unwrap(),
        r#"{"challenge":"c","code":"1","clientName":"p"}"#
    );

    // Reponses du serveur, telles qu'il les ecrit.
    let enrollment: TotpEnrollmentDto = json::WEB
        .from_str(
            r#"{"issuer":"Radio Playout","account":"julie","secret":"ABC","otpAuthUri":"otpauth://x","qrRows":["10","01"],"digits":6,"periodSeconds":30}"#,
        )
        .unwrap();
    assert_eq!(enrollment.qr_rows, ["10", "01"]);
    assert_eq!(enrollment.period_seconds, 30);
    let error: ApiErrorDto = json::WEB
        .from_str(r#"{"error":"code requis","detail":null,"serverContract":"1.20","code":"totp_required","challenge":"c"}"#)
        .unwrap();
    assert_eq!(error.challenge.as_deref(), Some("c"));
    let login = r#"{"token":"t","expiresUtc":"2026-11-06T12:00:00Z","user":{"id":1,"username":"julie","displayName":"Julie","role":1,"isEnabled":true,"allowedStations":[],"lastLoginUtc":null},"stations":[],"serverContract":"1.20","serverVersion":"x","recoveryCodesLeft":9}"#;
    assert_eq!(json::WEB.from_str::<LoginResponse>(login).unwrap().recovery_codes_left, Some(9));
    let confirm: TotpEnrollConfirmResponse = json::WEB
        .from_str(&format!(r#"{{"login":{login},"recoveryCodes":["A","B"]}}"#))
        .unwrap();
    assert_eq!(confirm.recovery_codes, ["A", "B"]);
    assert_eq!(confirm.login.token, "t");
}
