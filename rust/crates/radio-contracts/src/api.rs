//! Porté de `Api.cs`.

use serde_json::Value;

use crate::encoders::EncoderStatusDto;
use crate::media::CuePointsDto;
use crate::permissions::{AccountAccess, PermissionRuleDto, legacy_roles};
use crate::playout::{IncidentDto, StationStateDto};
use crate::time::DateTime;
use crate::voice_tracking::VoiceOverlayDto;
use crate::{record, wire_enum};

wire_enum! {
    /// Anciens roles fixes, du plus restreint au plus large. Ils ne decident plus de rien (contrat 1.21, ADR-0059) : un compte est une liste de regles (`PermissionRuleDto`).
    /// Le type reste pour les postes de moins de 1.21 et pour la colonne historique, qu'un retour arriere de l'image relit : voir `legacy_roles`. Jamais montre a l'ecran.
    pub enum UserRole {
        /// Lecture seule : etat, playlist, journaux.
        Observer = 0,
        /// Animateur : commandes d'antenne (play, fade, mode, playlist), cartwall, voice tracking, cue editor.
        Host = 1,
        /// Programmateur : horloges, grille, generation, evenements, encodeurs, now-playing, rapports.
        Programmer = 2,
        /// Administrateur : utilisateurs, prise d'antenne forcee, purges, configuration serveur.
        Admin = 3,
    }
}

record! {
    /// Connexion par mot de passe. Contrat 1.23 : `remember`, « Rester connecté » : la session ouverte rend un jeton de renouvellement (`LoginResponse::renewal_token`).
    pub struct LoginRequest {
        pub username: String,
        pub password: String,
        pub client_name: Option<String>,
        pub remember: Option<bool>; omit_null,
    }
}

record! {
    /// Session ouverte. Contrat 1.20 : `recovery_codes_left`, codes de secours restants, seulement quand un code de secours vient de servir a la connexion ; null sinon.
    /// Contrat 1.23 (complement ADR-0056 du 2026-11-07) : `renewal_token`, jeton de renouvellement de longue duree, seulement a l'ouverture d'une session « Rester connecté »
    /// (a garder protege par le systeme, a presenter a POST /api/auth/resume au demarrage suivant) ; `second_factor_due_utc`, l'instant ou le serveur redemandera le code du
    /// telephone (null : jamais, compte sans telephone relie ou exigence eteinte) et `second_factor_minutes`, l'intervalle, pour le dire a l'ecran.
    pub struct LoginResponse {
        pub token: String,
        pub expires_utc: DateTime,
        pub user: UserDto,
        pub stations: Vec<StationSummaryDto>,
        pub server_contract: String,
        pub server_version: String,
        pub recovery_codes_left: Option<i32>,
        pub renewal_token: Option<String>,
        pub second_factor_due_utc: Option<DateTime>,
        pub second_factor_minutes: Option<i32>,
    }
}

record! {
    /// Reprise d'une session « Rester connecté » au demarrage du poste (contrat 1.23, POST /api/auth/resume) : le jeton de renouvellement garde par le poste, et le code a 6 chiffres
    /// quand le serveur l'a demande (403 `api_error_codes::TOTP_SESSION_REQUIRED`). Jamais de mot de passe.
    pub struct SessionResumeRequest {
        pub renewal_token: String,
        pub client_name: Option<String>,
        pub code: Option<String>; omit_null,
    }
}

record! {
    /// Fin de session (contrat 1.23, POST /api/auth/logout) : la session du jeton porteur, et celle de ce jeton de renouvellement s'il est donne (jeton porteur deja expire).
    pub struct LogoutRequest {
        pub renewal_token: Option<String>; omit_null,
    }
}

/// Sessions des postes (contrat 1.23, complement ADR-0056 du 2026-11-07) : « Rester connecté », « Se déconnecter », code du telephone redemande a intervalle regulier.
pub mod session_contract {

    /// Premier contrat mineur du serveur qui connait /api/auth/resume, /api/auth/logout, /api/auth/totp/session et le jeton de renouvellement : en dessous, le poste n'en appelle aucun.
    pub const FIRST_CONTRACT_MINOR: i32 = 23;
}

