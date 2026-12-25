//! Le second facteur a l'ecran de connexion (contrat 1.20) : mot de passe puis code, enrolement a la premiere connexion, code de secours, etape expiree, reconnexion
//! antenne ouverte, reprise de session sans code. Le mot de passe est oublie des le passage au code ; rien n'est conserve avant la session.

use std::{cell::Cell, rc::Rc, sync::Arc};

use radio_client_core::{
    ApiError, SharedConfig,
    api::{api_client::ApiClient, transport::HttpResponse},
};
use radio_client_presentation::view_models::{ConnectStep, ConnectViewModel};
use radio_contracts::{
    ApiErrorDto, DateTime, LoginRequest, LoginResponse, ServerHealthDto, ServerInfoDto, StationSummaryDto, TotpEnrollConfirmRequest,
    TotpEnrollConfirmResponse, TotpEnrollRequest, TotpEnrollmentDto, TotpVerifyRequest, UserDto, UserRole, api_error_codes,
    contract_version, totp_guide,
};
use url::Url;

use super::{
    fake_api::{Answer, ok, with_status},
    harness::{Scratch, wait},
    site::{Ask, Server, Site, call, enabled, keep, press, refusal, run, token, web},
};

const CHALLENGE: &str = "jeton-court";
pub(super) const GOOD_CODE: &str = "123456";
pub(super) const RECOVERY: &str = "7KQ2-M9XA-4TPF-H3ZC";

/// Ce que le serveur attend apres le mot de passe (`next`), l'etape expiree, les refus.
#[derive(Default)]
pub(super) struct Totp {
    next: Option<&'static str>,
    challenge_expired: bool,
    refuse_all_429: bool,
    already_used: bool,
    no_key: bool,
    serial: u32,
}

fn user() -> UserDto {
    UserDto {
        id: 1,
        username: "julie".to_owned(),
        display_name: "Julie".to_owned(),
        role: UserRole::Host,
        is_enabled: true,
        allowed_stations: vec!["RADIO".to_owned()],
        ..UserDto::default()
    }
}

fn stations() -> Vec<StationSummaryDto> {
    vec![StationSummaryDto {
        id: 1,
        code: "RADIO".to_owned(),
        name: "Ma radio".to_owned(),
        time_zone: "Europe/Paris".to_owned(),
        is_enabled: true,
        media_count: 10,
        ..StationSummaryDto::default()
    }]
}

impl Totp {
    fn session(&mut self) -> LoginResponse {
        self.serial += 1;
        LoginResponse {
            token: format!("jeton-{}", self.serial),
            expires_utc: DateTime::utc_now().add_ms(12 * 3_600_000),
            user: user(),
            stations: stations(),
            server_contract: contract_version::full(),
            server_version: "1.0-test".to_owned(),
            ..LoginResponse::default()
        }
    }

    fn refused(&self, challenge: &str, code: &str) -> Option<Answer> {
        if self.challenge_expired || challenge != CHALLENGE {
            refusal(
                401,
                "étape expirée",
                Some(totp_guide::CHALLENGE_EXPIRED),
                Some(api_error_codes::TOTP_CHALLENGE_EXPIRED),
            )
        } else if self.refuse_all_429 {
            refusal(429, "trop de tentatives", Some("réessayez dans 15 min"), None)
        } else if self.already_used {
            refusal(
                401,
                "code déjà utilisé",
                Some(totp_guide::CODE_REPLAYED),
                Some(api_error_codes::TOTP_REPLAYED),
            )
        } else if matches!(code, GOOD_CODE | RECOVERY) {
            None
        } else {
            refusal(
                401,
                "code refusé",
                Some(totp_guide::CODE_INVALID),
                Some(api_error_codes::TOTP_INVALID),
            )
        }
    }
}

