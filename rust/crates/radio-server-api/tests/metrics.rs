//! Export Prometheus (ADR-0052) : le format, le port dedie, la sortie reelle d'une station a l'antenne, plusieurs stations, et le tableau de bord livre qui n'emploie
//! que des metriques exportees. Portage de `Api/MetricsExportTests.cs` et de la partie sans helm de `Hosting/MetricsChartTests.cs`.

mod common;

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::TimeDelta;
use common::prometheus::{AIRCHECK_S3_FAMILIES, ALL_FAMILIES, Families, parse};
use common::station::{Bench, Setup, eventually, seed_station, station_options, tone};
use common::{Http, JWT_SECRET, TestDatabase, context, options, port_of, sql};
use radio_audio::FfmpegDecoderFactory;
use radio_contracts::{DateTime, IncidentDto, contract_version};
use radio_server_api::hosting::{StationHost, StationHostManager, StationHosting, StationHostingOptions, StationStarter};
use radio_server_api::metrics::{KNOWN_INCIDENT_KINDS, MetricsOptions, PrometheusExposition};
use radio_server_api::{ApiError, ApiOptions, ApiServer};
use radio_server_core::encoders::HouseIcecastOptions;
use radio_server_core::grid_time::floor_hour;
use radio_server_core::secours::SecoursCoverage;
use radio_server_core::{CoreError, ListenerCount};
use radio_server_data::{DbProvider, EncoderProfileRow, LogHourRow, MediaItem, RadioDb};
use radio_server_encoders::diagnostics::MiniIcecastServer;
use radio_server_encoders::processing::SignalRouterOptions;
use tokio::net::TcpListener;

// ------------------------------------------------------------------ format

#[test]
fn label_values_escape_backslash_quote_and_newline_and_nothing_else() {
    let mut x = PrometheusExposition::default();
    x.gauge("radio_test", "aide", 1.0, &[("encoder", "a\\b\"c\nd é è")]);
    x.gauge("radio_test", "aide", 2.0, &[("encoder", "a\rb")]);
    let text = x.render();
    assert!(text.contains("radio_test{encoder=\"a\\\\b\\\"c\\nd é è\"} 1\n"), "{text}");
    let families = parse(&text).unwrap();
    assert_eq!(families.value("radio_test", &[("encoder", "a\\b\"c\nd é è")]), Some(1.0));
    assert_eq!(
        families.value("radio_test", &[("encoder", "a b")]),
        Some(2.0),
        "\\r n'a pas d'echappement valide"
    );
}

#[test]
fn samples_of_a_family_stay_together_behind_one_help_and_one_type() {
    let mut x = PrometheusExposition::default();
    x.gauge("radio_a", "aide a", 1.0, &[("station", "A")]);
    x.gauge("radio_b", "a\\b\nc\"d", 2.0, &[("station", "A")]);
    x.gauge("radio_a", "aide a", 3.0, &[("station", "B")]);
    x.gauge("radio_a", "aide a", 9.0, &[("station", "B")]);
    x.counter("radio_c_total", "aide c", 4.0, &[]);
    let text = x.render();
    let expected = "# HELP radio_a aide a\n# TYPE radio_a gauge\nradio_a{station=\"A\"} 1\nradio_a{station=\"B\"} 3\n# HELP radio_b a\\\\b\\nc\"d\n# TYPE radio_b \
                    gauge\nradio_b{station=\"A\"} 2\n# HELP radio_c_total aide c\n# TYPE radio_c_total counter\nradio_c_total 4\n";
    assert_eq!(text, expected);
    assert_eq!(parse(&text).unwrap().0.len(), 3);
}

#[test]
fn values_use_the_invariant_format() {
    for (value, expected) in [
        (f64::NAN, "NaN"),
        (f64::INFINITY, "+Inf"),
        (f64::NEG_INFINITY, "-Inf"),
        (1.5, "1.5"),
        (-200.0, "-200"),
    ] {
        let mut x = PrometheusExposition::default();
        x.gauge("radio_a", "aide", value, &[]);
        assert!(x.render().ends_with(&format!("\nradio_a {expected}\n")));
    }
}

