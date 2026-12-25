//! Antenne de demonstration, sans serveur : playlist et encodeurs de [`sample_station`](super::sample_station), enchainement simule par
//! [`MainViewModel`] (les decks avancent sur l'horloge de l'interface), magasins en memoire. Le son reel passe par le moteur audio : pre-ecoute et cartwall
//! jouent les fichiers de demonstration.

use std::{
    io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use chrono::NaiveDateTime;
use radio_automation::AutomationOptions;
use radio_client_core::{
    cartwall_store::{CartwallStore, JsonFileCartwallStore},
    cue_store::CueStore,
    demo_aircheck_store::DemoAircheckStore,
    demo_user_admin_store::DemoUserAdminStore,
    live_microphone::SimulatedLiveMicrophone,
    media_store::MediaStore,
    voice_track_store::{LocalVoiceTrackStore, VoiceTrackJournalEntry},
};
use radio_contracts::{AccountAccess, DateTime, ProcessingState, UserDto, UserRole, VoiceTrackDto, perm};

use super::{ServerLinks, SessionIdentity, SessionStores, StationAudio, StationSession, StationStudio, sample_station};
use crate::{
    abstractions::{Answer, background, blocking},
    local_time::{machine_zone, to_local, zone_to_utc},
    services::{
        AuditionPflPlayer, CartwallRemote, DialogService, FileResolver, SingleSkinManager, SkinManager, UiClock,
        demo_cue_store::DemoCueStore,
        demo_log_store::{Clock, DemoLogOptions, DemoLogStore},
        demo_media_cue_store::DemoMediaCueStore,
        demo_media_store::{DemoMediaStore, DurationReader},
        local_now,
    },
    view_models::{
        CartMedia, CartwallViewModel, MainViewModel, MediaInsertTarget, MediaSearcher, PlaylistInsertTarget, PlaylistItemViewModel,
    },
};

pub const STATION_NAME: &str = "Radio Démo";
pub const STATION_CODE: &str = "DEMO";

/// Ce que la demonstration garde sur le disque du poste. L'ouvrir lit et cree des dossiers : jamais sur le fil de l'interface.
#[derive(Clone)]
pub struct DemoFiles {
    data_dir: PathBuf,
    /// Fichiers audio de demonstration, distribues sur la playlist et les carts.
    pub sounds: Vec<String>,
    cartwall: Arc<JsonFileCartwallStore>,
    voice_tracks: LocalVoiceTrackStore,
}

impl DemoFiles {
    pub fn open(data_dir: &Path, sounds: Vec<String>) -> io::Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        let of_carts = sounds.clone();
        let cartwall = JsonFileCartwallStore::with_default(data_dir.join("demo"), move |_| sample_station::cartwall_layout(&of_carts))?;
        let voice_tracks = LocalVoiceTrackStore::new(data_dir).map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self {
            data_dir: data_dir.to_owned(),
            sounds,
            cartwall: Arc::new(cartwall),
            voice_tracks,
        })
    }
}

/// Regle le LOG de la demonstration avant que le poste ne le lise.
pub type DemoLogSetup = Rc<dyn Fn(&Arc<DemoLogStore>)>;

/// Ce qui change d'un poste a l'autre.
#[derive(Default)]
pub struct DemoOptions {
    /// Duree d'un fichier ajoute a la mediatheque (decodeur du poste) ; `None` : en-tete WAV seulement.
    pub duration_reader: Option<DurationReader>,
    pub skins: Option<Rc<dyn SkinManager>>,
    /// Role du compte de demonstration (administrateur par defaut).
    pub role: Option<UserRole>,
    /// Droits du compte, a la place de ceux de son role.
    pub access: Option<AccountAccess>,
    /// Instant de l'ouverture, vu du poste ; `None` : maintenant.
    pub now: Option<NaiveDateTime>,
    /// Recoit le LOG de la demonstration, pour la faire jouer un serveur plus ancien.
    pub log: Option<DemoLogSetup>,
}

