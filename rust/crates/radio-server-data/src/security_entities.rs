//! Comptes, sessions, audit, réglages du serveur.

use radio_contracts::{DateTime, UserRole};

use crate::sync_versions;

entity! {
    /// Compte utilisateur de l'API (poste et administration web). Mot de passe hache PBKDF2. Ses droits sont ses regles (`UserPermissionRow`) et
    /// `is_super_admin` (ADR-0059). `role` et `allowed_stations` ne decident plus de rien : ils sont tenus a jour pour un retour arriere de l'image
    /// et pour le flux de secours, qui les relisent.
    pub struct UserRow, table = "Users", auto = (id)
    {
        pub id: i32,
        pub username: String,
        pub display_name: String,
        pub password_hash: String,
        /// Ancien role deduit des regles : le plus haut entierement couvert (voir LegacyRoles).
        pub role: UserRole = UserRole::Observer,
        pub is_enabled: bool = true,
        /// Stations de cet ancien role, codes separes par des virgules ; vide = toutes ; « - » = aucune (LegacyRoles.NoStation).
        pub allowed_stations: String,
        pub created_at_utc: DateTime = DateTime::utc_now(),
        pub last_login_utc: Option<DateTime>,
        /// Contourne toutes les regles ; seul un super administrateur peut l'accorder. Il en reste toujours au moins un actif (UserService).
        pub is_super_admin: bool,
        /// Empreinte des colonnes `role` et `allowed_stations` au moment ou les regles ont ete ecrites. Null ou differente : une image plus ancienne
        /// a cree ou change ce compte, ses regles sont refaites depuis ces colonnes (IamAccounts).
        pub iam_stamp: Option<String>,
    }
}

entity! {
    /// Regle d'un compte (ADR-0059) : motif (code exact, « categorie.* » ou « * »), station (vide : toutes), refus ou autorisation. Table a part :
    /// une image plus ancienne sur la meme base l'ignore.
    pub struct UserPermissionRow, table = "UserPermissions", auto = (id)
    {
        pub id: i64,
        pub user_id: i32,
        pub pattern: String,
        /// Code de la station ; vide (jamais null, pour que l'unicite s'applique) : toutes les stations.
        pub station: String,
        pub deny: bool,
    }
}

entity! {
    /// Double authentification d'un compte (ADR-0056). Table a part : `UserRow` reste lu partout sans jamais transporter le secret, et un processus
    /// d'une version precedente sur la meme base (mise a jour glissante) l'ignore. Pas de ligne, ou une ligne sans `confirmed_at_utc` : le compte
    /// n'a pas d'appli reliee.
    pub struct UserTotpRow, table = "UserTotp", key = (user_id)
    {
        pub user_id: i32,
        /// Secret chiffre par ServerSecretBox (ADR-0057 : AES-256-GCM, « v1.nonce.tag.chiffre », cle hors de la base) ; jamais en clair en base.
        pub secret_protected: String,
        /// Enrolement effectif a partir de cette date, apres un premier code valide ; null tant qu'il est en attente.
        pub confirmed_at_utc: Option<DateTime>,
        /// Dernier pas de temps accepte (anti-rejeu) : un code de ce pas ou d'un pas anterieur est refuse.
        pub last_step: i64,
        /// Nonce du jeton de deuxieme etape qui a tire ce secret en attente : seul ce jeton le relit ou le confirme ; null une fois confirme.
        pub enroll_nonce: Option<String>,
        pub created_at_utc: DateTime = DateTime::utc_now(),
    }
}

entity! {
    /// Session d'un poste (contrat 1.23, complement ADR-0056 du 2026-11-07) : ouverte a chaque connexion, nommee dans les jetons porteurs (« sid »).
    /// Elle porte l'instant du dernier code du telephone (redemande a intervalle regulier), le jeton de renouvellement d'une session « Rester
    /// connecté » (son empreinte seulement) et sa fin (deconnexion). Table a part, supprimee avec le compte ; un processus d'une version precedente
    /// sur la meme base l'ignore.
    pub struct ApiSessionRow, table = "ApiSessions", key = (id)
    {
        /// Identifiant tire au sort (128 bits, base64url), lu dans le jeton porteur.
        pub id: String,
        pub user_id: i32,
        /// Nom du poste annonce a la connexion (audit, page du compte).
        pub client_name: Option<String>,
        pub created_at_utc: DateTime,
        /// Dernier renouvellement ou derniere reprise.
        pub last_seen_utc: DateTime,
        /// Dernier code du telephone accepte pour cette session ; null : session ouverte sans code (double authentification eteinte a ce moment).
        pub second_factor_at_utc: Option<DateTime>,
        /// SHA-256 du secret du jeton de renouvellement, en hexadecimal ; null : session sans « Rester connecté ». Le jeton lui-meme n'est jamais
        /// garde.
        pub renewal_hash: Option<String>,
        /// Fin du jeton de renouvellement, repoussee a chaque reprise.
        pub renewal_expires_utc: Option<DateTime>,
        /// Empreinte du mot de passe a l'ouverture : un mot de passe change termine la reprise sans mot de passe.
        pub password_stamp: String,
        /// Fin de la session (deconnexion) ; null tant qu'elle vit.
        pub ended_at_utc: Option<DateTime>,
    }
}

entity! {
    /// Code de secours d'un compte (ADR-0056) : seule son empreinte est gardee, jamais le code ; usage unique.
    pub struct UserRecoveryCodeRow, table = "UserRecoveryCodes", auto = (id)
    {
        pub id: i32,
        pub user_id: i32,
        /// SHA-256 de « compte|code normalise », en hexadecimal.
        pub code_hash: String,
        pub used_at_utc: Option<DateTime>,
    }
}

entity! {
    /// Journal d'audit des actions sensibles (connexion, prise forcee, changements de configuration).
    pub struct AuditRow, table = "Audit", auto = (id)
    {
        pub id: i64,
        pub at_utc: DateTime = DateTime::utc_now(),
        pub user: String,
        pub action: String,
        pub station_id: Option<i32>,
        pub details: Option<String>,
        pub remote_address: Option<String>,
        pub success: bool = true,
    }
}

entity! {
    /// Reglage serveur cle / valeur (secret JWT genere au premier demarrage, etc.).
    pub struct ServerSettingRow, table = "ServerSettings", key = (key), sync = sync_versions::note_server_setting
    {
        pub key: String,
        pub value: String,
        pub updated_at_utc: DateTime = DateTime::utc_now(),
    }
}
