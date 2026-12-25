//! Porte de `Encoders/EncoderProfileService.cs`.

use std::collections::{HashMap, HashSet};

use radio_contracts::text::{is_blank, len, parse_int};
use radio_contracts::{
    BroadcastOutputDto, BroadcastOutputUpsertDto, DateTime, EncoderProfileDto, EncoderSignalSource, EncoderStatusDto, ItemKind,
    MetadataMode, StreamCodec, StreamServerKind,
};
use radio_server_data::{DbError, EncoderProfileRow, NowPlayingSettingsRow, RadioDb, RadioDbContext, Tracked, params};
use radio_server_encoders::{NowPlayingOptions, parse_stream_codec};

use super::relay_rules;
use crate::error::{CoreError, Result};
use crate::support::count32;

/// Options de « encoder add », cles en minuscules et sans « -- » ; une option sans valeur a une valeur vide.
pub type CommandLineOptions = HashMap<String, String>;

/// Titrage regle depuis l'administration.
#[derive(Debug, Clone)]
pub struct NowPlayingDisplay<'d> {
    pub title_format: &'d str,
    pub default_display: Option<&'d str>,
    pub kinds: &'d [ItemKind],
    pub reset_on_other_kinds: bool,
}

/// Profils d'encodeurs et reglages now-playing d'une station, en base. Validation avant ecriture.
#[derive(Clone)]
pub struct EncoderProfileService {
    db: RadioDb,
}

impl EncoderProfileService {
    pub fn new(db: &RadioDb) -> Self {
        EncoderProfileService { db: db.clone() }
    }

    /// Enregistre un profil, retrouve par son identifiant, sinon par son nom.
    pub async fn save(&self, dto: &EncoderProfileDto) -> Result<EncoderProfileDto> {
        validate(dto)?;
        let mut dto = dto.clone();
        if dto.server_kind == StreamServerKind::Icecast2 {
            dto.mount = slash(Some(&dto.mount)).unwrap_or_default();
            dto.metadata_mount = slash(dto.metadata_mount.as_deref());
        }
        let mut db = self.db.context();
        let mine = db
            .query::<EncoderProfileRow>()
            .filter("`StationId` = ?", params![dto.station_id])
            .filter_if(dto.id > 0, "`Id` = ?", params![dto.id])
            .filter_if(dto.id <= 0, "`Name` = ?", params![dto.name.as_str()]);
        if let Some(mut row) = mine.tracked_first().await? {
            check_relays_after_change(&mut db, &row, &dto).await?;
            row.apply(&dto);
            db.update(&mut row).await?;
            return Ok(row.to_dto());
        }
        let mut row = EncoderProfileRow {
            station_id: dto.station_id,
            ..Default::default()
        };
        row.apply(&dto);
        db.add(&mut row).await?;
        Ok(row.to_dto())
    }

    pub async fn get(&self, station_id: i32) -> std::result::Result<Vec<EncoderProfileDto>, DbError> {
        self.profiles(station_id, false).await
    }

    /// Les sorties que le serveur encode lui-meme : les sorties relayees (ADR-0051) sont tenues par le processus de secours.
    pub async fn get_server_encoders(&self, station_id: i32) -> std::result::Result<Vec<EncoderProfileDto>, DbError> {
        self.profiles(station_id, true).await
    }

    async fn profiles(&self, station_id: i32, encoded_here: bool) -> std::result::Result<Vec<EncoderProfileDto>, DbError> {
        let mut db = self.db.context();
        let rows = db
            .query::<EncoderProfileRow>()
            .filter("`StationId` = ?", params![station_id])
            .filter_if(encoded_here, "`RelayFromMount` IS NULL", params![])
            .order_by("`Name`")
            .to_list()
            .await?;
        Ok(rows.iter().map(EncoderProfileRow::to_dto).collect())
    }