record! {
    /// Un compte. Contrat 1.21 (ADR-0059) : `is_super_admin` et `rules` disent ses droits ; absents d'un serveur plus ancien. `role` et `allowed_stations` restent remplis pour
    /// les postes de moins de 1.21 : le plus haut ancien role entierement couvert, jamais plus que les regles (`legacy_roles::deduce`).
    pub struct UserDto {
        pub id: i32,
        pub username: String,
        pub display_name: String,
        pub role: UserRole,
        pub is_enabled: bool,
        pub allowed_stations: Vec<String>,
        pub last_login_utc: Option<DateTime>,
        pub is_super_admin: Option<bool>,
        pub rules: Option<Vec<PermissionRuleDto>>,
    }
}

impl UserDto {
    /// Droits de ce compte : ses regles, ou ceux de son ancien role quand le serveur ne les donne pas (serveur de moins de 1.21).
    pub fn access(&self) -> AccountAccess {
        match &self.rules {
            Some(rules) => AccountAccess::new(self.is_enabled, self.is_super_admin == Some(true), rules.clone()),
            None => legacy_roles::access(self.role, Some(&self.allowed_stations), self.is_enabled),
        }
    }
}

record! {
    /// Creation ou modification d'un compte. Contrat 1.21 (ADR-0059) : `rules` remplace ses regles et `is_super_admin` pose ou retire le drapeau. Sans eux (poste de moins de 1.21, raccourci de la
    /// ligne de commande) : `role` et `allowed_stations` ecrivent les regles de cet ancien role, s'ils ont change. Chaque regle passe par la garde : on n'accorde que ce qu'on detient.
    pub struct UserUpsertRequest {
        pub username: String,
        pub display_name: String,
        pub password: Option<String>,
        pub role: UserRole,
        pub is_enabled: bool,
        pub allowed_stations: Option<Vec<String>>,
        pub is_super_admin: Option<bool>,
        pub rules: Option<Vec<PermissionRuleDto>>,
    }
}

record! {
    /// Message WebSocket « access » (contrat 1.21) : les droits de ce compte viennent de changer. Les postes plus anciens l'ignorent.
    pub struct AccessChangedDto {
        pub is_enabled: bool,
        pub is_super_admin: bool,
        pub rules: Vec<PermissionRuleDto>,
    }
}

record! {
    /// Station vue d'un poste (GET /api/stations, connexion). Contrat 1.15 (ADR-0049, hebergement multi-stations), champs facultatifs (absents
    /// d'un serveur 1.14) : `hosted` (ce processus fait tourner son antenne), `state` (`station_hosting_states` :
    /// onAir, starting, stopping, stopped, pending, error), `state_reason` (pourquoi, en francais, pour arretee / en attente / en
    /// erreur) et `stream_url` (adresse publique du flux quand le serveur la connait, null sinon).
    pub struct StationSummaryDto {
        pub id: i32,
        pub code: String,
        pub name: String,
        pub time_zone: String,
        pub is_enabled: bool,
        pub media_count: i32,
        pub hosted: Option<bool>,
        pub state: Option<String>,
        pub state_reason: Option<String>,
        pub stream_url: Option<String>,
    }
}

record! {
    /// Erreur de l'API. Contrat 1.15 : `code`, code stable lisible par un programme (`api_error_codes`), quand l'erreur en a
    /// un ; null sinon (le poste lit alors le statut HTTP et le texte). Contrat 1.20 : `challenge`, jeton court de la deuxieme etape de la connexion, sur les codes
    /// `api_error_codes::TOTP_REQUIRED` et `api_error_codes::TOTP_ENROLLMENT_REQUIRED` ; il n'ouvre aucune session et ne vaut pas jeton porteur (ADR-0056).
    /// Contrat 1.21 : `permission`, le droit manquant, avec le code `api_error_codes::PERMISSION_DENIED` (ADR-0059).
    pub struct ApiErrorDto {
        pub error: String,
        pub detail: Option<String>,
        pub server_contract: Option<String>,
        pub code: Option<String>,
        pub challenge: Option<String>,
        pub permission: Option<String>,
    }
}

