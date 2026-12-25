use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

use radio_contracts::text::{eq_ignore_case, upper};
use radio_contracts::{EncoderProfileDto, StreamCodec, StreamServerKind};
use radio_server_data::{DbError, EncoderProfileRow, RadioDb, list, params};
use reqwest::{Client, StatusCode, Url};

use super::secours_station::secours_profile;
use crate::encoders::{HouseIcecastOptions, relay_rules};
use crate::support::http_client;

/// Stations couvertes par le flux de secours, vues du serveur d'antenne (RADIO_SECOURS_STATIONS, posee par le chart quand `secours.enabled`). Le serveur ne parle jamais
/// au secours : son image a un tag a part et peut etre plus ancienne. Il sait seulement quelles stations sont censees etre couvertes et lit leurs sorties en base :
/// c'est ce qui decide si le secours a une source.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SecoursCoverage {
    all: bool,
    /// En majuscules.
    codes: HashSet<String>,
}

impl SecoursCoverage {
    /// « A,B », « * » pour toutes les stations ; vide ou absent : aucune, l'administration et les alertes ne parlent pas du secours.
    pub fn parse(selection: Option<&str>) -> Self {
        let text = selection.unwrap_or_default().trim();
        let all = text == "*";
        let codes = if all { "" } else { text }.split(',').map(str::trim).filter(|c| !c.is_empty());
        SecoursCoverage {
            all,
            codes: codes.map(upper).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.all && self.codes.is_empty()
    }

    pub fn covers(&self, station_code: &str) -> bool {
        self.all || self.codes.contains(&upper(station_code))
    }
}

/// Le secours d'une station couverte peut-il prendre le relais ?
#[derive(Debug, Clone, PartialEq)]
pub struct SecoursReadiness {
    pub station_code: String,
    pub mount: String,
    /// La sortie qui doit l'alimenter, meme desactivee.
    pub feed_id: Option<i64>,
    pub feed_name: Option<String>,
    /// Pourquoi il ne peut pas, en phrase d'exploitant, sans adresse.
    pub problem: Option<String>,
}

impl SecoursReadiness {
    pub fn can_take_over(&self) -> bool {
        self.problem.is_none()
    }

    /// Cette sortie alimente le secours en ce moment.
    pub fn feeds(&self, output_id: i64) -> bool {
        self.can_take_over() && self.feed_id == Some(output_id)
    }

    /// Regle du serveur : une sortie active vers /<code en minuscules> sur l'Icecast local, encodee ici (pas un relais), en MP3 ou AAC. C'est le seul montage auquel le
    /// chart donne un repli (values.yaml, secours.stations) : un autre montage local ne protegerait pas les auditeurs, meme si le processus de secours s'y rabat
    /// ([`select_primary`](super::select_primary)).
    pub fn evaluate(
        station_code: &str,
        profiles: &[EncoderProfileDto],
        relays: &BTreeMap<i64, String>,
        house: Option<&HouseIcecastOptions>,
    ) -> Self {
        let mount = HouseIcecastOptions::mount_for(station_code);
        let mut local: Vec<&EncoderProfileDto> = profiles
            .iter()
            .filter(|p| {
                p.server_kind == StreamServerKind::Icecast2
                    && !relays.contains_key(&p.id)
                    && house.is_none_or(|house| house.targets(p))
                    && relay_rules::normalize(Some(&p.mount)).is_some_and(|m| eq_ignore_case(&m, &mount))
            })
            .collect();
        local.sort_by_key(|p| p.id);
        let active = local.iter().find(|p| p.is_enabled);
        let feed = active.or(local.first()).copied();
        let problem = match (active, feed) {
            (Some(p), _) if matches!(p.codec, StreamCodec::Mp3 | StreamCodec::Aac) => None,
            (Some(p), _) => Some(format!(
                "La sortie « {} » vers {mount} est en {} : le repli d'Icecast ne prend que MP3 et AAC, le flux de secours ne peut pas prendre le relais.",
                p.name,
                p.codec.to_string().to_ascii_uppercase()
            )),
            (None, Some(p)) => Some(format!(
                "La sortie « {} » vers {mount} est désactivée : le flux de secours n'a plus de source et ne peut plus prendre le relais.",
                p.name
            )),
            (None, None) => Some(format!(
                "Aucune sortie vers {mount} : le flux de secours n'a pas de source et ne peut pas prendre le relais."
            )),
        };
        SecoursReadiness {
            station_code: station_code.to_owned(),
            mount,
            feed_id: feed.map(|p| p.id),
            feed_name: feed.map(|p| p.name.clone()),
            problem,
        }
    }
}

/// Montage recopie, par sortie relayee.
pub(super) fn relays_of<'r>(rows: impl IntoIterator<Item = &'r EncoderProfileRow>) -> BTreeMap<i64, String> {
    let relay = |r: &EncoderProfileRow| Some((r.id, r.relay_from_mount.clone()?));
    rows.into_iter().filter_map(relay).collect()
}

/// Lecture de l'etat du secours pour le serveur : une requete pour toutes les stations demandees, aucune sans station couverte.
#[derive(Clone)]
pub struct SecoursWatch {
    db: RadioDb,
    coverage: SecoursCoverage,
    house: Option<HouseIcecastOptions>,
}

impl SecoursWatch {
    pub fn new(db: &RadioDb, coverage: SecoursCoverage, house: Option<HouseIcecastOptions>) -> Self {
        SecoursWatch {
            db: db.clone(),
            coverage,
            house,
        }
    }

