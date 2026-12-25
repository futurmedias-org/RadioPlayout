//! Porte de `Encoders/HouseIcecast.cs`.

use std::fmt;

use radio_contracts::text::{eq_ignore_case, parse_int, upper};
use radio_contracts::{EncoderProfileDto, EncoderSignalSource, MetadataMode, StreamCodec, StreamServerKind};
use radio_server_data::{DbError, EncoderProfileRow, RadioDb, ServerSettingsStore, params};

use super::EncoderProfileService;
use crate::error::Result;

/// Icecast « maison » connu du serveur (ADR-0049) : celui du chart Helm (`icecast.enabled`, variables remplies par le chart) ou tout Icecast declare
/// par `RADIO_ICECAST_HOST`, `RADIO_ICECAST_PORT` (8000), `RADIO_ICECAST_SOURCE_PASSWORD`, `RADIO_ICECAST_SOURCE_USER` (source) et
/// `RADIO_ICECAST_PUBLIC_URL` (adresse publique des points de montage, facultative). Chaque station hebergee y diffuse sur `/<code en minuscules>`.
#[derive(Clone, PartialEq, Eq)]
pub struct HouseIcecastOptions {
    pub host: String,
    pub port: i32,
    pub source_password: Option<String>,
    pub public_url: Option<String>,
    pub source_user: String,
}

impl HouseIcecastOptions {
    /// Nom de l'encodeur cree automatiquement (« web-auto » si une autre sortie porte deja ce nom).
    pub const ENCODER_NAME: &str = "web";
    pub const FALLBACK_ENCODER_NAME: &str = "web-auto";
    pub const BITRATE_KBPS: i32 = 128;

    pub fn new(host: impl Into<String>) -> Self {
        HouseIcecastOptions {
            host: host.into(),
            port: 8000,
            source_password: None,
            public_url: None,
            source_user: "source".to_owned(),
        }
    }

    /// Lit les variables (`get` les recoit sans le prefixe RADIO_) ; `None` sans hote.
    pub fn from_config(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let trimmed = |name: &str| get(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let defaults = Self::new(trimmed("ICECAST_HOST")?);
        Some(HouseIcecastOptions {
            port: get("ICECAST_PORT")
                .and_then(|p| parse_int(&p))
                .filter(|p| (1..65_536).contains(p))
                .unwrap_or(defaults.port),
            source_password: get("ICECAST_SOURCE_PASSWORD").filter(|p| !p.is_empty()),
            public_url: trimmed("ICECAST_PUBLIC_URL").map(|url| url.trim_end_matches('/').to_owned()),
            source_user: trimmed("ICECAST_SOURCE_USER").unwrap_or(defaults.source_user),
            host: defaults.host,
        })
    }

    /// Point de montage d'une station : « /radio » pour RADIO.
    pub fn mount_for(station_code: &str) -> String {
        format!("/{}", station_code.trim().to_lowercase())
    }

    /// Adresse publique du flux d'une station (« `https://flux.example.org/radio` ») ; `None` sans adresse publique connue.
    pub fn public_url_for(&self, station_code: &str) -> Option<String> {
        let url = self.public_url.as_ref()?;
        Some(url.clone() + &Self::mount_for(station_code))
    }

    /// Vrai si la sortie vise cet Icecast : Icecast 2, meme port, meme hote (ou son nom complet « hote.namespace.svc… »).
    pub fn targets(&self, p: &EncoderProfileDto) -> bool {
        p.server_kind == StreamServerKind::Icecast2 && p.port == self.port && self.host_matches(&p.host)
    }

    /// Adresse d'ecoute d'une sortie vers cet Icecast (« `https://flux.example.org/radio` ») ; `None` pour une autre cible, ou sans adresse publique connue.
    pub fn listen_url(&self, p: &EncoderProfileDto) -> Option<String> {
        let url = self.public_url.as_ref().filter(|_| self.targets(p))?;
        Some(format!("{url}/{}", p.mount.trim_start_matches('/')))
    }

    /// Vrai si l'adresse enregistree vient d'une ancienne adresse publique du serveur : elle finit par le point de montage, sans etre l'adresse actuelle.
    /// Un site saisi a la main (« `https://radio.example.com` ») n'y ressemble pas et n'est jamais remplace.
    pub fn listen_url_outdated(&self, p: &EncoderProfileDto) -> bool {
        let (Some(current), Some(url)) = (self.listen_url(p), &p.url) else {
            return false;
        };
        let end = format!("/{}", p.mount.trim_start_matches('/'));
        !eq_ignore_case(url, &current) && upper(url.trim_end_matches('/')).ends_with(&upper(&end))
    }

    fn host_matches(&self, host: &str) -> bool {
        let host = upper(host.trim());
        let own = upper(&self.host);
        host == own || host.strip_prefix(&own).is_some_and(|rest| rest.starts_with('.'))
    }
}

impl fmt::Display for HouseIcecastOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)?;
        if let Some(url) = &self.public_url {
            write!(f, ", public {url}")?;
        }
        if self.source_password.is_none() {
            f.write_str(", sans mot de passe source")?;
        }
        Ok(())
    }
}

