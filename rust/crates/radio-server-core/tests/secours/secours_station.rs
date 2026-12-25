//! Porte de `SecoursStationTests.cs`. Bascule et retour, avec faux encodeur, faux moteur et faux statut : tout se decide dans un tour, a partir d'un releve d'Icecast
//! et d'un instantane.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_automation::{Clock, DateTimeSpans, ManualClock};
use radio_contracts::{DateTime, EncoderProfileDto, LockHolderKind, MetadataMode, StreamCodec};
use radio_server_core::CoreError;
use radio_server_core::encoders::HouseIcecastOptions;
use radio_server_core::secours::{
    IcecastStatusSample, Refresh, SecoursLive, SecoursLogHour, SecoursOptions, SecoursPlayout, SecoursState, SecoursStation, select_primary,
};

use crate::common::log::ThreadLines;
use crate::doubles::{FakeFactory, external, info, live, live_of, local, log_hour, next, on_air, plan, same};

fn t0() -> DateTime {
    DateTime::utc(2026, 11, 5, 12, 0, 0)
}

fn house() -> HouseIcecastOptions {
    HouseIcecastOptions::new("icecast-local")
}

fn up() -> IcecastStatusSample {
    IcecastStatusSample::with(t0(), &["/radio"])
}

fn down() -> IcecastStatusSample {
    IcecastStatusSample::with(t0(), &[])
}

fn silent() -> IcecastStatusSample {
    IcecastStatusSample::unreachable(t0(), Some("injoignable"))
}

struct Bench {
    clock: Arc<ManualClock>,
    factory: Arc<FakeFactory>,
    station: SecoursStation,
}

impl Bench {
    fn new() -> Self {
        Self::refreshing(None, Duration::from_millis(400))
    }

    fn refreshing(refresh: Option<Refresh>, loss_refresh_timeout: Duration) -> Self {
        let (clock, factory) = (Arc::new(ManualClock::new(t0())), Arc::<FakeFactory>::default());
        let options = SecoursOptions {
            icecast: Some(house()),
            loss_refresh_timeout,
            ..SecoursOptions::new("ffmpeg")
        };
        let station = SecoursStation::new(info(), Arc::new(options), factory.clone(), clock.clone(), refresh);
        Bench { clock, factory, station }
    }

    async fn in_standby(live: SecoursLive) -> Self {
        let bench = Bench::new();
        bench.update(live);
        bench.tick(up()).await;
        assert_eq!(bench.state(), SecoursState::Standby);
        bench
    }

    fn update(&self, live: SecoursLive) -> Arc<SecoursLive> {
        let live = Arc::new(live);
        self.station.update_live(live.clone());
        live
    }

    async fn tick(&self, sample: IcecastStatusSample) {
        self.station.tick(&sample).await.unwrap();
    }

    fn advance(&self, seconds: i64) {
        self.clock.advance(TimeSpan::from_secs(seconds));
    }

    fn state(&self) -> SecoursState {
        self.station.state()
    }
}

/// L'instantane habituel avec d'autres sorties.
fn with_profiles(profiles: Vec<EncoderProfileDto>) -> SecoursLive {
    SecoursLive { profiles, ..live(t0()) }
}

/// La sortie externe recopie /radio.
fn relayed(external: EncoderProfileDto) -> SecoursLive {
    SecoursLive {
        relays: BTreeMap::from([(2, "/radio".to_owned())]),
        ..with_profiles(vec![local(), external])
    }
}