    /// Sorties relayees de la station : identifiant de la sortie, montage local recopie.
    pub async fn get_relays(&self, station_id: i32) -> std::result::Result<HashMap<i64, String>, DbError> {
        let relayed = "SELECT `Id`, `RelayFromMount` FROM `EncoderProfiles` WHERE `StationId` = ? AND `RelayFromMount` IS NOT NULL";
        let rows = self.db.context().rows::<(i64, String)>(relayed, &params![station_id]).await?;
        Ok(rows.into_iter().collect())
    }

    /// Nombre de relais actifs : chacun est un auditeur du montage local, a retirer du compte des auditeurs.
    pub async fn count_active_relays(&self, station_id: i32) -> std::result::Result<i32, DbError> {
        let mut db = self.db.context();
        let active = db.query::<EncoderProfileRow>().filter(
            "`StationId` = ? AND `RelayFromMount` IS NOT NULL AND `IsEnabled`",
            params![station_id],
        );
        Ok(count32(active.count().await?))
    }

    /// Pose ou retire (`None`, « - », « off ») le relais d'une sortie depuis un montage local (ADR-0051). [`CoreError::Argument`], sans rien ecrire, si le
    /// format differe ou si le montage n'existe pas. Rend le montage retenu.
    pub async fn set_relay(&self, station_id: i32, name: &str, mount: Option<&str>) -> Result<Option<String>> {
        let mut db = self.db.context();
        let mut rows = db
            .query::<EncoderProfileRow>()
            .filter("`StationId` = ?", params![station_id])
            .tracked_list()
            .await?;
        let at = rows.iter().position(|r| r.name == name);
        let at = at.ok_or_else(|| CoreError::argument(format!("Sortie inconnue : {name}")))?;
        let wanted = relay_rules::normalize(mount);
        if let Some(wanted) = &wanted {
            check_new_relay(&rows, &rows[at], wanted)?;
        }
        let row = &mut rows[at];
        if row.relay_from_mount == wanted {
            return Ok(wanted);
        }
        row.relay_from_mount.clone_from(&wanted);
        row.updated_at_utc = DateTime::utc_now();
        db.update(row).await?;
        Ok(wanted)
    }

    async fn by_name(
        db: &mut RadioDbContext,
        station_id: i32,
        name: &str,
    ) -> std::result::Result<Option<Tracked<EncoderProfileRow>>, DbError> {
        db.query::<EncoderProfileRow>()
            .filter("`StationId` = ? AND `Name` = ?", params![station_id, name])
            .tracked_first()
            .await
    }

    pub async fn delete(&self, station_id: i32, name: &str) -> std::result::Result<bool, DbError> {
        let mut db = self.db.context();
        let Some(row) = Self::by_name(&mut db, station_id, name).await? else {
            return Ok(false);
        };
        db.remove(&*row).await?;
        Ok(true)
    }

    pub async fn set_enabled(&self, station_id: i32, name: &str, enabled: bool) -> std::result::Result<bool, DbError> {
        let mut db = self.db.context();
        let Some(mut row) = Self::by_name(&mut db, station_id, name).await? else {
            return Ok(false);
        };
        row.is_enabled = enabled;
        row.updated_at_utc = DateTime::utc_now();
        db.update(&mut row).await?;
        Ok(true)
    }

    // ------------------------------------------------------------------ sorties de diffusion vues du poste (ADR-0041, contrat 1.7)

    /// Profil vu du poste : sans le mot de passe (seulement s'il y en a un), avec l'etat du flux s'il tourne.
    pub fn to_output(p: &EncoderProfileDto, status: Option<EncoderStatusDto>) -> BroadcastOutputDto {
        let p = p.clone();
        BroadcastOutputDto {
            id: p.id,
            name: p.name,
            is_enabled: p.is_enabled,
            server_kind: p.server_kind,
            host: p.host,
            port: p.port,
            mount: p.mount,
            user: p.user,
            password_set: !p.password.is_empty(),
            codec: p.codec,
            bitrate_kbps: p.bitrate_kbps,
            sample_rate: p.sample_rate,
            channels: p.channels,
            stream_name: p.stream_name,
            description: p.description,
            genre: p.genre,
            url: p.url,
            is_public: p.is_public,
            metadata_mode: p.metadata_mode,
            metadata_delay_seconds: p.metadata_delay_seconds,
            metadata_mount: p.metadata_mount,
            signal_source: p.signal_source,
            status,
        }
    }