impl Site for Totp {
    fn answer(&mut self, ask: &Ask) -> Option<Answer> {
        match ask.path() {
            "/api/health" => ok(&ServerHealthDto {
                status: "Ok".to_owned(),
                ..ServerHealthDto::default()
            }),
            "/api/version" => ok(&ServerInfoDto {
                version: "1.0-test".to_owned(),
                contract: contract_version::full(),
                ..ServerInfoDto::default()
            }),
            "/api/auth/login" => match self.next {
                _ if ask.read::<LoginRequest>().password != "secret" => refusal(401, "identifiants refusés", None, None),
                None => ok(&self.session()),
                Some(next) => with_status(
                    403,
                    &ApiErrorDto {
                        error: "code requis".to_owned(),
                        detail: Some("détail".to_owned()),
                        server_contract: Some(contract_version::full()),
                        code: Some(next.to_owned()),
                        challenge: Some(CHALLENGE.to_owned()),
                        ..ApiErrorDto::default()
                    },
                ),
            },
            "/api/auth/totp/enroll" => {
                assert_eq!(ask.read::<TotpEnrollRequest>().challenge, CHALLENGE);
                if self.no_key {
                    let code = api_error_codes::TOTP_KEY_UNAVAILABLE;
                    return refusal(503, "enrôlement impossible", Some(totp_guide::KEY_UNAVAILABLE), Some(code));
                }
                ok(&TotpEnrollmentDto {
                    issuer: totp_guide::ISSUER.to_owned(),
                    account: "julie".to_owned(),
                    secret: "ABCDEFGHIJKLMNOPQRST".to_owned(),
                    otp_auth_uri: "otpauth://totp/x".to_owned(),
                    qr_rows: ["101", "010", "101"].map(str::to_owned).to_vec(),
                    digits: 6,
                    period_seconds: 30,
                })
            }
            "/api/auth/totp/enroll/confirm" => {
                let confirm: TotpEnrollConfirmRequest = ask.read();
                self.refused(&confirm.challenge, &confirm.code).or_else(|| {
                    ok(&TotpEnrollConfirmResponse {
                        login: self.session(),
                        recovery_codes: vec![RECOVERY.to_owned(), "AAAA-BBBB-CCCC-DDDD".to_owned()],
                    })
                })
            }
            "/api/auth/totp/verify" => {
                let verify: TotpVerifyRequest = ask.read();
                self.refused(&verify.challenge, &verify.code).or_else(|| {
                    ok(&LoginResponse {
                        recovery_codes_left: (verify.code == RECOVERY).then_some(9),
                        ..self.session()
                    })
                })
            }
            "/api/auth/me" if ask.bearer.as_ref().is_some_and(|t| t.starts_with("jeton-")) => {
                let me = format!(r#"{{"user":{},"stations":{}}}"#, web(&user()), web(&stations()));
                Some(Ok(HttpResponse::json(200, me)))
            }
            "/api/auth/refresh" if ask.bearer.is_some() => ok(&self.session()),
            "/api/auth/me" | "/api/auth/refresh" => refusal(401, "jeton refusé", None, None),
            _ => refusal(404, "inconnu", None, None),
        }
    }
}

pub(super) struct Bench {
    _scratch: Scratch,
    pub(super) config: SharedConfig,
    server: Arc<Server<Totp>>,
}

impl Bench {
    pub(super) fn new(next: Option<&'static str>) -> Self {
        let scratch = Scratch::new();
        let config = scratch.config();
        config.update(|c| c.server_url = "https://serveur:8443".to_owned());
        Self {
            config,
            _scratch: scratch,
            server: Server::new(Totp { next, ..Totp::default() }),
        }
    }

    pub(super) fn screen(&self) -> Rc<ConnectViewModel> {
        let vm = self.server.screen(&self.config, None);
        vm.username.set("julie");
        vm.password.set("secret");
        vm
    }

    fn token(&self) -> Option<String> {
        token(&self.config)
    }

    /// Antenne ouverte par « julie », puis ce que le serveur attendra a la reconnexion.
    fn live(next: &'static str) -> (Self, Arc<ApiClient>) {
        let bench = Self::new(None);
        let live = bench.server.client(Url::parse("https://serveur:8443").unwrap(), None);
        let client = live.clone();
        call(async move { client.login("julie", "secret", Some("ESSAI"), false).await }).unwrap();
        bench.server.site().next = Some(next);
        (bench, live)
    }