#[test]
fn the_test_parser_refuses_a_bad_exposition() {
    let gauge = "# HELP radio_a a\n# TYPE radio_a gauge\n";
    for (text, reason) in [
        (String::new(), "vide"),
        ("radio_a 1\n".into(), "sans HELP ni TYPE"),
        (format!("{gauge}radio_a 1"), "pas de saut de ligne final"),
        (format!("{gauge}radio_a{{x=\"a\\t\"}} 1\n"), "echappement invalide"),
        (format!("{gauge}radio_a 1\nradio_a 2\n"), "serie en double"),
        (format!("{gauge}radio_a 1,5\n"), "virgule decimale"),
        (
            "# HELP radio_a a\n# TYPE radio_a counter\nradio_a 1\n".into(),
            "compteur sans _total",
        ),
        (
            "# HELP radio_a_total a\n# TYPE radio_a_total gauge\nradio_a_total 1\n".into(),
            "jauge en _total",
        ),
        (
            "# HELP radio_a_hours a\n# TYPE radio_a_hours gauge\nradio_a_hours 1\n".into(),
            "unite",
        ),
        (
            format!("{gauge}radio_a 1\n# HELP radio_b b\n# TYPE radio_b gauge\nradio_b 1\n{gauge}"),
            "famille en deux morceaux",
        ),
        (format!("{gauge}radio_a{{é=\"1\"}} 1\n"), "nom d'etiquette invalide"),
        (format!("{gauge}\nradio_a 1\n"), "ligne vide"),
    ] {
        assert!(parse(&text).is_err(), "{reason}");
    }
}

// ------------------------------------------------------------------ port

async fn free_port() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    listener.local_addr().unwrap().port()
}

async fn api(database: &TestDatabase, change: impl FnOnce(&mut ApiOptions)) -> ApiServer {
    let mut options = options();
    change(&mut options);
    ApiServer::start(options, context(&database.db)).await.unwrap()
}

async fn scrape(port: u16) -> String {
    let answer = Http::on(port, false).get("/metrics").await;
    assert_eq!(answer.status, 200);
    answer.text()
}

async fn families(port: u16) -> Families {
    parse(&scrape(port).await).unwrap()
}

#[tokio::test]
async fn port_zero_opens_nothing_and_metrics_is_not_an_api_route() {
    let database = TestDatabase::new().await;
    let probe = free_port().await;
    let api = api(&database, |o| o.probe_port = probe).await;
    assert!(api.metrics().is_none(), "aucun exportateur, aucun ecouteur");
    assert_eq!(Http::new(&api).get("/metrics").await.status, 404);
    assert_eq!(Http::on(probe, false).get("/metrics").await.status, 404);
    api.stop().await;
}

#[tokio::test]
async fn the_metrics_port_serves_only_metrics_and_no_other_port_serves_it() {
    let database = TestDatabase::new().await;
    let (port, probe) = (free_port().await, free_port().await);
    let api = api(&database, |o| (o.probe_port, o.metrics_port) = (probe, port)).await;
    let http = Http::on(port, false);

    let ok = http.with("Accept-Encoding", "gzip, br").get("/metrics").await;
    assert_eq!(ok.status, 200);
    assert_eq!(ok.header("content-type"), Some("text/plain; version=0.0.4; charset=utf-8"));
    assert_eq!(ok.header("cache-control"), Some("no-store"));
    assert_eq!(ok.header("content-length"), Some(ok.body.len().to_string().as_str()));
    assert_eq!(ok.header("content-encoding"), None);
    let f = parse(&ok.text()).unwrap();
    let version = [("version", "test"), ("contract", &contract_version::full())];
    assert_eq!(f.value("radio_server_info", &version), Some(1.0));
    assert!(f.value("radio_server_uptime_seconds", &[]).unwrap() >= 0.0);

    // Le processus, pour de vrai.
    assert!(f.value("process_resident_memory_bytes", &[]).unwrap() > 1e6);
    assert!(f.value("process_num_threads", &[]).unwrap() >= 1.0);
    assert!(f.value("process_cpu_seconds_total", &[]).unwrap() >= 0.0);
    let started = f.value("process_start_time_seconds", &[]).unwrap();
    let now = DateTime::utc_now().to_utc().timestamp() as f64;
    assert!((now - 3600.0..=now + 2.0).contains(&started), "{started} {now}");

    let head = http.send("HEAD", "/metrics", "", "").await;
    assert_eq!((head.status, head.body.len()), (200, 0));
    let post = http.send("POST", "/metrics", "", "").await;
    assert_eq!((post.status, post.header("allow")), (405, Some("GET, HEAD")));
    for path in [
        "/",
        "/metrics/",
        "/metricsx",
        "/api/version",
        "/api/health",
        "/healthz/live",
        "/healthz/ready",
        "/admin",
        "/updates/RELEASES",
    ] {
        assert_eq!(http.get(path).await.status, 404, "{path}");
    }

    let main = Http::new(&api);
    assert_eq!(main.get("/metrics").await.status, 404, "l'API n'expose jamais les metriques");
    assert_eq!(main.get("/api/version").await.status, 200);
    assert_eq!(Http::on(probe, false).get("/metrics").await.status, 404);
    api.stop().await;
}