    pub async fn get_by_id(&self, station_id: i32, id: i64) -> std::result::Result<Option<EncoderProfileDto>, DbError> {
        let mut db = self.db.context();
        let row = db
            .query::<EncoderProfileRow>()
            .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
            .first()
            .await?;
        Ok(row.map(|r| r.to_dto()))
    }

    /// Profil complet a partir de ce qu'envoie le poste : mot de passe absent = celui deja enregistre ; processeur externe et arguments FFmpeg (reglages
    /// de la ligne de commande) gardes. Rien n'est ecrit. [`CoreError::Argument`] pour une sortie inconnue ou invalide.
    pub async fn resolve_output(&self, station_id: i32, d: &BroadcastOutputUpsertDto) -> Result<EncoderProfileDto> {
        let existing = if d.id > 0 {
            let found = self.get_by_id(station_id, d.id).await?;
            Some(found.ok_or_else(|| CoreError::argument("Sortie introuvable : actualisez la liste."))?)
        } else {
            None
        };
        let clean = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let (id, kept_password, processor_command, extra_ffmpeg_args) = match existing {
            Some(e) => (e.id, e.password, e.processor_command, e.extra_ffmpeg_args),
            None => Default::default(),
        };
        let p = EncoderProfileDto {
            id,
            station_id,
            name: d.name.trim().to_owned(),
            is_enabled: d.is_enabled,
            server_kind: d.server_kind,
            host: d.host.trim().to_owned(),
            port: d.port,
            mount: if d.server_kind == StreamServerKind::Icecast2 {
                slash(Some(&d.mount)).unwrap_or_default()
            } else {
                d.mount.trim().to_owned()
            },
            user: clean(Some(&d.user)).unwrap_or_else(|| "source".to_owned()),
            password: d.password.clone().unwrap_or(kept_password),
            codec: d.codec,
            bitrate_kbps: d.bitrate_kbps,
            sample_rate: d.sample_rate,
            channels: d.channels,
            stream_name: clean(d.stream_name.as_deref()),
            description: clean(d.description.as_deref()),
            genre: clean(d.genre.as_deref()),
            url: clean(d.url.as_deref()),
            is_public: d.is_public,
            metadata_mode: d.metadata_mode,
            metadata_delay_seconds: d.metadata_delay_seconds,
            processor_command,
            extra_ffmpeg_args,
            metadata_mount: clean(d.metadata_mount.as_deref()),
            signal_source: d.signal_source,
        };
        validate(&p)?;
        if len(&p.name) > 64 {
            return Err(CoreError::argument("Nom de sortie : 64 caractères au plus."));
        }
        Ok(p)
    }

    /// Enregistre une sortie (creation ou modification) ; refuse un nom deja pris par une autre sortie ([`CoreError::InvalidOperation`], 409).
    pub async fn save_output(&self, station_id: i32, d: &BroadcastOutputUpsertDto) -> Result<EncoderProfileDto> {
        let p = self.resolve_output(station_id, d).await?;
        let mut db = self.db.context();
        let homonym = db.query::<EncoderProfileRow>().filter(
            "`StationId` = ? AND `Name` = ? AND `Id` <> ?",
            params![station_id, p.name.as_str(), p.id],
        );
        if homonym.any().await? {
            return Err(CoreError::invalid(format!(
                "Une sortie s'appelle déjà « {} » : choisissez un autre nom.",
                p.name
            )));
        }
        self.save(&p).await
    }

    pub async fn delete_by_id(&self, station_id: i32, id: i64) -> std::result::Result<Option<EncoderProfileDto>, DbError> {
        let mut db = self.db.context();
        let row = db
            .query::<EncoderProfileRow>()
            .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
            .first()
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        db.remove(&row).await?;
        Ok(Some(row.to_dto()))
    }