/// Codes d'erreur stables de l'API (contrat 1.15), dans `ApiErrorDto::code`.
pub mod api_error_codes {

    /// 404 sur un point d'entree d'antenne (etat, commandes, verrou, WebSocket…) : la station existe et le compte y a acces, mais ce processus ne
    /// fait pas tourner son antenne (mode une station : un autre serveur la tient ; plusieurs stations : arretee, en attente, en erreur ou en
    /// cours de demarrage). Ce n'est pas une panne du serveur : le poste affiche l'etat (GET /api/stations) et reessaie plus tard.
    pub const STATION_NOT_HOSTED: &str = "station_not_hosted";
    /// 403 (contrat 1.21) : ce compte n'a pas ce droit, sur cette station s'il s'agit d'une station. Le droit manquant est dans `ApiErrorDto::permission`. Une session ouverte le reste.
    pub const PERMISSION_DENIED: &str = "permission_denied";
    /// 403 de POST /api/auth/login (contrat 1.20) : mot de passe bon, code a 6 chiffres attendu sur POST /api/auth/totp/verify, avec `ApiErrorDto::challenge`.
    pub const TOTP_REQUIRED: &str = "totp_required";
    /// 403 de POST /api/auth/login (contrat 1.20) : mot de passe bon, compte sans appli reliee : enrolement obligatoire avant d'entrer, avec `ApiErrorDto::challenge`.
    pub const TOTP_ENROLLMENT_REQUIRED: &str = "totp_enrollment_required";
    /// 401 (contrat 1.20) : code ou code de secours faux. Compte dans la limitation des tentatives de connexion.
    pub const TOTP_INVALID: &str = "totp_invalid";
    /// 401 (contrat 1.20) : code exact mais deja utilise pour ce compte ; il faut attendre le suivant.
    pub const TOTP_REPLAYED: &str = "totp_replayed";
    /// 401 (contrat 1.20) : jeton de deuxieme etape expire, faux ou caduc (mot de passe change, nouvelle connexion) : recommencer par le mot de passe.
    pub const TOTP_CHALLENGE_EXPIRED: &str = "totp_challenge_expired";
    /// 409 (contrat 1.20) : secret du compte illisible (cle de chiffrement du serveur perdue ou changee, ADR-0056) : un code de secours passe encore, sinon reinitialisation par un administrateur.
    pub const TOTP_UNREADABLE: &str = "totp_unreadable";
    /// 503 (contrat 1.20) : le serveur n'a aucune cle de chiffrement : il ne peut pas relier de telephone, et n'ecrit jamais un secret en clair. A corriger par l'exploitant.
    pub const TOTP_KEY_UNAVAILABLE: &str = "totp_key_unavailable";
    /// 403 (contrat 1.23) : la session attend le code du telephone, redemande a intervalle regulier (RADIO_TOTP_REVERIFY). Sur un appel : rien n'est change, le code se donne a POST
    /// /api/auth/totp/session ; l'antenne tenue par ce poste et les lectures continuent. A la reprise (POST /api/auth/resume) : reprendre avec le code.
    pub const TOTP_SESSION_REQUIRED: &str = "totp_session_required";
    /// 401 (contrat 1.23) : session terminee (deconnexion, jeton de renouvellement inconnu ou expire, mot de passe change, compte desactive) : reconnectez-vous avec le mot de passe.
    pub const SESSION_ENDED: &str = "session_ended";
    /// 409 (contrat 1.27) : une generation tourne deja pour cette station (generation suivie d'un poste, generation de la nuit, ligne de
    /// commande, « Régénérer l'heure »…) : rien n'a ete lance. `ApiErrorDto::detail` dit qui la fait et depuis quand ; quand c'est une generation
    /// suivie, GET S/log/generate/jobs/current la rend, avec sa progression.
    pub const GENERATION_BUSY: &str = "generation_busy";
    /// 409 (contrat 1.34) : deplacer cet ecran ferait couper une ligne par son heure fixe (gardee au meme instant) ; rien n'a ete ecrit.
    /// Le poste demande le choix (ScreenMoveTiming.KeepFixed ou MakeSoft) ; l'apercu POST S/log/hours/{hour}/screens/{listId}/move/preview dit la coupure.
    pub const SCREEN_MOVE_CUT: &str = "screen_move_cut";
}