#[tokio::test]
async fn standby_keeps_a_permanent_silent_output_on_the_secours_mount_with_the_format_of_the_local_output() {
    let bench = Bench::in_standby(live(t0())).await;
    let output = bench.factory.output();
    assert!(output.started());
    assert!(
        output.source().is_none(),
        "rien de branche : la pompe de l'encodeur fait du silence au rythme reel"
    );
    let profile = radio_server_core::secours::SecoursOutput::profile(&*output);
    assert_eq!((profile.host.as_str(), profile.mount.as_str()), ("icecast-local", "/radio-secours"));
    let format = (profile.codec, profile.bitrate_kbps, profile.sample_rate, profile.channels);
    assert_eq!(format, (StreamCodec::Mp3, 128, 48000, 2), "le repli d'Icecast exige le meme format");
    assert!(!profile.is_public);
    assert_eq!(profile.metadata_mode, MetadataMode::Immediate);
    assert_eq!(profile.metadata_mount, None);
    assert_eq!((profile.user.as_str(), profile.password.as_str()), ("source", "motdepasse"));
    assert!(bench.factory.playouts().is_empty(), "rien a jouer tant que la source est la");
}

#[tokio::test]
async fn losing_the_source_starts_the_engine_on_the_latest_snapshot_and_plugs_it_into_the_output() {
    let bench = Bench::in_standby(live(t0())).await;
    let known = Arc::new(plan(
        t0(),
        vec![log_hour(t0().plus(TimeSpan::from_secs(3600)), "Heure suivante", 200_000)],
    ));
    bench.station.update_plan(known.clone());
    let lines = vec![on_air(t0(), "Dernier titre", 200_000, 30.0), next("B", 11, 200_000)];
    let latest = bench.update(live_of(t0(), lines));

    bench.tick(down()).await;

    assert_eq!(bench.state(), SecoursState::OnAir);
    let playout = bench.factory.playout();
    assert!(Arc::ptr_eq(&playout.started_with(), &latest));
    assert!(Arc::ptr_eq(&playout.started_plan().unwrap(), &known));
    assert!(same(&bench.factory.output().source().unwrap(), &playout.pcm()));
}

#[tokio::test]
async fn an_unreachable_icecast_is_not_a_lost_source() {
    let bench = Bench::in_standby(live(t0())).await;
    bench.tick(silent()).await;
    assert_eq!(bench.state(), SecoursState::Standby);
    assert!(bench.factory.playouts().is_empty());
}

#[tokio::test]
async fn at_startup_the_source_gets_a_grace_period_before_being_declared_lost() {
    let bench = Bench::new();
    bench.update(live(t0()));
    bench.tick(down()).await;
    assert_eq!(bench.state(), SecoursState::Waiting);
    bench.advance(9);
    bench.tick(down()).await;
    assert!(bench.factory.playouts().is_empty(), "serveur et secours peuvent demarrer ensemble");
    bench.advance(2);
    bench.tick(down()).await;
    assert_eq!(
        bench.state(),
        SecoursState::OnAir,
        "la source n'est toujours pas la : les auditeurs sont deja sur le secours"
    );
}

#[tokio::test]
async fn the_source_coming_back_ends_the_outage_after_a_delay_and_a_fade() {
    let bench = Bench::in_standby(live(t0())).await;
    bench.tick(down()).await;
    let playout = bench.factory.playout();

    bench.tick(up()).await;
    assert_eq!(bench.state(), SecoursState::Returning);
    assert_eq!(
        playout.faded(),
        None,
        "Icecast a deja ramene les auditeurs ; le moteur attend de voir si la source tient"
    );

    bench.advance(3);
    bench.tick(up()).await;
    assert_eq!(bench.state(), SecoursState::Fading);
    assert_eq!(playout.faded(), Some(TimeSpan::from_secs(1)));
    assert!(!playout.disposed());

    bench.advance(1);
    bench.tick(up()).await;
    assert_eq!(bench.state(), SecoursState::Standby);
    assert!(playout.disposed());
    let output = bench.factory.output();
    assert!(output.source().is_none(), "retour au silence");
    assert!(!output.disposed(), "l'encodeur reste la pour la prochaine fois");
}

#[tokio::test]
async fn a_source_that_falls_again_during_the_delay_finds_the_same_engine_still_playing() {
    let bench = Bench::in_standby(live(t0())).await;
    bench.tick(down()).await;
    bench.tick(up()).await;
    assert_eq!(bench.state(), SecoursState::Returning);
    bench.tick(down()).await;
    assert_eq!(bench.state(), SecoursState::OnAir);
    assert!(!bench.factory.playout().disposed(), "pas de nouveau depart : le titre continue");
}