    pub async fn get_now_playing(&self, station_id: i32, station_code: &str) -> std::result::Result<NowPlayingOptions, DbError> {
        Ok(match self.get_now_playing_row(station_id).await? {
            Some(row) => to_options(&row, station_code),
            None => NowPlayingOptions {
                default_display: Some(station_code.to_owned()),
                ..Default::default()
            },
        })
    }

    pub async fn save_now_playing(&self, station_id: i32, options: &NowPlayingOptions) -> std::result::Result<(), DbError> {
        self.write_now_playing(station_id, |row| {
            row.title_format.clone_from(&options.title_format);
            row.default_display.clone_from(&options.default_display);
            row.kinds = join(&options.kinds);
            row.reset_on_other_kinds = options.reset_on_other_kinds;
            row.text_file.clone_from(&options.text_file);
            row.json_file.clone_from(&options.json_file);
            row.xml_file.clone_from(&options.xml_file);
            row.webhook_url.clone_from(&options.webhook_url);
        })
        .await?;
        Ok(())
    }

    /// Ligne brute de titrage pour l'ecran d'administration (texte par defaut vide = code de la station) ; `None` quand la station garde les valeurs par
    /// defaut.
    pub async fn get_now_playing_row(&self, station_id: i32) -> std::result::Result<Option<NowPlayingSettingsRow>, DbError> {
        self.db
            .context()
            .query::<NowPlayingSettingsRow>()
            .filter("`StationId` = ?", params![station_id])
            .first()
            .await
    }

    async fn write_now_playing(
        &self,
        station_id: i32,
        change: impl FnOnce(&mut NowPlayingSettingsRow),
    ) -> std::result::Result<NowPlayingSettingsRow, DbError> {
        let mut db = self.db.context();
        let found = db
            .query::<NowPlayingSettingsRow>()
            .filter("`StationId` = ?", params![station_id])
            .tracked_first()
            .await?;
        if let Some(mut row) = found {
            change(&mut row);
            row.updated_at_utc = DateTime::utc_now();
            db.update(&mut row).await?;
            return Ok(row.into_inner());
        }
        let mut row = NowPlayingSettingsRow {
            station_id,
            ..Default::default()
        };
        change(&mut row);
        row.updated_at_utc = DateTime::utc_now();
        db.add(&mut row).await?;
        Ok(row)
    }

    /// Titrage regle depuis l'administration : format, texte par defaut, natures titrees et comportement des autres. Les fichiers et le webhook (reglables
    /// par l'API et la CLI) restent tels quels. Rend les reglages enregistres.
    pub async fn save_now_playing_display(
        &self,
        station_id: i32,
        station_code: &str,
        display: &NowPlayingDisplay<'_>,
    ) -> Result<NowPlayingOptions> {
        let title_format = display.title_format.trim();
        let default_display = display.default_display.map(str::trim).filter(|t| !t.is_empty());
        if title_format.is_empty() {
            return Err(CoreError::argument(
                "Format du titre obligatoire (par exemple « {artist} - {title} »).",
            ));
        }
        if len(title_format) > 128 {
            return Err(CoreError::argument("Format du titre : 128 caractères au plus."));
        }
        if default_display.is_some_and(|t| len(t) > 128) {
            return Err(CoreError::argument("Texte par défaut : 128 caractères au plus."));
        }
        if display.kinds.is_empty() {
            return Err(CoreError::argument(
                "Cochez au moins une nature d'élément : sans elle, le titre ne changerait plus jamais.",
            ));
        }
        let mut kinds = display.kinds.to_vec();
        kinds.sort();
        kinds.dedup();
        let row = self
            .write_now_playing(station_id, |row| {
                row.title_format = title_format.to_owned();
                row.default_display = default_display.map(str::to_owned);
                row.reset_on_other_kinds = display.reset_on_other_kinds;
                row.kinds = join(&kinds);
            })
            .await?;
        Ok(to_options(&row, station_code))
    }