/// Sans le mot de passe.
impl fmt::Debug for HouseIcecastOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HouseIcecastOptions({self})")
    }
}

/// Ce que [`HouseIcecast::ensure_encoder`] a fait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HouseEncoderOutcome {
    Created,
    Refreshed,
    AlreadyPresent,
    NoPassword,
}

/// Encodeur « web » automatique (ADR-0049) : au demarrage d'une station hebergee, si elle n'a encore aucune sortie vers l'Icecast maison (meme hote et
/// port) ni vers son point de montage, une sortie MP3 128 kb/s vers `/<code>` est creee. Une sortie reglee a la main n'est jamais ecrasee : seule la
/// sortie creee ici, tant que personne ne l'a modifiee (date d'enregistrement inchangee, cle `icecast.autoEncoder:CODE`), suit un changement d'hote, de
/// port ou de mot de passe de l'Icecast maison. Supprimee a la main, elle revient au prochain demarrage de la station : la desactiver pour s'en passer.
#[derive(Clone)]
pub struct HouseIcecast {
    db: RadioDb,
    options: HouseIcecastOptions,
}

impl HouseIcecast {
    pub fn new(db: &RadioDb, options: HouseIcecastOptions) -> Self {
        HouseIcecast { db: db.clone(), options }
    }

    pub fn options(&self) -> &HouseIcecastOptions {
        &self.options
    }

    /// Cle de suivi de la sortie creee automatiquement : « identifiant|date d'enregistrement (ticks) ».
    pub fn tracking_key(station_code: &str) -> String {
        format!("icecast.autoEncoder:{station_code}")
    }