#[tokio::test]
async fn a_source_lost_after_the_end_of_an_outage_starts_a_new_engine() {
    let bench = Bench::in_standby(live(t0())).await;
    bench.tick(down()).await;
    bench.tick(up()).await;
    bench.advance(3);
    bench.tick(up()).await;
    bench.advance(1);
    bench.tick(up()).await;
    bench.tick(down()).await;
    assert_eq!(bench.state(), SecoursState::OnAir);
    assert_eq!(bench.factory.playouts().len(), 2);
}

#[tokio::test]
async fn if_the_database_is_gone_at_loss_time_the_engine_starts_on_what_it_has() {
    let refresh: Refresh = Arc::new(|| Box::pin(async { Err(CoreError::InvalidOperation("base injoignable".into())) }));
    let bench = Bench::refreshing(Some(refresh), Duration::from_millis(400));
    let known = bench.update(live(t0()));
    bench.tick(up()).await;
    bench.tick(down()).await;
    assert_eq!(bench.state(), SecoursState::OnAir);
    assert!(Arc::ptr_eq(&bench.factory.playout().started_with(), &known));
}

#[tokio::test]
async fn a_fresh_snapshot_read_at_loss_time_wins_over_the_previous_one() {
    let fresh = live_of(t0(), vec![on_air(t0(), "Note par l'arret propre", 200_000, 30.0)]);
    let refresh: Refresh = Arc::new(move || {
        let fresh = fresh.clone();
        Box::pin(async move { Ok(fresh) })
    });
    let bench = Bench::refreshing(Some(refresh), Duration::from_millis(400));
    bench.update(live(t0()));
    bench.tick(up()).await;
    bench.tick(down()).await;
    assert_eq!(bench.factory.playout().started_with().lines[0].title, "Note par l'arret propre");
}

#[tokio::test]
async fn a_refresh_that_hangs_does_not_hold_the_takeover() {
    let refresh: Refresh = Arc::new(|| Box::pin(std::future::pending()));
    let bench = Bench::refreshing(Some(refresh), Duration::from_millis(50));
    bench.update(live(t0()));
    bench.tick(up()).await;
    let started = std::time::Instant::now();
    bench.tick(down()).await;
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(bench.state(), SecoursState::OnAir);
}

#[tokio::test]
async fn while_a_studio_holds_the_air_the_stream_stays_silent_until_its_lease_ends() {
    let bench = Bench::in_standby(SecoursLive {
        lock_kind: LockHolderKind::Client,
        lock_holder: Some("Studio A".into()),
        lock_until_utc: Some(t0().plus(TimeSpan::from_secs(5))),
        ..live(t0())
    })
    .await;
    bench.tick(down()).await;
    assert_eq!(bench.state(), SecoursState::Standby);
    assert!(
        bench.factory.playouts().is_empty(),
        "le flux du serveur etait deja du silence : rien a reprendre"
    );
    bench.advance(6);
    bench.tick(down()).await;
    assert_eq!(
        bench.state(),
        SecoursState::OnAir,
        "le bail passe par le serveur : il n'est plus renouvele, personne ne tient l'antenne"
    );
}

#[tokio::test]
async fn nothing_to_play_means_silence_until_something_arrives() {
    let bench = Bench::in_standby(live_of(t0(), Vec::new())).await;
    bench.tick(down()).await;
    assert_eq!(bench.state(), SecoursState::Standby);
    assert!(bench.factory.playouts().is_empty());

    let hours = vec![log_hour(t0().plus(TimeSpan::from_secs(3600)), "Heure suivante", 200_000)];
    bench.station.update_plan(Arc::new(plan(t0(), hours)));
    bench.tick(down()).await;
    assert_eq!(bench.state(), SecoursState::OnAir, "une heure du log suffit");
}