    /// Construit le profil a partir des options de la ligne de commande (« encoder add ») : une option absente garde la valeur du profil existant du meme
    /// nom, sinon la valeur par defaut. --codec mp3|aac|opus|flac ; --metadata off|immediate|delayed ; --metadata-mount /live (mount public des titres ;
    /// « - » l'efface) ; --source traite|brut (ADR-0041). [`CoreError::Argument`] avec un message lisible.
    pub fn from_options(
        station_id: i32,
        station_name: &str,
        name: &str,
        options: &CommandLineOptions,
        existing: Option<&EncoderProfileDto>,
    ) -> Result<EncoderProfileDto> {
        let given = |key: &str| options.get(key).map(String::as_str);
        let has = |key: &str| options.contains_key(key);
        // Ce que la ligne de commande ne dit pas : la sortie du meme nom, sinon les valeurs d'une sortie neuve.
        let base = existing.cloned().unwrap_or_else(|| {
            let new = EncoderProfileRow {
                station_id,
                ..Default::default()
            };
            new.to_dto()
        });
        let text = |key: &str, kept: &str| given(key).unwrap_or(kept).to_owned();
        let optional = |key: &str, kept: Option<String>| given(key).map(str::to_owned).or(kept);
        let int = |key: &str, kept: i32| given(key).and_then(parse_int).unwrap_or(kept);
        Ok(EncoderProfileDto {
            id: base.id,
            station_id,
            name: name.to_owned(),
            is_enabled: !has("disabled") && base.is_enabled,
            server_kind: match given("kind") {
                Some(kind) if kind.to_lowercase().starts_with("shout") => StreamServerKind::Shoutcast,
                Some(_) => StreamServerKind::Icecast2,
                None => base.server_kind,
            },
            host: text("host", &base.host),
            port: int("port", base.port),
            mount: text("mount", &base.mount),
            user: text("user", &base.user),
            password: text("password", &base.password),
            codec: given("codec")
                .map(|c| parse_stream_codec(Some(c)))
                .transpose()?
                .unwrap_or(base.codec),
            bitrate_kbps: int("bitrate", base.bitrate_kbps),
            sample_rate: int("rate", base.sample_rate),
            channels: if has("mono") { 1 } else { base.channels },
            stream_name: optional("stream-name", base.stream_name).or_else(|| Some(station_name.to_owned())),
            description: optional("description", base.description),
            genre: optional("genre", base.genre),
            url: optional("url", base.url),
            is_public: has("public") || base.is_public,
            metadata_mode: given("metadata")
                .map(parse_metadata_mode)
                .transpose()?
                .unwrap_or(base.metadata_mode),
            metadata_delay_seconds: int("delay", base.metadata_delay_seconds),
            processor_command: optional("processor", base.processor_command),
            extra_ffmpeg_args: optional("ffmpeg-args", base.extra_ffmpeg_args),
            metadata_mount: match given("metadata-mount").map(str::trim) {
                Some("" | "-" | "none") => None,
                Some(mount) => Some(mount.to_owned()),
                None => base.metadata_mount,
            },
            signal_source: given("source").map(parse_signal_source).transpose()?.unwrap_or(base.signal_source),
        })
    }
}