pub fn create(
    clock: &dyn UiClock,
    dialogs: &Rc<dyn DialogService>,
    audio: &Arc<StationAudio>,
    files: &DemoFiles,
    options: DemoOptions,
) -> Rc<StationSession> {
    let sounds = &files.sounds;
    let layouts: Arc<dyn CartwallStore> = files.cartwall.clone();
    let cartwall = CartwallViewModel::new(
        CartwallRemote::new(audio.cartwall.clone()),
        layouts,
        clock,
        dialogs.clone(),
        1,
        true,
    );
    let skins = options.skins.unwrap_or_else(|| Rc::new(SingleSkinManager::default()));
    let main = MainViewModel::new(clock, dialogs.clone(), skins, cartwall.clone());
    let now = options.now.unwrap_or_else(local_now);
    sample_station::populate(&main, now, zone_to_utc(now, machine_zone()).naive());
    main.control_description
        .set(Some("ANTENNE : CE POSTE (démonstration, sans serveur)".to_owned()));
    // Micro simule : MICRO et PAUSE en LIVE se comportent comme en studio local.
    main.set_microphone(Some(Arc::new(SimulatedLiveMicrophone::default())));
    // Le traitement est en service, la contribution est bloquee : les puces de la bande d'etat montrent leurs deux visages.
    main.processing_state.set(ProcessingState::Processed);
    main.processing_detail.set(Some(
        "Stereo Tool traite le signal des sorties « traité » (démonstration)".to_owned(),
    ));

    let cues = Arc::new(DemoCueStore::new());
    for (i, item) in main.playlist.to_vec().iter().enumerate() {
        let sound = (!sounds.is_empty()).then(|| sounds[i % sounds.len()].as_str());
        cues.register(item.id, &item.title, &item.artist, item.duration, sound);
    }
    let store_clock = options.now.map_or_else(|| Arc::new(DateTime::utc_now) as Clock, fixed_clock);
    let media = Arc::new(DemoMediaStore::with_clock(sounds, options.duration_reader, store_clock));
    wire_playlist(&main, &cues, &media, audio);
    wire_cartwall(&cartwall, &media);

    let account = account(options.role);
    let rights = options.access.unwrap_or_else(|| account.access());
    cartwall.can_prepare.set(rights.can_anywhere(perm::CARTWALL_MODIFIER));
    // La demonstration tire les heures fixes en ASSIST, comme le moteur par defaut.
    main.set_assist_hard_times_probe(Some(Rc::new(|| Some(AutomationOptions::default().hard_times_fire_in_assist))));
    main.may_pilot.set(rights.can(perm::ANTENNE_PILOTER, Some(STATION_CODE)));
    main.may_edit_playlist.set(rights.can(perm::ANTENNE_PLAYLIST, Some(STATION_CODE)));
    main.may_manage_hours.set(rights.can(perm::ANTENNE_HEURES, Some(STATION_CODE)));

    let log = Arc::new(log_store(files, &media, &account.username, options.now));
    if let Some(receive) = options.log {
        receive(&log);
    }
    let stores = SessionStores {
        cues,
        media: media.clone(),
        log,
        voice_tracks: Arc::new(files.voice_tracks.clone()),
        airchecks: Arc::new(DemoAircheckStore::new(STATION_CODE, local_now)),
    };
    let identity = SessionIdentity {
        is_demo: true,
        station_id: 1,
        station_code: STATION_CODE.to_owned(),
        user_name: account.username,
        access: rights,
        api_base: None,
    };
    let session = StationSession::new(main, cartwall, stores, identity, ServerLinks::default());
    // Mediatheque de demonstration : marqueurs et pre-ecoute par media (les lignes de la playlist n'en sont pas).
    let media_cues: Arc<dyn CueStore> = Arc::new(DemoMediaCueStore::new(media));
    session.set_media_cues(media_cues.clone());
    let file_of_line: FileResolver = Rc::new(|line| {
        let path = line.file_path.clone();
        Box::pin(async move { Ok(existing(path).await) })
    });
    session.set_media_pfl(AuditionPflPlayer::new(
        audio.pfl_audition.clone(),
        cue_reader(media_cues),
        file_of_line,
    ));
    // Editeurs : ecoutes sur le bus PFL ; prises simulees tant que la racine de composition ne branche pas de micro.
    session.set_studio(StationStudio::for_audio(audio, &files.data_dir, None, None, None));
    session
}

/// PFL de la playlist et des decks, formes d'onde des decks, depot et recherche de la mediatheque.
fn wire_playlist(main: &Rc<MainViewModel>, cues: &Arc<DemoCueStore>, media: &Arc<DemoMediaStore>, audio: &StationAudio) {
    let reader = cue_reader(cues.clone());
    let of_line = reader.clone();
    let resolve: FileResolver = Rc::new(move |line: &Rc<PlaylistItemViewModel>| {
        let (cue, path) = (of_line(line.id), line.file_path.clone());
        Box::pin(async move {
            let of_cue = cue.await?.map(|cue| cue.file_path).filter(|path| !path.is_empty());
            Ok(match of_cue {
                Some(path) => Some(path),
                None => existing(path).await,
            })
        })
    });
    main.set_pfl(Some(AuditionPflPlayer::new(audio.pfl_audition.clone(), reader.clone(), resolve)));
    main.set_cue_loader(Some(Rc::new(move |line: &Rc<PlaylistItemViewModel>| {
        reader(line.media_item_id.unwrap_or(line.id))
    })));
    main.reload_deck_cues();

    let store: Arc<dyn MediaStore> = media.clone();
    // Le depot revient a l'antenne : il ne la retient pas.
    let on = Rc::downgrade(main);
    main.set_media_drop_handler(Some(Rc::new(move |id, index| {
        let target = on.upgrade().map(|main| PlaylistInsertTarget::new(main, store.clone()));
        Box::pin(async move {
            Ok(match target {
                Some(target) => target.insert_at(id, index).await,
                None => None,
            })
        })
    })));
    main.set_media_searcher(Some(searcher(media)));
}