/// Etats d'hebergement d'une station (contrat 1.15, `StationSummaryDto::state`, ADR-0049).
pub mod station_hosting_states {

    /// A l'antenne : son moteur tourne dans ce processus (le serveur ou un studio tient l'antenne : voir l'etat d'antenne).
    pub const ON_AIR: &str = "onAir";
    /// Demarrage en cours (quelques secondes) : les points d'entree d'antenne repondent encore station_not_hosted.
    pub const STARTING: &str = "starting";
    /// Arret en cours (desactivee ou supprimee) : verrou d'antenne rendu, encodeurs fermes.
    pub const STOPPING: &str = "stopping";
    /// Arretee : desactivee, tenue par un autre serveur (mode une station) ou absente de la liste des stations hebergees.
    pub const STOPPED: &str = "stopped";
    /// En attente : active, mais la limite de stations de ce serveur est atteinte (RADIO_MAX_STATIONS).
    pub const PENDING: &str = "pending";
    /// En erreur : son demarrage a echoue ; elle attend un nouvel essai (administration web, POST /api/stations/{code}/retry).
    pub const ERROR: &str = "error";
    pub const ALL: &[&str] = &[ON_AIR, STARTING, STOPPING, STOPPED, PENDING, ERROR];
}

record! {
    /// Station vue de l'administration (contrat 1.15, GET /api/hosting, droit stations.voir) : identite, hebergement (etat, raison, depuis quand), adresse
    /// du flux, etat des encodeurs quand elle tourne ici et ses derniers incidents (les plus recents d'abord).
    pub struct StationHostingDto {
        pub id: i32,
        pub code: String,
        pub name: String,
        pub time_zone: String,
        pub is_enabled: bool,
        pub media_count: i32,
        pub hosted: bool,
        pub state: String,
        pub state_reason: Option<String>,
        pub state_since_utc: Option<DateTime>,
        pub stream_url: Option<String>,
        pub encoders: Vec<EncoderStatusDto>,
        pub incidents: Vec<IncidentDto>,
    }
}

record! {
    /// Hebergement des stations par ce processus (contrat 1.15, GET /api/hosting) : `mode` « single » (une station : run CODE,
    /// RADIO_STATION), « all » (toutes les stations actives : run --all, RADIO_STATIONS=*) ou « list » (RADIO_STATIONS=A,B) ; limite et stations.
    pub struct HostingDto {
        pub mode: String,
        pub max_stations: i32,
        pub hosted_count: i32,
        pub stations: Vec<StationHostingDto>,
    }
}

record! {
    /// Creation d'une station par l'API (contrat 1.15, POST /api/stations, droit stations.creer).
    pub struct StationCreateRequest {
        pub code: String,
        pub name: Option<String>,
        pub time_zone: Option<String>,
    }
}

record! {
    /// Modification d'une station (contrat 1.15, PUT /api/stations/{code}) : un champ null reste tel quel ; le code ne change jamais.
    pub struct StationUpdateRequest {
        pub name: Option<String>,
        pub time_zone: Option<String>,
        pub is_enabled: Option<bool>,
    }
}