fn check_new_relay(rows: &[Tracked<EncoderProfileRow>], row: &EncoderProfileRow, wanted: &str) -> Result<()> {
    let same_target = |r: &EncoderProfileRow| {
        r.id != row.id
            && r.relay_from_mount.is_some()
            && r.server_kind == row.server_kind
            && r.host == row.host
            && r.port == row.port
            && r.mount == row.mount
    };
    if rows.iter().any(|r| same_target(r)) {
        return Err(CoreError::argument(format!(
            "Une autre sortie relaie déjà vers {}:{}{}.",
            row.host, row.port, row.mount
        )));
    }
    let profiles: Vec<EncoderProfileDto> = rows.iter().map(|r| r.to_dto()).collect();
    let source = relay_rules::find_source(&profiles, wanted, row.id);
    let source_is_relayed = source.is_some_and(|s| rows.iter().any(|r| r.id == s.id && r.relay_from_mount.is_some()));
    if let Some(refusal) = relay_rules::refusal(&row.to_dto(), source, wanted, source_is_relayed) {
        return Err(CoreError::argument(format!("Relais refusé : {refusal}")));
    }
    let own = slash(Some(&row.mount));
    let copied = |r: &EncoderProfileRow| {
        r.server_kind == StreamServerKind::Icecast2
            && row.server_kind == StreamServerKind::Icecast2
            && relay_rules::normalize(r.relay_from_mount.as_deref()) == own
    };
    if own.is_some() && rows.iter().any(|r| copied(r)) {
        return Err(CoreError::argument(format!(
            "Relais refusé : d'autres sorties recopient déjà le montage {} de « {} ».",
            row.mount, row.name
        )));
    }
    Ok(())
}

/// Une sortie change alors qu'un relais depend d'elle (elle est relayee, ou elle est la source d'un relais) : refus clair si le format ne colle plus,
/// plutot qu'un relais que le processus de secours refuserait ensuite de lancer (ADR-0051).
async fn check_relays_after_change(db: &mut RadioDbContext, row: &EncoderProfileRow, updated: &EncoderProfileDto) -> Result<()> {
    let rows = db
        .query::<EncoderProfileRow>()
        .filter("`StationId` = ?", params![row.station_id])
        .to_list()
        .await?;
    let updated = EncoderProfileDto {
        id: row.id,
        ..updated.clone()
    };
    if let Some(from) = &row.relay_from_mount {
        let with_change: Vec<EncoderProfileDto> = rows
            .iter()
            .map(|r| if r.id == row.id { updated.clone() } else { r.to_dto() })
            .collect();
        let source = relay_rules::find_source(&with_change, from, row.id);
        if let Some(refusal) = relay_rules::refusal(&updated, source, from, false) {
            return Err(CoreError::argument(format!(
                "Sortie relayée depuis {from} : {refusal} Retirez d'abord le relais."
            )));
        }
    }
    let Some(own_mount) = relay_rules::normalize(Some(&row.mount)) else {
        return Ok(());
    };
    if row.server_kind != StreamServerKind::Icecast2 {
        return Ok(());
    }
    for relayed in rows
        .iter()
        .filter(|r| r.id != row.id && r.relay_from_mount.as_ref() == Some(&own_mount))
    {
        if relay_rules::normalize(Some(&updated.mount)).as_ref() != Some(&own_mount) {
            return Err(CoreError::argument(format!(
                "La sortie « {} » recopie le montage {own_mount} : retirez d'abord son relais.",
                relayed.name
            )));
        }
        if let Some(refusal) = relay_rules::refusal(&relayed.to_dto(), Some(&updated), &own_mount, false) {
            return Err(CoreError::argument(format!(
                "La sortie « {} » recopie ce montage : {refusal} Retirez d'abord son relais.",
                relayed.name
            )));
        }
    }
    Ok(())
}

fn join(kinds: &[ItemKind]) -> String {
    let names: Vec<String> = kinds.iter().map(ItemKind::to_string).collect();
    names.join(",")
}

/// Ligne en base vers les options. Une nature inconnue (ecrite par un serveur plus recent) est ignoree ; si aucune n'est reconnue alors que la ligne en
/// nomme, la musique seule (la valeur par defaut) plutot qu'un titre qui ne changerait plus jamais.
pub(crate) fn to_options(r: &NowPlayingSettingsRow, station_code: &str) -> NowPlayingOptions {
    let names: Vec<&str> = r.kinds.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
    let mut seen = HashSet::new();
    let mut kinds: Vec<ItemKind> = names
        .iter()
        .filter_map(|n| ItemKind::parse(n))
        .filter(|k| !matches!(k, ItemKind::Unknown(_)) && seen.insert(*k))
        .collect();
    if kinds.is_empty() && !names.is_empty() {
        kinds.push(ItemKind::Music);
    }
    NowPlayingOptions {
        title_format: r.title_format.clone(),
        default_display: Some(r.default_display.clone().unwrap_or_else(|| station_code.to_owned())),
        kinds,
        text_file: r.text_file.clone(),
        json_file: r.json_file.clone(),
        xml_file: r.xml_file.clone(),
        webhook_url: r.webhook_url.clone(),
        reset_on_other_kinds: r.reset_on_other_kinds,
    }
}