    pub fn coverage(&self) -> &SecoursCoverage {
        &self.coverage
    }

    pub fn house(&self) -> Option<&HouseIcecastOptions> {
        self.house.as_ref()
    }

    /// Etat d'une station d'apres ses sorties, deja lues ou telles qu'elles seraient apres un enregistrement ; `None` si elle n'est pas couverte (ou desactivee : elle
    /// est arretee, son secours aussi).
    pub fn evaluate(
        &self,
        station_code: &str,
        station_enabled: bool,
        profiles: &[EncoderProfileDto],
        relays: &BTreeMap<i64, String>,
    ) -> Option<SecoursReadiness> {
        (station_enabled && self.coverage.covers(station_code))
            .then(|| SecoursReadiness::evaluate(station_code, profiles, relays, self.house.as_ref()))
    }

    /// Au demarrage du serveur (complement ADR-0051 du 2026-11-08, relecture) : le secours de cette station a-t-il pu tenir l'antenne pendant l'arret ? Couverte par le
    /// chart, alimentee ([`SecoursReadiness`]), et le secours tourne : une source tient son montage sur l'Icecast local (son encodeur permanent, du silence en veille). Le
    /// montage est cache, absent de status-json : une requete d'auditeur bornee, sans lire le flux ([`source_on`]). Toute incertitude (base illisible, Icecast muet ou
    /// eteint, pas de source) repond non : jamais « passé pendant l'arrêt » sur une supposition. Aucune requete pour une station non couverte. Le texte dit pourquoi.
    pub async fn held_the_air(&self, station_id: i32, station_code: &str, probe_timeout: Duration) -> (bool, String) {
        if !self.coverage.covers(station_code) {
            return (false, "station hors de RADIO_SECOURS_STATIONS".to_owned());
        }
        let feed = match self.feed(station_id, station_code).await {
            Err(error) => return (false, format!("sorties non lues : {error}")),
            Ok(None) => {
                let mount = HouseIcecastOptions::mount_for(station_code);
                return (false, format!("pas de sortie locale active vers {mount} pour l'alimenter"));
            }
            Ok(Some(feed)) => feed,
        };
        let mount = secours_profile(&feed).mount;
        if source_on(&feed.host, feed.port, &mount, probe_timeout).await {
            (true, format!("sa source tient {mount}"))
        } else {
            let why = "secours arrêté ou en échec, station pas encore reprise par lui, Icecast injoignable";
            (false, format!("pas de source sur {mount} ({why})"))
        }
    }

    /// La sortie qui alimente le secours de la station (regle de [`SecoursReadiness::evaluate`]), `None` s'il ne peut pas prendre le relais.
    async fn feed(&self, station_id: i32, station_code: &str) -> Result<Option<EncoderProfileDto>, DbError> {
        let mut db = self.db.context();
        let rows = db
            .query::<EncoderProfileRow>()
            .filter("`StationId` = ?", params![station_id])
            .to_list()
            .await?;
        let mut profiles: Vec<_> = rows.iter().map(EncoderProfileRow::to_dto).collect();
        let readiness = SecoursReadiness::evaluate(station_code, &profiles, &relays_of(&rows), self.house.as_ref());
        let feed = profiles.iter().position(|p| readiness.feeds(p.id));
        Ok(feed.map(|at| profiles.swap_remove(at)))
    }

    /// Etat des stations couvertes, cle : code de la station en majuscules. Une station desactivee n'en demande pas : elle est arretee, son secours aussi.
    pub async fn read(&self, stations: &[(i32, String)]) -> Result<BTreeMap<String, SecoursReadiness>, DbError> {
        let covered: Vec<_> = stations.iter().filter(|(_, code)| self.coverage.covers(code)).collect();
        if covered.is_empty() {
            return Ok(BTreeMap::new());
        }
        let ids = list(covered.iter().map(|(id, _)| *id));
        let mut db = self.db.context();
        let rows = db
            .query::<EncoderProfileRow>()
            .filter("`StationId` IN ?", params![ids])
            .to_list()
            .await?;
        let state = |(id, code): &(i32, String)| {
            let own = || rows.iter().filter(|r| r.station_id == *id);
            let profiles: Vec<_> = own().map(EncoderProfileRow::to_dto).collect();
            let readiness = SecoursReadiness::evaluate(code, &profiles, &relays_of(own()), self.house.as_ref());
            (upper(code), readiness)
        };
        Ok(covered.into_iter().map(state).collect())
    }
}

/// Sans pool : une requete par station au demarrage, et la reponse jamais lue ferme sa connexion a l'abandon.
static HTTP: LazyLock<Client> = LazyLock::new(|| http_client().pool_max_idle_per_host(0).build().expect("client HTTP"));

/// Une source tient-elle ce montage Icecast (`SecoursProbe`) ? Requete d'auditeur sans lire le flux : 200 oui ; 404, rien dans la borne, connexion refusee : non.
pub async fn source_on(host: &str, port: i32, mount: &str, timeout: Duration) -> bool {
    let Ok(url) = Url::parse(&format!("http://{host}:{port}/{}", mount.trim_start_matches('/'))) else {
        return false;
    };
    let answer = tokio::time::timeout(timeout, HTTP.get(url).send()).await;
    matches!(answer, Ok(Ok(answer)) if answer.status() == StatusCode::OK)
}
