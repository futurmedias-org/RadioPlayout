//! Les messages du second facteur, tels que le poste les écrit et que le serveur les envoie (`ConnectSecondFactorScreenTests`).

use radio_contracts::json::{from_str, to_string};
use radio_contracts::*;

#[test]
fn the_generated_json_context_alone_handles_the_second_factor_messages() {
    // Requetes du poste.
    let verify = TotpVerifyRequest {
        challenge: "c".into(),
        code: "123456".into(),
        client_name: Some("poste".into()),
        remember: None,
    };
    assert_eq!(
        to_string(&verify).unwrap(),
        r#"{"challenge":"c","code":"123456","clientName":"poste"}"#
    );
    assert_eq!(
        to_string(&TotpEnrollRequest { challenge: "c".into() }).unwrap(),
        r#"{"challenge":"c"}"#
    );
    let confirm = TotpEnrollConfirmRequest {
        challenge: "c".into(),
        code: "1".into(),
        client_name: Some("p".into()),
        remember: None,
    };
    assert_eq!(to_string(&confirm).unwrap(), r#"{"challenge":"c","code":"1","clientName":"p"}"#);

    // Reponses du serveur, telles qu'il les ecrit (camelCase).
    let enrollment: TotpEnrollmentDto = from_str(
        r#"{"issuer":"Radio Playout","account":"julie","secret":"ABC","otpAuthUri":"otpauth://x","qrRows":["10","01"],"digits":6,"periodSeconds":30}"#,
    )
    .unwrap();
    assert_eq!((enrollment.qr_rows.join("/"), enrollment.period_seconds), ("10/01".into(), 30));
    let error: ApiErrorDto =
        from_str(r#"{"error":"code requis","detail":null,"serverContract":"1.20","code":"totp_required","challenge":"c"}"#).unwrap();
    assert_eq!(error.challenge.as_deref(), Some("c"));
    let login = r#"{"token":"t","expiresUtc":"2026-11-06T12:00:00Z","user":{"id":1,"username":"julie","displayName":"Julie","role":1,"isEnabled":true,"allowedStations":[],"lastLoginUtc":null},"stations":[],"serverContract":"1.20","serverVersion":"x","recoveryCodesLeft":9}"#;
    assert_eq!(from_str::<LoginResponse>(login).unwrap().recovery_codes_left, Some(9));
    let confirm: TotpEnrollConfirmResponse = from_str(&format!(r#"{{"login":{login},"recoveryCodes":["A","B"]}}"#)).unwrap();
    assert_eq!(
        (confirm.recovery_codes.join(","), confirm.login.token.as_str()),
        ("A,B".into(), "t")
    );
}