/// Refus d'un profil qui ne pourrait pas diffuser.
pub fn validate(d: &EncoderProfileDto) -> Result<()> {
    let icecast = d.server_kind == StreamServerKind::Icecast2;
    let refusal = if is_blank(Some(&d.name)) {
        "Nom d'encodeur obligatoire."
    } else if is_blank(Some(&d.host)) {
        "Hôte obligatoire."
    } else if !(1..=65_535).contains(&d.port) {
        "Port invalide."
    } else if !(16..=512).contains(&d.bitrate_kbps) {
        "Débit entre 16 et 512 kb/s."
    } else if !matches!(d.sample_rate, 44_100 | 48_000) {
        "Fréquence d'échantillonnage : 44100 ou 48000."
    } else if !matches!(d.channels, 1 | 2) {
        "Canaux : 1 ou 2."
    } else if icecast && is_blank(Some(&d.mount)) {
        "Point de montage obligatoire pour Icecast."
    } else if d.metadata_mode == MetadataMode::Delayed && !(0..=120).contains(&d.metadata_delay_seconds) {
        "Délai de métadonnées entre 0 et 120 s."
    } else if matches!(d.codec, StreamCodec::Opus | StreamCodec::Flac) && d.server_kind == StreamServerKind::Shoutcast {
        "SHOUTcast n'accepte ni Opus ni FLAC (MP3 ou AAC)."
    } else if !is_blank(d.metadata_mount.as_deref()) && !icecast {
        "Le mount des titres (--metadata-mount) ne vaut que pour Icecast."
    } else if d.codec == StreamCodec::Flac && d.metadata_mode != MetadataMode::Off && is_blank(d.metadata_mount.as_deref()) {
        // Icecast ignore /admin/metadata sur un mount Ogg : un flux FLAC n'a de titres que si un mount public les recoit (par exemple tenu par un
        // traitement externe qui relit le flux FLAC).
        "Sur un flux FLAC (Ogg), Icecast ignore la mise à jour de titre : indiquez le mount public qui les reçoit (--metadata-mount /live) ou --metadata off."
    } else {
        return Ok(());
    };
    Err(CoreError::argument(refusal))
}

/// « /live » depuis « live » ou « /live » ; `None` si vide.
fn slash(mount: Option<&str>) -> Option<String> {
    let mount = mount.unwrap_or_default().trim();
    (!mount.is_empty()).then(|| format!("/{}", mount.trim_start_matches('/')))
}

/// « traite » / « traité » / « processed » ou « brut » / « dry » (ADR-0041).
pub fn parse_signal_source(text: &str) -> Result<EncoderSignalSource> {
    match text.trim().to_lowercase().as_str() {
        "traite" | "traité" | "processed" | "stereotool" => Ok(EncoderSignalSource::Processed),
        "brut" | "dry" | "raw" => Ok(EncoderSignalSource::Dry),
        _ => Err(CoreError::argument(format!("Signal inconnu : « {text} » (traité ou brut)."))),
    }
}

/// Libelle francais du signal d'un encodeur.
pub fn signal_label(source: EncoderSignalSource) -> &'static str {
    if source == EncoderSignalSource::Dry { "brut" } else { "traité" }
}

fn parse_metadata_mode(text: &str) -> Result<MetadataMode> {
    let named = MetadataMode::ALL
        .iter()
        .find(|m| m.name().is_some_and(|n| n.eq_ignore_ascii_case(text.trim())));
    named
        .copied()
        .ok_or_else(|| CoreError::argument(format!("Mode de métadonnées inconnu : « {text} » (off, immediate ou delayed).")))
}