/// Carts issus de la mediatheque : la fiche et son fichier local.
fn wire_cartwall(cartwall: &CartwallViewModel, media: &Arc<DemoMediaStore>) {
    let store = media.clone();
    cartwall.set_media_resolver(Some(Rc::new(move |id| {
        let store = store.clone();
        Box::pin(async move {
            let detail = background(async move { store.detail(id).await }).await?;
            let Some(detail) = detail.filter(|d| !d.is_missing) else {
                return Ok(None);
            };
            let path = existing(detail.file_path).await;
            Ok(path.map(|path| CartMedia {
                id: detail.id,
                title: detail.title,
                artist: detail.artist,
                kind: detail.kind,
                duration_ms: detail.duration_ms,
                cues: detail.cues,
                source_path: path.clone(),
                local_path: path,
            }))
        })
    })));
    cartwall.set_media_searcher(Some(searcher(media)));
}

/// Magasins arretes a cet instant du poste.
fn fixed_clock(now: NaiveDateTime) -> Clock {
    let at = zone_to_utc(now, machine_zone());
    Arc::new(move || at)
}

/// LOG de demonstration : un element insere depuis la mediatheque est bien celui choisi, une voix deposee remplit l'emplacement avec son fichier, sa duree et
/// son auteur.
fn log_store(files: &DemoFiles, media: &Arc<DemoMediaStore>, user: &str, now: Option<NaiveDateTime>) -> DemoLogStore {
    let name_of = |file: &String| {
        Path::new(file)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let bed = files.sounds.iter().find(|file| name_of(file).to_lowercase().contains("tapis"));
    let (voices, author) = (files.voice_tracks.clone(), user.to_owned());
    DemoLogStore::with_options(
        7,
        DemoLogOptions {
            voice_file_path: bed.or(files.sounds.first()).cloned(),
            current_user: user.to_owned(),
            voice_lookup: Some(Arc::new(move |id| {
                let journal = voices.read_all().ok()?;
                journal
                    .into_iter()
                    .rfind(|voice| voice.id == id)
                    .map(|voice| voice_track(voice, &author))
            })),
            media: Some(media.clone()),
            now: now.map(fixed_clock),
            ..DemoLogOptions::default()
        },
    )
}

fn voice_track(voice: VoiceTrackJournalEntry, author: &str) -> VoiceTrackDto {
    VoiceTrackDto {
        media_item_id: voice.id,
        title: format!("VT du {}", to_local(voice.committed_at_utc).format("%d/%m %H:%M")),
        file_path: voice.file_path,
        duration_ms: voice.duration_ms,
        cues: voice.voice_track_cues,
        recorded_at_utc: voice.committed_at_utc,
        recorded_by: author.to_owned(),
    }
}

fn cue_reader(store: Arc<dyn CueStore>) -> Rc<dyn Fn(i64) -> Answer<radio_client_core::Result<Option<radio_contracts::MediaCueDto>>>> {
    Rc::new(move |id| {
        let store = store.clone();
        Box::pin(background(async move { store.get(id).await }))
    })
}

fn searcher(media: &Arc<DemoMediaStore>) -> MediaSearcher {
    let media = media.clone();
    Rc::new(move |query| {
        let media = media.clone();
        Box::pin(background(async move { media.page(&query).await }))
    })
}

async fn existing(path: String) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    blocking(move || Path::new(&path).is_file().then_some(path)).await.flatten()
}

/// Compte de demonstration d'un ancien role : ses droits sont ceux de ce role, comme apres la migration.
fn account(role: Option<UserRole>) -> UserDto {
    let Some(role) = role else {
        return DemoUserAdminStore::default().current_user();
    };
    let name = match role {
        UserRole::Host => "julie",
        UserRole::Observer => "visiteur",
        UserRole::Programmer => "marc",
        _ => "admin",
    };
    UserDto {
        id: 0,
        username: name.to_owned(),
        display_name: name.to_owned(),
        role,
        is_enabled: true,
        allowed_stations: Vec::new(),
        last_login_utc: None,
        is_super_admin: None,
        rules: None,
    }
}