#[tokio::test]
async fn new_log_hours_reach_the_engine_during_a_long_outage() {
    let bench = Bench::in_standby(live(t0())).await;
    bench.tick(down()).await;
    let playout = bench.factory.playout();
    let hours = vec![log_hour(t0().plus(TimeSpan::from_secs(7200)), "Plus tard", 200_000)];
    bench.station.update_plan(Arc::new(plan(t0(), hours)));
    bench.tick(down()).await;
    let titles = |hours: &[SecoursLogHour]| hours.iter().map(|h| h.entries[0].title.clone()).collect::<Vec<_>>();
    assert_eq!(playout.added().iter().map(|h| titles(h)).collect::<Vec<_>>(), [["Plus tard"]]);
    bench.tick(down()).await;
    assert_eq!(playout.added().len(), 1, "une seule fois par lecture");
}

#[tokio::test]
async fn the_title_follows_the_database_in_standby_and_the_engine_during_an_outage_on_the_output_and_on_relays() {
    let bench = Bench::in_standby(relayed(external())).await;
    let (output, relay) = (bench.factory.output(), bench.factory.relay());
    bench.tick(up()).await;
    assert_eq!(
        output.titles(),
        ["Artiste - A"],
        "l'auditeur qui passe au secours a deja le bon titre"
    );
    assert_eq!(relay.titles(), ["Artiste - A"]);

    bench.update(SecoursLive {
        lines: vec![on_air(t0(), "B", 200_000, 30.0)],
        ..relayed(external())
    });
    bench.tick(up()).await;
    assert_eq!(output.titles(), ["Artiste - A", "Artiste - B"]);

    bench.tick(down()).await;
    bench.factory.playout().raise_line(next("C", 11, 200_000), TimeSpan::ZERO);
    assert_eq!(output.titles().last().unwrap(), "Artiste - C");
    assert_eq!(relay.titles().last().unwrap(), "Artiste - C");

    // Pendant la coupure, l'instantane (fige sur l'ancienne ligne) ne vient pas contredire le moteur.
    bench.tick(down()).await;
    assert_eq!(output.titles().last().unwrap(), "Artiste - C");
}

#[tokio::test]
async fn without_a_local_output_nothing_runs_and_removing_it_stops_the_encoder() {
    let bench = Bench::new();
    bench.update(with_profiles(vec![external()]));
    bench.tick(down()).await;
    assert!(
        bench.factory.outputs().is_empty(),
        "une sortie externe seule n'a pas de repli local"
    );
    assert!(bench.station.primary().is_none());

    bench.update(live(t0()));
    bench.tick(up()).await;
    let output = bench.factory.output();

    let disabled = EncoderProfileDto {
        is_enabled: false,
        ..local()
    };
    bench.update(with_profiles(vec![disabled]));
    bench.tick(down()).await;
    assert!(
        output.disposed(),
        "sortie desactivee : elle s'est tue volontairement, le secours ne la remplace pas"
    );
    assert!(bench.factory.playouts().is_empty());
}

/// Lignes « sans source » du journal de ce thread.
fn warnings(lines: &ThreadLines) -> Vec<String> {
    let all = lines.lines().into_iter();
    all.filter(|l| l.starts_with("Warning") && l.contains("sans source")).collect()
}