#[tokio::test]
async fn an_unusable_metrics_port_never_stops_the_api() {
    let database = TestDatabase::new().await;
    // Port deja pris par un autre programme.
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let taken = taken.local_addr().map(|a| (a.port(), taken)).unwrap();
    let first = api(&database, |o| o.metrics_port = taken.0).await;
    assert!(first.metrics().is_none());
    assert_eq!(Http::new(&first).get("/api/version").await.status, 200);
    first.stop().await;

    // Meme port que les sondes, ou que l'API : l'export s'efface, le reste repond.
    let shared = free_port().await;
    let probes = api(&database, |o| (o.probe_port, o.metrics_port) = (shared, shared)).await;
    assert!(probes.metrics().is_none());
    assert_eq!(Http::on(shared, false).get("/healthz/live").await.status, 200);
    probes.stop().await;
    let shared = free_port().await;
    let same = api(&database, |o| (o.port, o.metrics_port) = (shared, shared)).await;
    assert!(same.metrics().is_none());
    assert_eq!(Http::new(&same).get("/api/version").await.status, 200);
    same.stop().await;
}

// ------------------------------------------------------------------ une station a l'antenne

const ENCODER_PASSWORD: &str = "mot-de-passe-du-flux-a-ne-jamais-voir";
const SPECIAL_ENCODER: &str = "sortie \"studio\" \\ sud";
const MEDIA_TITLE: &str = "TITRE-A-NE-JAMAIS-VOIR";
const MEDIA_ARTIST: &str = "ARTISTE-A-NE-JAMAIS-VOIR";
const MEDIA_PATH: &str = "/chemin/a/ne/jamais/voir/fichier.flac";
const MOUNT: &str = "/point-de-montage-a-ne-jamais-voir";
const RADIO: (&str, &str) = ("station", "RADIO");

const UP: u8 = 0;
const DOWN: u8 = 1;
const HUNG: u8 = 2;

struct Station {
    bench: Bench,
    port: u16,
    _icecast: MiniIcecastServer,
    /// Etat de la base lue par l'export : [`UP`], [`DOWN`] ou [`HUNG`].
    database: Arc<AtomicU8>,
    /// Un serveur MariaDB qui accepte et ne repond jamais ; ferme, il refuse.
    silent: Arc<Mutex<Option<std::net::TcpListener>>>,
}

fn house(icecast: &MiniIcecastServer) -> HouseIcecastOptions {
    HouseIcecastOptions {
        port: icecast.port().into(),
        source_password: Some("hackme".into()),
        public_url: Some("https://flux.example.org".into()),
        ..HouseIcecastOptions::new("127.0.0.1")
    }
}