    pub async fn ensure_encoder(
        &self,
        station_id: i32,
        station_code: &str,
        station_name: &str,
    ) -> Result<(HouseEncoderOutcome, Option<EncoderProfileDto>)> {
        let o = &self.options;
        let settings = ServerSettingsStore::new(&self.db);
        let service = EncoderProfileService::new(&self.db);
        let mount = HouseIcecastOptions::mount_for(station_code);
        let rows = self
            .db
            .context()
            .query::<EncoderProfileRow>()
            .filter("`StationId` = ?", params![station_id])
            .to_list()
            .await?;

        // Sortie creee ici et jamais retouchee : elle suit l'Icecast maison (hote, port, mot de passe).
        let tracked = settings.get(&Self::tracking_key(station_code)).await?;
        if let Some((id, ticks)) = tracked.as_deref().and_then(parse_tracking)
            && let Some(auto) = rows.iter().find(|r| r.id == id)
            && auto.updated_at_utc.ticks() == ticks
        {
            let current = auto.to_dto();
            let url_outdated = o.listen_url_outdated(&current);
            let stale = auto.host != o.host
                || auto.port != o.port
                || auto.user != o.source_user
                || o.source_password.as_ref().is_some_and(|p| auto.password != *p)
                || url_outdated;
            if !stale {
                return Ok((HouseEncoderOutcome::AlreadyPresent, Some(current)));
            }
            let refreshed = EncoderProfileDto {
                host: o.host.clone(),
                port: o.port,
                user: o.source_user.clone(),
                password: o.source_password.clone().unwrap_or_else(|| auto.password.clone()),
                url: if url_outdated { o.listen_url(&current) } else { auto.url.clone() },
                ..current
            };
            let saved = service.save(&refreshed).await?;
            self.track(&settings, station_code, saved.id).await?;
            return Ok((HouseEncoderOutcome::Refreshed, Some(saved)));
        }

        let profiles: Vec<EncoderProfileDto> = rows.iter().map(EncoderProfileRow::to_dto).collect();
        let to_mount = |p: &EncoderProfileDto| p.server_kind == StreamServerKind::Icecast2 && eq_ignore_case(&p.mount, &mount);
        if let Some(existing) = profiles.iter().find(|p| o.targets(p) || to_mount(p)) {
            // Sortie retouchee a la main : rien d'autre ne change, seule une adresse d'ecoute perimee suit l'adresse publique du serveur. Au demarrage de
            // la station, avant ses encodeurs : aucune coupure de plus.
            if !o.listen_url_outdated(existing) {
                return Ok((HouseEncoderOutcome::AlreadyPresent, Some(existing.clone())));
            }
            let moved = EncoderProfileDto {
                url: o.listen_url(existing),
                ..existing.clone()
            };
            return Ok((HouseEncoderOutcome::Refreshed, Some(service.save(&moved).await?)));
        }
        let Some(password) = &o.source_password else {
            return Ok((HouseEncoderOutcome::NoPassword, None));
        };

        // Un nom libre : enregistrer sous un nom deja pris remplacerait une sortie reglee a la main.
        let taken = |name: &str| profiles.iter().any(|p| eq_ignore_case(&p.name, name));
        let numbered = (2..).map(|n| format!("{}-{n}", HouseIcecastOptions::FALLBACK_ENCODER_NAME));
        let name = [HouseIcecastOptions::ENCODER_NAME, HouseIcecastOptions::FALLBACK_ENCODER_NAME]
            .into_iter()
            .map(str::to_owned)
            .chain(numbered)
            .find(|name| !taken(name))
            .unwrap_or_default();
        let created = service
            .save(&EncoderProfileDto {
                id: 0,
                station_id,
                name,
                is_enabled: true,
                server_kind: StreamServerKind::Icecast2,
                host: o.host.clone(),
                port: o.port,
                mount,
                user: o.source_user.clone(),
                password: password.clone(),
                codec: StreamCodec::Mp3,
                bitrate_kbps: HouseIcecastOptions::BITRATE_KBPS,
                sample_rate: 48_000,
                channels: 2,
                stream_name: Some(station_name.to_owned()),
                description: None,
                genre: None,
                url: o.public_url_for(station_code),
                is_public: false,
                metadata_mode: MetadataMode::Delayed,
                metadata_delay_seconds: 8,
                processor_command: None,
                extra_ffmpeg_args: None,
                metadata_mount: None,
                signal_source: EncoderSignalSource::Processed,
            })
            .await?;
        self.track(&settings, station_code, created.id).await?;
        Ok((HouseEncoderOutcome::Created, Some(created)))
    }

    async fn track(&self, settings: &ServerSettingsStore, station_code: &str, id: i64) -> std::result::Result<(), DbError> {
        // Date relue en base (precision de la colonne : MariaDB garde la microseconde) : c'est elle que la comparaison retrouvera.
        let saved = self
            .db
            .context()
            .query::<EncoderProfileRow>()
            .filter("`Id` = ?", params![id])
            .first()
            .await?;
        let Some(saved) = saved else {
            // Supprimee entre-temps : plus rien a suivre.
            return Ok(());
        };
        let value = format!("{id}|{}", saved.updated_at_utc.ticks());
        settings.set(&Self::tracking_key(station_code), &value).await
    }

    /// Adresse publique du flux d'une station : la premiere sortie active vers l'Icecast maison, prolongee de son point de montage
    /// (`RADIO_ICECAST_PUBLIC_URL` + mount) ; `None` sans adresse publique ou sans sortie vers cet Icecast.
    pub fn stream_url(options: Option<&HouseIcecastOptions>, profiles: &[EncoderProfileDto]) -> Option<String> {
        let options = options?;
        let first = profiles
            .iter()
            .filter(|p| p.is_enabled && options.targets(p))
            .min_by_key(|p| p.id)?;
        options.listen_url(first)
    }
}

fn parse_tracking(value: &str) -> Option<(i64, i64)> {
    let (id, ticks) = value.split_once('|')?;
    Some((id.trim().parse().ok()?, ticks.trim().parse().ok()?))
}