/// Incident reel : sortie locale desactivee, deux heures en attente sans encodeur avec une ligne d'information par minute.
#[tokio::test]
async fn a_station_left_without_a_source_warns_once_after_a_minute_then_once_per_episode() {
    let journal = ThreadLines::start();
    let bench = Bench::new();
    bench.update(with_profiles(vec![EncoderProfileDto {
        is_enabled: false,
        ..local()
    }]));

    bench.tick(silent()).await;
    bench.advance(59);
    bench.tick(silent()).await;
    assert!(
        warnings(&journal).is_empty(),
        "un redemarrage ou une sortie qu'on retouche ne valent pas un avertissement"
    );

    bench.advance(2);
    bench.tick(silent()).await;
    let first = warnings(&journal);
    assert_eq!(first.len(), 1);
    for part in ["RADIO", "/radio", "désactivée ou supprimée"] {
        assert!(first[0].contains(part), "{first:?}");
    }

    bench.advance(7200);
    bench.tick(silent()).await;
    assert_eq!(warnings(&journal).len(), 1, "une seule fois par episode, meme apres deux heures");

    // Fin de l'episode : la sortie revient, la source est vue.
    bench.update(live(t0()));
    bench.tick(up()).await;
    assert_eq!(bench.state(), SecoursState::Standby);
    bench.tick(up()).await;
    let lines = journal.lines();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Information") && l.contains("de nouveau une source"))
    );

    // Nouvel episode : elle disparait encore, un nouvel avertissement.
    bench.update(with_profiles(Vec::new()));
    bench.tick(silent()).await;
    assert_eq!(bench.state(), SecoursState::Waiting);
    bench.advance(61);
    bench.tick(silent()).await;
    assert_eq!(warnings(&journal).len(), 2);
}