/// `None` sans ffmpeg.
async fn station(change: impl FnOnce(&mut MetricsOptions)) -> Option<Station> {
    let Some(ffmpeg) = FfmpegDecoderFactory::locate() else {
        eprintln!("test ignore : ffmpeg introuvable");
        return None;
    };
    let icecast = MiniIcecastServer::new(0, "source", "hackme");
    icecast.start().unwrap();
    let mut setup = Setup::new().await;
    let db = setup.database.db.clone();

    // Un element present, un element manquant ; 48 heures generees d'avance sur la liste principale.
    let item = |hash: &str, is_missing| MediaItem {
        station_id: setup.station_id,
        title: MEDIA_TITLE.into(),
        artist: MEDIA_ARTIST.into(),
        file_path: format!("{MEDIA_PATH}{hash}"),
        file_path_hash: hash.into(),
        duration_ms: 180_000,
        search_text: hash.into(),
        is_missing,
        ..Default::default()
    };
    let mut items = [item("h1", false), item("h2", true)];
    db.context().add_range(&mut items).await.unwrap();
    let next = floor_hour(DateTime::utc_now()) + TimeDelta::hours(1);
    let mut hours: Vec<LogHourRow> = (0..48)
        .map(|i| LogHourRow {
            station_id: setup.station_id,
            hour_start_utc: next + TimeDelta::hours(i),
            clock_name: Some("Horloge".into()),
            ..Default::default()
        })
        .collect();
    db.context().add_range(&mut hours).await.unwrap();
    // Une sortie qui ne se connectera pas, au nom a echapper, avec tout ce qui ne doit pas sortir.
    let mut output = EncoderProfileRow {
        station_id: setup.station_id,
        name: SPECIAL_ENCODER.into(),
        host: "127.0.0.1".into(),
        port: free_port().await.into(),
        mount: MOUNT.into(),
        password: ENCODER_PASSWORD.into(),
        ..Default::default()
    };
    db.context().add(&mut output).await.unwrap();

    setup.station.ffmpeg_path = ffmpeg.to_str().unwrap().into();
    setup.station.encoders = true;
    setup.station.icecast = Some(house(&icecast));
    setup.station.encoder_router = SignalRouterOptions {
        first_sound_grace_ms: 100,
        ..Default::default()
    };
    setup.context.icecast = Some(house(&icecast));
    setup.context.secours_coverage = SecoursCoverage::parse(Some("RADIO"));

    let silent = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let hung = format!(
        "Server=127.0.0.1;Port={};User ID=essai;Password={JWT_SECRET};Database=essai",
        silent.local_addr().unwrap().port()
    );
    let hung = RadioDb::open(DbProvider::MariaDb, &hung).unwrap();
    let closed = format!(
        "Server=127.0.0.1;Port={};User ID=essai;Password={JWT_SECRET};Database=essai",
        free_port().await
    );
    let closed = RadioDb::open(DbProvider::MariaDb, &closed).unwrap();
    let database = Arc::new(AtomicU8::new(UP));
    let state = database.clone();
    let mut metrics = MetricsOptions {
        database_cache: Duration::ZERO,
        database_retry: Duration::ZERO,
        database_wait: Duration::from_secs(5),
        min_render_interval: Duration::ZERO,
        database: Some(Arc::new(move || match state.load(Ordering::SeqCst) {
            HUNG => hung.clone(),
            DOWN => closed.clone(),
            _ => db.clone(),
        })),
        ..Default::default()
    };
    change(&mut metrics);
    let port = free_port().await;
    setup.api.metrics_port = port;
    setup.api.metrics = metrics;
    let bench = setup.start().await;

    let service = &bench.host.runtime().service;
    let listeners: ListenerCount = Arc::new(|| Some(7));
    service.set_listener_count(Some(listeners));
    // De vraies lignes de playlist, titre et chemin compris : la premiere joue, les autres restent a venir.
    for _ in 0..3 {
        let mut line = tone(MEDIA_TITLE, 60);
        line.artist = MEDIA_ARTIST.into();
        line.file_path = "const:0.5:2880000".into();
        service.store().playlist().append(line);
    }
    Some(Station {
        bench,
        port,
        _icecast: icecast,
        database,
        silent: Arc::new(Mutex::new(Some(silent))),
    })
}

impl Station {
    async fn until(&self, what: &str, condition: impl Fn(&Families) -> bool) -> Families {
        let mut last = None;
        eventually(what, 60, async || {
            let f = families(self.port).await;
            let done = condition(&f);
            last = Some(f);
            done
        })
        .await;
        last.unwrap()
    }