    /// L'ecran de reconnexion, et le nombre de sessions rouvertes.
    fn reconnect(&self, live: &Arc<ApiClient>) -> (Rc<ConnectViewModel>, Rc<Cell<u32>>) {
        let vm = ConnectViewModel::for_reconnect(&self.config, live.clone(), None);
        let reconnected = Rc::new(Cell::new(0));
        let count = reconnected.clone();
        vm.reconnected.subscribe(move |()| count.set(count.get() + 1)).forever();
        vm.password.set("secret");
        (vm, reconnected)
    }
}

pub(super) fn submit(vm: &ConnectViewModel, code: &str) {
    vm.totp_code.set(code);
    run(&vm.submit_code_command);
}

fn no_error(vm: &ConnectViewModel) {
    assert!(!vm.has_error.get(), "{}", vm.status.get());
}

#[test]
fn a_server_without_second_factor_logs_in_as_before() {
    let bench = Bench::new(None);
    let vm = bench.screen();
    run(&vm.login_command);
    no_error(&vm);
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    assert!(vm.is_authenticated.get());
    assert!(bench.token().is_some_and(|t| !t.is_empty()));
    assert!(!bench.server.paths().iter().any(|p| p.contains("/totp/")));
}

#[test]
fn password_then_code_opens_the_session_and_nothing_is_kept_before() {
    let bench = Bench::new(Some(api_error_codes::TOTP_REQUIRED));
    let vm = bench.screen();
    run(&vm.login_command);

    no_error(&vm);
    assert_eq!(vm.step.get(), ConnectStep::Code);
    assert_eq!(vm.password.get(), "", "le mot de passe est oublie des le passage au code");
    assert!(!vm.is_authenticated.get());
    assert_eq!(bench.token(), None);
    assert!(!vm.show_credentials());
    assert!(vm.is_second_factor_step());
    assert!(vm.show_code_entry());
    assert_eq!(vm.heading(), totp_guide::CODE_TITLE);
    assert!(vm.second_factor_account().contains("julie"));
    assert!(!enabled(&vm.submit_code_command), "pas de code saisi");

    submit(&vm, "000000");
    assert!(vm.show_code_error());
    assert_eq!(vm.status.get(), totp_guide::CODE_INVALID);
    assert_eq!(vm.totp_code.get(), "", "on ressaisit un code frais");
    assert!(!vm.is_authenticated.get());
    assert_eq!(vm.step.get(), ConnectStep::Code);

    vm.totp_code.set(GOOD_CODE);
    assert!(enabled(&vm.submit_code_command));
    run(&vm.submit_code_command);
    no_error(&vm);
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    assert!(vm.is_authenticated.get());
    assert_eq!(vm.totp_code.get(), "");
    assert!(bench.token().unwrap().starts_with("jeton-"));
    assert_eq!(vm.stations().len(), 1);
    let asks = bench.server.asks();
    let verify = asks.iter().find(|ask| ask.path() == "/api/auth/totp/verify").unwrap();
    assert_eq!(verify.bearer, None, "le jeton court va dans le corps, jamais comme jeton porteur");
}

#[test]
fn first_connection_shows_the_instructions_then_the_recovery_codes_then_enters() {
    let bench = Bench::new(Some(api_error_codes::TOTP_ENROLLMENT_REQUIRED));
    let vm = bench.screen();
    run(&vm.login_command);

    assert_eq!(vm.step.get(), ConnectStep::Enroll);
    assert_eq!(vm.password.get(), "");
    assert!(!vm.is_authenticated.get());
    assert_eq!(vm.heading(), totp_guide::ENROLL_TITLE);
    assert_eq!(vm.qr_rows().unwrap(), ["101", "010", "101"]);
    assert_eq!(vm.enrollment_key(), "ABCD EFGH IJKL MNOP QRST");
    assert!(vm.enrollment_account().contains("julie"));
    assert_eq!(bench.token(), None);

    submit(&vm, "000000");
    assert_eq!(
        vm.status.get(),
        totp_guide::ENROLL_INVALID,
        "le conseil parle de l'heure du telephone"
    );
    assert!(vm.show_code_error());
    assert_eq!(vm.step.get(), ConnectStep::Enroll);
    assert!(vm.qr_rows().is_some(), "le QR code reste a l'ecran");

    submit(&vm, GOOD_CODE);
    no_error(&vm);
    assert_eq!(vm.step.get(), ConnectStep::RecoveryCodes);
    assert!(vm.recovery_codes_text.get().contains(RECOVERY));
    assert_eq!(vm.heading(), totp_guide::RECOVERY_TITLE);
    assert_eq!(
        (vm.qr_rows(), vm.enrollment_key()),
        (None, String::new()),
        "la cle ne reste pas en memoire"
    );
    assert!(!vm.is_authenticated.get(), "on n'entre qu'apres avoir vu les codes");
    assert_eq!(bench.token(), None);

    run(&vm.finish_recovery_codes_command);
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    assert!(vm.is_authenticated.get());
    assert_eq!(vm.recovery_codes_text.get(), "", "les codes de secours ne restent pas en memoire");
    assert!(bench.token().unwrap().starts_with("jeton-"));
}

#[test]
fn a_server_without_encryption_key_says_so_under_the_password_and_opens_nothing() {
    let bench = Bench::new(Some(api_error_codes::TOTP_ENROLLMENT_REQUIRED));
    bench.server.site().no_key = true;
    let vm = bench.screen();
    run(&vm.login_command);
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    assert!(vm.show_login_error());
    assert_eq!(vm.status.get(), totp_guide::KEY_UNAVAILABLE);
    assert!(!vm.is_authenticated.get());
    assert_eq!(bench.token(), None);
}

#[test]
fn a_recovery_code_enters_and_says_what_is_left() {
    let bench = Bench::new(Some(api_error_codes::TOTP_REQUIRED));
    let vm = bench.screen();
    run(&vm.login_command);
    submit(&vm, RECOVERY);
    assert!(vm.is_authenticated.get());
    assert!(vm.info_text().contains("Il vous en reste 9"), "{}", vm.info_text());
}

#[test]
fn replay_and_throttling_are_written_under_the_code() {
    let bench = Bench::new(Some(api_error_codes::TOTP_REQUIRED));
    let vm = bench.screen();
    run(&vm.login_command);

    bench.server.site().already_used = true;
    submit(&vm, GOOD_CODE);
    assert_eq!(vm.status.get(), totp_guide::CODE_REPLAYED);
    assert!(vm.show_code_error());
    bench.server.site().already_used = false;

    bench.server.site().refuse_all_429 = true;
    submit(&vm, GOOD_CODE);
    assert!(vm.show_code_error());
    assert!(vm.status.get().contains("réessayez dans 15 min"), "{}", vm.status.get());
    assert_eq!(vm.step.get(), ConnectStep::Code);
}

#[test]
fn an_expired_step_goes_back_to_the_password_and_says_why() {
    let bench = Bench::new(Some(api_error_codes::TOTP_REQUIRED));
    let vm = bench.screen();
    run(&vm.login_command);
    bench.server.site().challenge_expired = true;
    submit(&vm, GOOD_CODE);
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    assert!(vm.show_credentials());
    assert!(vm.show_login_error());
    assert_eq!(vm.status.get(), totp_guide::CHALLENGE_EXPIRED);
    assert_eq!(vm.totp_code.get(), "");
}

#[test]
fn back_returns_to_the_password_and_forgets_the_step() {
    let bench = Bench::new(Some(api_error_codes::TOTP_ENROLLMENT_REQUIRED));
    let vm = bench.screen();
    run(&vm.login_command);
    press(&vm.cancel_second_factor_command);
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    assert_eq!(vm.qr_rows(), None);
    assert!(!vm.has_error.get());
    vm.password.set("secret");
    bench.server.site().next = Some(api_error_codes::TOTP_REQUIRED);
    run(&vm.login_command);
    assert_eq!(vm.step.get(), ConnectStep::Code, "on repart proprement");
}

#[test]
fn a_client_that_cannot_show_the_second_factor_says_what_to_do() {
    let bench = Bench::new(Some(api_error_codes::TOTP_REQUIRED));
    let vm = bench.screen();
    vm.supports_second_factor.set(false);
    run(&vm.login_command);
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    assert!(vm.show_login_error());
    assert!(vm.status.get().contains("code à 6 chiffres"));
    assert!(!vm.is_authenticated.get());
}

#[test]
fn session_resume_and_renewal_never_ask_a_code() {
    let bench = Bench::new(Some(api_error_codes::TOTP_REQUIRED));
    keep(&bench.config, "jeton-conserve");
    let vm = bench.screen();
    let screen = vm.clone();
    wait(async move { screen.try_resume().await });
    no_error(&vm);
    assert!(vm.is_authenticated.get(), "le jeton conserve suffit");
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    let paths = bench.server.paths();
    assert!(!paths.iter().any(|p| p == "/api/auth/login" || p.contains("/totp/")), "{paths:?}");
}

// ---- reconnexion, antenne ouverte

#[test]
fn reconnecting_with_the_antenna_open_takes_the_code_on_the_live_client() {
    let (bench, live) = Bench::live(api_error_codes::TOTP_REQUIRED);
    let (vm, reconnected) = bench.reconnect(&live);
    run(&vm.login_command);

    assert_eq!(vm.step.get(), ConnectStep::Code);
    assert_eq!(vm.heading(), totp_guide::CODE_TITLE);
    assert_eq!(vm.password.get(), "");
    assert_eq!(reconnected.get(), 0);
    let before = live.token();

    submit(&vm, "000000");
    assert!(vm.show_code_error());
    assert_eq!(reconnected.get(), 0, "pas de reprise sans le bon code");
    assert_eq!(live.token(), before);

    submit(&vm, GOOD_CODE);
    assert_eq!(reconnected.get(), 1);
    no_error(&vm);
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    assert_ne!(live.token(), before, "le jeton neuf remplace l'ancien sur le client de l'antenne");
    assert_eq!(bench.token(), live.token());
    assert_eq!(bench.server.paths().last().unwrap(), "/api/auth/totp/verify");
}

#[test]
fn going_back_during_a_reconnection_leaves_the_live_client_usable() {
    let (bench, live) = Bench::live(api_error_codes::TOTP_REQUIRED);
    let (vm, _) = bench.reconnect(&live);
    run(&vm.login_command);
    press(&vm.cancel_second_factor_command);
    assert_eq!(vm.step.get(), ConnectStep::Credentials);
    assert!(vm.is_reconnect());
    // Le client de l'antenne n'est pas libere par le retour : il repart avec un nouvel essai.
    vm.password.set("secret");
    run(&vm.login_command);
    submit(&vm, GOOD_CODE);
    no_error(&vm);
    assert_eq!(bench.token(), live.token());
}

#[test]
fn reconnecting_an_account_that_was_reset_goes_through_the_enrollment_on_the_live_client() {
    let (bench, live) = Bench::live(api_error_codes::TOTP_ENROLLMENT_REQUIRED);
    let (vm, reconnected) = bench.reconnect(&live);
    run(&vm.login_command);
    assert_eq!(vm.step.get(), ConnectStep::Enroll);
    submit(&vm, GOOD_CODE);
    assert_eq!(vm.step.get(), ConnectStep::RecoveryCodes);
    assert_eq!(reconnected.get(), 0, "on voit d'abord les codes de secours");
    run(&vm.finish_recovery_codes_command);
    assert_eq!(reconnected.get(), 1);
    assert_eq!(bench.token(), live.token());
}

#[test]
fn a_refresh_keeps_working_on_a_session_opened_with_a_code() {
    let bench = Bench::new(Some(api_error_codes::TOTP_REQUIRED));
    let vm = bench.screen();
    run(&vm.login_command);
    submit(&vm, GOOD_CODE);

    let api = bench.server.client(Url::parse("https://serveur:8443").unwrap(), None);
    let client = api.clone();
    assert!(call(async move { client.resume("jeton-1").await }).unwrap());
    let renewed = call(async move { api.refresh().await }).unwrap();
    assert!(renewed.token.starts_with("jeton-"));
}

#[test]
fn the_second_factor_is_recognised_only_with_its_code_and_its_challenge() {
    let recognised = |status, code: Option<&str>, challenge: Option<&str>| {
        let error = ApiErrorDto {
            error: "x".to_owned(),
            code: code.map(str::to_owned),
            challenge: challenge.map(str::to_owned),
            ..ApiErrorDto::default()
        };
        ApiError::new(status, Some(error), "").is_second_factor_required()
    };
    assert!(recognised(403, Some(api_error_codes::TOTP_REQUIRED), Some("c")));
    assert!(recognised(403, Some(api_error_codes::TOTP_ENROLLMENT_REQUIRED), Some("c")));
    assert!(!recognised(403, Some(api_error_codes::TOTP_REQUIRED), None));
    assert!(!recognised(403, None, None));
    assert!(!recognised(401, Some(api_error_codes::TOTP_REQUIRED), Some("c")));
}