#[tokio::test]
async fn the_warning_gives_the_cause_when_the_output_exists_but_nothing_answers() {
    let journal = ThreadLines::start();
    let bench = Bench::new();
    bench.update(live(t0()));
    bench.tick(silent()).await;
    bench.advance(61);
    bench.tick(silent()).await;
    let warnings = warnings(&journal);
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("icecast-local:8000") && warnings[0].contains("ne répond pas"),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn a_source_seen_within_the_minute_never_warns() {
    let journal = ThreadLines::start();
    let bench = Bench::new();
    bench.update(live(t0()));
    bench.tick(down()).await;
    bench.advance(5);
    bench.tick(up()).await;
    assert_eq!(bench.state(), SecoursState::Standby);
    bench.advance(300);
    bench.tick(up()).await;
    assert!(!journal.joined().contains("sans source"));
}

#[tokio::test]
async fn a_changed_output_restarts_the_encoder_in_standby_but_not_during_an_outage() {
    let at = |bitrate_kbps| with_profiles(vec![EncoderProfileDto { bitrate_kbps, ..local() }]);
    let bench = Bench::in_standby(live(t0())).await;
    bench.update(at(192));
    bench.tick(up()).await;
    let outputs = bench.factory.outputs();
    assert_eq!(outputs.len(), 2);
    assert!(outputs[0].disposed());
    assert_eq!(
        bench.station.output_status().unwrap().state,
        radio_contracts::EncoderState::Streaming
    );

    bench.tick(down()).await;
    bench.update(at(96));
    bench.tick(down()).await;
    assert_eq!(bench.factory.outputs().len(), 2, "on ne coupe pas ce que les auditeurs ecoutent");
}

#[tokio::test]
async fn a_lossless_or_ogg_local_output_has_no_secours() {
    let bench = Bench::new();
    bench.update(with_profiles(vec![EncoderProfileDto {
        codec: StreamCodec::Opus,
        ..local()
    }]));
    bench.tick(down()).await;
    assert!(bench.factory.outputs().is_empty());
}

#[test]
fn the_local_output_is_the_one_on_the_house_icecast_at_the_station_mount() {
    let none = BTreeMap::new();
    let external = EncoderProfileDto {
        id: 5,
        mount: "/radio".into(),
        ..external()
    };
    let other = EncoderProfileDto {
        id: 6,
        mount: "/autre".into(),
        ..local()
    };
    let local = EncoderProfileDto { id: 7, ..local() };
    let disabled = EncoderProfileDto {
        is_enabled: false,
        ..local.clone()
    };
    let house = house();
    let chosen = |profiles: &[&EncoderProfileDto], relays: &BTreeMap<i64, String>, house: Option<&HouseIcecastOptions>| {
        let profiles: Vec<_> = profiles.iter().map(|p| (*p).clone()).collect();
        select_primary(&profiles, relays, "RADIO", house).map(|p| p.id)
    };
    assert_eq!(chosen(&[&external, &other, &local], &none, Some(&house)), Some(7));
    assert_eq!(
        chosen(&[&external, &other], &none, Some(&house)),
        Some(6),
        "seule sortie vers l'Icecast local"
    );
    assert_eq!(chosen(&[&external], &none, Some(&house)), None);
    assert_eq!(chosen(&[&disabled], &none, Some(&house)), None);
    let relay = BTreeMap::from([(7, "/x".to_owned())]);
    assert_eq!(
        chosen(&[&local], &relay, Some(&house)),
        None,
        "une sortie relayee n'est pas une source"
    );
    assert_eq!(
        chosen(&[&external, &other], &none, None),
        Some(5),
        "sans Icecast maison connu : le montage /<code>"
    );
}

// ---------------------------------------------------------------------- relais

#[tokio::test]
async fn relays_run_from_the_local_mount_and_follow_the_snapshot() {
    let bench = Bench::in_standby(relayed(external())).await;
    let relay = bench.factory.relay();
    assert!(relay.started());
    assert_eq!(relay.url, "http://icecast-local:8000/radio");
    assert_eq!(radio_server_encoders::Relay::target(&*relay).mount, "/flux");

    // Relais retire : arrete (le serveur reprend la sortie de son cote).
    bench.update(with_profiles(vec![local(), external()]));
    bench.tick(up()).await;
    assert!(relay.disposed());

    // Sortie modifiee : relancee.
    bench.update(relayed(external()));
    bench.tick(up()).await;
    assert_eq!(bench.factory.relays().len(), 2);
    bench.update(relayed(EncoderProfileDto {
        mount: "/autre-flux".into(),
        ..external()
    }));
    bench.tick(up()).await;
    let relays = bench.factory.relays();
    assert_eq!(relays.len(), 3);
    assert!(relays[1].disposed());
    assert_eq!(bench.station.relay_statuses().len(), 1);
}

#[tokio::test]
async fn a_relay_whose_format_differs_is_refused_and_not_started() {
    let other = EncoderProfileDto {
        bitrate_kbps: 192,
        ..external()
    };
    let bench = Bench::in_standby(relayed(other)).await;
    assert!(bench.factory.relays().is_empty());
}

#[tokio::test]
async fn a_relayed_output_keeps_running_during_an_outage() {
    let bench = Bench::in_standby(relayed(external())).await;
    bench.tick(down()).await;
    let relay = bench.factory.relay();
    assert!(
        !relay.disposed(),
        "le relais lit le montage : Icecast le passe au secours comme un auditeur"
    );
    bench.station.dispose().await;
    assert!(relay.disposed());
    assert!(bench.factory.output().disposed());
    assert!(bench.factory.playout().disposed());
}

// ---------------------------------------------------------------------- defauts de la version C#

/// Un encodeur qui ne demarre pas etait oublie sans etre arrete, un de plus a chaque tour.
#[tokio::test]
async fn an_encoder_that_does_not_start_is_released() {
    let bench = Bench::new();
    bench.factory.output_fails.store(true, Ordering::SeqCst);
    bench.update(live(t0()));
    assert!(bench.station.tick(&up()).await.is_err());
    assert!(bench.factory.outputs().iter().all(|o| o.disposed()));

    bench.factory.output_fails.store(false, Ordering::SeqCst);
    bench.update(live(t0()));
    bench.tick(up()).await;
    assert_eq!(bench.state(), SecoursState::Standby);
}

/// Un tour deja lance quand la station quittait la liste pouvait encore creer un moteur, que plus personne n'arretait.
#[tokio::test]
async fn a_turn_after_the_station_was_removed_starts_nothing() {
    let bench = Bench::in_standby(live(t0())).await;
    bench.station.dispose().await;
    bench.tick(down()).await;
    assert!(bench.factory.playouts().is_empty());
    assert_eq!(bench.factory.outputs().len(), 1);
    assert_eq!(bench.clock.utc_now(), t0());
}