    fn incident(&self, kind: &str, message: &str, entry_id: Option<i64>) {
        self.bench.host.runtime().service.raise_incident(IncidentDto {
            at_utc: DateTime::utc_now(),
            kind: kind.into(),
            message: message.into(),
            entry_id,
            source: "server".into(),
        });
    }
}

/// Par station couverte seulement, et elle suit l'etat de la sortie locale ; AUTRE, tenue ailleurs, n'a pas de serie.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_secours_metric_follows_the_local_output_of_a_covered_station() {
    let Some(s) = station(|_| {}).await else { return };
    let name = "radio_station_secours_ready";
    let db = &s.bench.database.db;
    let f = s.until("sortie locale active : 1", |f| f.value(name, &[RADIO]) == Some(1.0)).await;
    assert_eq!(f.0[name].samples.len(), 1, "RADIO seule est couverte");
    sql(db, "UPDATE `EncoderProfiles` SET `IsEnabled` = 0").await;
    s.until("sans sortie locale active : 0", |f| f.value(name, &[RADIO]) == Some(0.0))
        .await;
    sql(db, "UPDATE `EncoderProfiles` SET `IsEnabled` = 1").await;
    s.until("de retour : 1", |f| f.value(name, &[RADIO]) == Some(1.0)).await;
    s.bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_real_output_is_valid_complete_and_true() {
    let Some(s) = station(|_| {}).await else { return };
    let web = [RADIO, ("encoder", "web")];
    let f = s
        .until("a l'antenne, son titre s'entend, sa sortie est connectee", |f| {
            f.value("radio_station_on_air", &[RADIO]) == Some(1.0)
                && f.value("radio_encoder_connected", &web) == Some(1.0)
                && f.value("radio_station_air_peak_dbfs", &[RADIO, ("channel", "left")]) > Some(-12.0)
        })
        .await;

    let names: BTreeSet<&str> = f.names().into_iter().collect();
    assert_eq!(names, BTreeSet::from(ALL_FAMILIES));
    for (name, label, expected) in [
        ("radio_station_hosted", None, 1.0),
        ("radio_station_secours_ready", None, 1.0),
        ("radio_station_studio_on_air", None, 0.0),
        ("radio_station_mode", Some(("mode", "auto")), 1.0),
        ("radio_station_mode", Some(("mode", "live")), 0.0),
        ("radio_station_listeners", None, 7.0),
        ("radio_station_media_missing_items", None, 1.0),
        ("radio_station_database_up", None, 1.0),
        ("radio_station_health_check_status", Some(("check", "audio")), 0.0),
        ("radio_station_silence_active", None, 0.0),
        ("radio_processing_state", Some(("state", "off")), 1.0),
    ] {
        let labels: Vec<_> = [RADIO].into_iter().chain(label).collect();
        assert_eq!(f.value(name, &labels), Some(expected), "{name} {label:?}");
    }
    assert_eq!(f.value("radio_metrics_collect_errors_total", &[]), Some(0.0));
    for (name, label, range) in [
        ("radio_station_pending_items", None, 1.0..=3.0),
        ("radio_station_scheduled_ahead_seconds", None, 47.0 * 3600.0..=49.0 * 3600.0),
        // Un signal a -6 dBFS.
        ("radio_station_air_peak_dbfs", Some(("channel", "right")), -12.0..=0.0),
        ("radio_station_air_rms_dbfs", Some(("channel", "right")), -15.0..=0.0),
        ("radio_station_item_remaining_seconds", None, 1.0..=60.0),
        ("radio_processing_output_level_db", None, -24.0..=0.0),
    ] {
        let labels: Vec<_> = [RADIO].into_iter().chain(label).collect();
        let value = f.value(name, &labels).unwrap();
        assert!(range.contains(&value), "{name} : {value}");
    }

    // La sortie vivante envoie ; celle qui ne joint rien sort a 0, son nom echappe et relu a l'identique.
    let f = s
        .until("les octets avancent", |f| {
            f.value("radio_encoder_sent_bytes_total", &web) > Some(0.0)
        })
        .await;
    assert_eq!(
        f.value("radio_encoder_connected", &[RADIO, ("encoder", SPECIAL_ENCODER)]),
        Some(0.0)
    );
    assert!(scrape(s.port).await.contains("encoder=\"sortie \\\"studio\\\" \\\\ sud\""));

    // Une seule station ici : l'autre station de la base, tenue ailleurs, n'apparait pas.
    let on_air = &f.0["radio_station_on_air"].samples;
    assert_eq!(on_air.len(), 1);
    assert_eq!(on_air[0].labels["station"], "RADIO");
    s.bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_secret_ever_comes_out() {
    let Some(s) = station(|_| {}).await else { return };
    // Un incident dont le message porte chemin, titre et identifiant, comme les vrais.
    s.incident("fichier", &format!("Fichier illisible : {MEDIA_PATH} ({MEDIA_TITLE})"), Some(4242));
    s.until("les sorties tournent", |f| {
        f.value("radio_encoder_connected", &[RADIO, ("encoder", "web")]) == Some(1.0)
    })
    .await;
    let text = scrape(s.port).await;
    let folder = s.bench.database.dir.path().to_str().unwrap();
    for secret in [
        JWT_SECRET,
        ENCODER_PASSWORD,
        "hackme",
        MEDIA_TITLE,
        MEDIA_ARTIST,
        MEDIA_PATH,
        MOUNT,
        "chemin",
        folder,
        "motdepasse",
        "const:",
        "127.0.0.1",
    ] {
        assert!(!text.contains(secret), "{secret} est sorti");
    }
    let allowed = [
        "station", "encoder", "mode", "check", "channel", "state", "kind", "version", "contract",
    ];
    for (name, family) in &parse(&text).unwrap().0 {
        for (label, value) in family.samples.iter().flat_map(|s| &s.labels) {
            assert!(allowed.contains(&label.as_str()), "{name} {label}");
            // Aucun chemin, adresse ni identifiant en etiquette, et pas de valeur longue (ni titre ni message).
            assert!(
                label == "encoder" || (!value.contains(['/', '\\', ':', ' ']) && value.len() < 33 && value != "4242"),
                "{name} {label}={value}"
            );
        }
    }
    s.bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incidents_are_counted_by_kind_with_a_bounded_label() {
    let Some(s) = station(|_| {}).await else { return };
    let name = "radio_incidents_total";
    let before = families(s.port).await;
    for kind in KNOWN_INCIDENT_KINDS {
        assert!(before.value(name, &[RADIO, ("kind", kind)]).is_some(), "{kind}");
    }
    let logger = [RADIO, ("kind", "logger")];
    let baseline = before.value(name, &logger).unwrap();
    s.incident("logger", "message", None);
    s.incident("logger", "message", None);
    s.incident("Nature / avec un chemin et bien trop longue pour une etiquette", "message", None);
    for i in 0..200 {
        s.incident(&format!("nature-{i}"), "message", None);
    }
    let f = families(s.port).await;
    assert_eq!(f.value(name, &logger), Some(baseline + 2.0));
    assert!(
        f.value(name, &[RADIO, ("kind", "autre")]) >= Some(1.0),
        "une nature illisible tombe dans « autre »"
    );
    assert!(f.0[name].samples.len() <= 41, "cardinalite bornee");
    s.bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_database_error_does_not_prevent_the_answer_and_cached_values_stay() {
    let Some(s) = station(|_| {}).await else { return };
    let (up, ahead) = ("radio_station_database_up", "radio_station_scheduled_ahead_seconds");
    let f = s
        .until("a l'antenne, valeurs lues en base", |f| {
            f.value(ahead, &[RADIO]) > Some(0.0) && f.value("radio_station_on_air", &[RADIO]) == Some(1.0)
        })
        .await;
    assert_eq!(f.value(up, &[RADIO]), Some(1.0));

    s.database.store(DOWN, Ordering::SeqCst);
    let f = s.until("la lecture ratee se voit", |f| f.value(up, &[RADIO]) == Some(0.0)).await;
    let left = f.value(ahead, &[RADIO]).unwrap();
    assert!(
        (47.0 * 3600.0..=49.0 * 3600.0).contains(&left),
        "dernieres valeurs connues : {left}"
    );
    assert_eq!(f.value("radio_station_media_missing_items", &[RADIO]), Some(1.0));
    assert_eq!(
        f.value("radio_station_on_air", &[RADIO]),
        Some(1.0),
        "l'antenne ne depend pas de la base de l'export"
    );
    assert_eq!(
        f.value("radio_metrics_collect_errors_total", &[]),
        Some(0.0),
        "une base en panne n'est pas une erreur de l'export"
    );
    assert!(!scrape(s.port).await.contains(JWT_SECRET));

    s.database.store(UP, Ordering::SeqCst);
    s.until("retour de la base", |f| f.value(up, &[RADIO]) == Some(1.0)).await;
    s.bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hung_database_never_blocks_the_scrape() {
    let Some(s) = station(|o| (o.database_wait, o.database_timeout) = (Duration::from_secs(2), Duration::from_secs(60))).await else {
        return;
    };
    let up = "radio_station_database_up";
    s.until("a l'antenne, valeurs lues en base", |f| {
        f.value(up, &[RADIO]) == Some(1.0) && f.value("radio_station_on_air", &[RADIO]) == Some(1.0)
    })
    .await;
    s.database.store(HUNG, Ordering::SeqCst);
    // La lecture bloque : le releve l'attend 2 s, une seule fois, puis plus du tout.
    let started = Instant::now();
    scrape(s.port).await;
    let first = started.elapsed();
    assert!((Duration::from_millis(1900)..Duration::from_secs(20)).contains(&first), "{first:?}");
    let started = Instant::now();
    let mut last = None;
    for _ in 0..10 {
        last = Some(families(s.port).await);
    }
    let ten = started.elapsed();
    assert!(
        ten < Duration::from_secs(15),
        "une lecture qui traine n'est attendue qu'une fois : {ten:?}"
    );
    let f = last.unwrap();
    assert_eq!(
        f.value(up, &[RADIO]),
        Some(0.0),
        "une lecture qui ne revient pas : base non accessible"
    );
    assert_eq!(f.value("radio_station_on_air", &[RADIO]), Some(1.0));

    // Le serveur muet disparait : la lecture en cours echoue, la suivante reussit.
    s.database.store(UP, Ordering::SeqCst);
    s.silent.lock().unwrap().take();
    s.until("retour de la base", |f| f.value(up, &[RADIO]) == Some(1.0)).await;
    s.bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_of_scrapes_is_computed_at_most_once_per_interval() {
    let database = TestDatabase::new().await;
    let port = free_port().await;
    let api = api(&database, |o| {
        o.metrics_port = port;
        o.metrics.min_render_interval = Duration::from_secs(600);
    })
    .await;
    let burst = futures_util::future::join_all((0..50).map(|_| scrape(port))).await;
    // L'age du serveur changerait d'un calcul a l'autre.
    assert!(
        burst.iter().all(|text| *text == burst[0]),
        "le meme releve sert tant que l'intervalle n'est pas ecoule"
    );
    api.stop().await;
}

// ------------------------------------------------------------------ plusieurs stations

/// Une station active qui ne demarre pas sort a 0 (ADR-0049) : son alerte « hors antenne » ne disparait pas avec elle.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_station_in_error_stays_visible_at_zero_and_each_station_has_its_series() {
    let database = TestDatabase::new().await;
    for code in ["UNE", "PANNE"] {
        seed_station(&database.db, code).await;
    }
    let mut station = station_options(&database);
    station.multi_station = true;
    let failing = Arc::new(AtomicU8::new(1));
    let start: StationStarter = {
        let (db, failing) = (database.db.clone(), failing.clone());
        Arc::new(move |row, stop| {
            let (db, station, failing) = (db.clone(), station.clone(), failing.clone());
            Box::pin(async move {
                if row.code == "PANNE" && failing.load(Ordering::SeqCst) == 1 {
                    return Err(ApiError::Core(CoreError::InvalidOperation(
                        "dossier de la station inaccessible (essai)".into(),
                    )));
                }
                StationHost::start(row, station, &db, &stop).await
            })
        })
    };
    let hosting = StationHostingOptions {
        poll_interval: Duration::from_millis(300),
        ..Default::default()
    };
    let manager = Arc::new(StationHostManager::new(&database.db, start, hosting));
    manager.start().await;
    let port = free_port().await;
    let mut options = options();
    options.metrics_port = port;
    options.metrics.database_cache = Duration::ZERO;
    options.metrics.min_render_interval = Duration::ZERO;
    let mut context = context(&database.db);
    context.hosting = manager.clone();
    let api = ApiServer::start(options, context).await.unwrap();

    let (une, panne) = ([("station", "UNE")], [("station", "PANNE")]);
    let (hosted, on_air) = ("radio_station_hosted", "radio_station_on_air");
    let mut f = families(port).await;
    eventually("UNE a l'antenne, PANNE en erreur", 60, async || {
        f = families(port).await;
        f.value(on_air, &une) == Some(1.0) && f.value(hosted, &panne) == Some(0.0)
    })
    .await;
    assert_eq!(f.value(hosted, &une), Some(1.0));
    assert_eq!(f.value(on_air, &panne), Some(0.0));
    assert_eq!(f.value("radio_station_studio_on_air", &panne), Some(0.0));
    assert_eq!(
        f.value("radio_station_health_status", &panne),
        None,
        "aucun moteur : pas de sante a lire"
    );

    // La station se retablit : ses series apparaissent, ses compteurs repartent.
    failing.store(0, Ordering::SeqCst);
    manager.retry("PANNE").await.unwrap();
    eventually("PANNE demarre", 60, async || {
        f = families(port).await;
        f.value(hosted, &panne) == Some(1.0)
    })
    .await;
    let reprise = [panne[0], ("kind", "reprise")];
    assert!(f.value("radio_incidents_total", &reprise).is_some());

    // Arretee, elle n'a plus de compteurs.
    sql(&database.db, "UPDATE `Stations` SET `IsEnabled` = 0 WHERE `Code` = 'PANNE'").await;
    eventually("PANNE desactivee disparait", 60, async || {
        f = families(port).await;
        f.value(hosted, &panne).is_none() && f.value("radio_incidents_total", &reprise).is_none()
    })
    .await;
    assert_eq!(f.value(on_air, &une), Some(1.0));
    assert_eq!(port_of(&api.base_address), common::port(&api));
    api.stop().await;
    manager.dispose().await;
}

// ------------------------------------------------------------------ tableau de bord et alertes livres

fn deploy(path: &str) -> String {
    let path = format!("{}/../../../deploy/{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path} : {e}"))
}

/// Les noms de metriques d'un texte.
fn metric_names(text: &str) -> BTreeSet<&str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| ["radio_", "process_", "dotnet_"].iter().any(|p| w.starts_with(p)))
        .collect()
}

#[test]
fn the_dashboard_and_the_alerts_use_only_exported_metrics() {
    // Courbes de l'executeur .NET du tableau commun aux deux serveurs : vides avec celui-ci.
    let dotnet_only = ["dotnet_total_memory_bytes", "dotnet_gc_pause_seconds_total"];
    let dashboard = deploy("grafana/radio-playout.json");
    let known: BTreeSet<&str> = ALL_FAMILIES.into_iter().chain(AIRCHECK_S3_FAMILIES).collect();
    let unknown: Vec<_> = metric_names(&dashboard).into_iter().filter(|n| !known.contains(n)).collect();
    assert_eq!(unknown, BTreeSet::from(dotnet_only).into_iter().collect::<Vec<_>>());
    assert!(metric_names(&dashboard).contains("radio_station_on_air"));

    let rules = deploy("helm/radio-server/templates/metrics-prometheusrule.yaml");
    let used = metric_names(&rules);
    assert!(used.contains("radio_station_on_air"));
    let unknown: Vec<_> = used.into_iter().filter(|n| !known.contains(n)).collect();
    assert!(unknown.is_empty(), "{unknown:?}");
}