record! {
    /// Commande d'antenne envoyee par un client en telecommande. Kinds : PlayNext, Fade, Stop, StopEntry, FadeEntry, Pause, Unpause,
    /// SkipNext, Resume, SetMode, MakeNext, PlayNow (place en suivant et enchaine tout de suite), Recycle (remet un element deja joue en
    /// attente juste apres le courant), Remove, Move, Insert, SetCues (marqueurs revises d'une ligne : editeur de mix),
    /// ClearPlayed (retire les lignes jouees / sautees / en erreur ; role animateur) et ClearPending (retire tout ce qui reste a venir ;
    /// role programmateur ; acceptee avec un message d'avertissement quand la station est en AUTO : la categorie de secours prend le relais).
    /// Contrat 1.6 (complement ADR-0014 du 2026-10-01) : SetOverlay (pose ou deplace la voix Overlay sur la ligne EntryId ; le fichier est celui du
    /// voice track MediaItemId de l'overlay, enregistre avant par POST /voicetracks) et ClearOverlay (retire la voix de la ligne EntryId).
    /// Contrat 1.16 (complement ADR-0011 du 2026-11-04) : LoadHour (role programmateur) charge l'heure de log HourUtc (debut d'heure, UTC, liste
    /// principale), deja chargee ou non. L'heure en cours remplace tout ce qui reste a venir (l'element a l'antenne va au bout) ; une autre heure
    /// part en suivant et remplace seulement ses propres lignes a venir. AtCurrentTime vrai : calee sur l'heure, les lignes deja passees a
    /// l'instant ou l'antenne se libere arrivent « expirées » (sautees, jamais jouees) et l'heure reprend a la ligne prevue a cet instant ; sinon
    /// l'heure entiere, sans ses heures fixes. ClearPending et LoadHour rendent au chargement automatique les heures a venir qu'ils retirent
    /// (elles reviennent a H:45).
    /// Contrat 1.17 (complement ADR-0011 du 2026-11-05) : RemoveHour (role programmateur) retire les lignes a venir de l'heure de log HourUtc ; la
    /// ligne a l'antenne va au bout. Geste explicite : l'heure reste marquee chargee et ne revient pas d'elle-meme, LoadHour la remet.
    pub struct AirCommandDto {
        pub kind: String,
        pub entry_id: Option<i64>,
        pub index: Option<i32>,
        pub mode: Option<i32>,
        pub media_item_id: Option<i64>,
        pub file_path: Option<String>,
        pub position: Option<i32>,
        pub cues: Option<CuePointsDto>,
        pub overlay: Option<VoiceOverlayDto>,
        pub hour_utc: Option<DateTime>,
        pub at_current_time: Option<bool>,
    }
}

record! {
    pub struct AirCommandResultDto {
        pub accepted: bool,
        pub message: Option<String>,
        pub state: Option<StationStateDto>,
    }
}

record! {
    /// Message pousse sur le WebSocket d'une station.
    pub struct WsMessageDto<T = Value> {
        pub r#type: String,
        pub at_utc: DateTime,
        pub data: Option<T>,
    }
}

record! {
    pub struct AuditEntryDto {
        pub id: i64,
        pub at_utc: DateTime,
        pub user: String,
        pub action: String,
        pub station_id: Option<i32>,
        pub details: Option<String>,
        pub remote_address: Option<String>,
        pub success: bool,
    }
}

record! {
    pub struct ServerInfoDto {
        pub version: String,
        pub contract: String,
        pub started_utc: DateTime,
        pub stations: Vec<String>,
    }
}

record! {
    /// Connexion chiffree annoncee par le serveur (ADR-0039) : port HTTPS, empreinte SHA-256 du certificat (« AB:CD:… »), auto-signe ou non.
    pub struct HealthTlsDto {
        pub port: i32,
        pub fingerprint_sha256: String,
        pub self_signed: bool,
    }
}

record! {
    /// Reponse de GET /api/health (publique, sans contrat) : etat global, station tenue, etat d'antenne et le bloc `tls`
    /// (null quand le serveur n'ecoute pas en HTTPS), qui permet a un poste configure en http de basculer tout seul en https (ADR-0039).
    /// Contrat 1.15 : `hosting_mode` (« single », « all », « list ») et `hosted_stations` (codes des stations dont l'antenne
    /// tourne ici) ; hors mode « single », `station` et `air_state` sont null.
    pub struct ServerHealthDto {
        pub status: String,
        pub uptime_seconds: i32,
        pub station: Option<String>,
        pub air_state: Option<String>,
        pub tls: Option<HealthTlsDto>,
        pub hosting_mode: Option<String>,
        pub hosted_stations: Option<Vec<String>>,
    }
}
