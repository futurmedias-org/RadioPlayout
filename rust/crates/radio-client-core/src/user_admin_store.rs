//! Comptes du serveur vus du poste (Paramètres > Comptes, rôle administrateur). Porte de `IUserAdminStore.cs`.

use async_trait::async_trait;
use radio_contracts::{UserDto, UserUpsertRequest};

use crate::error::Result;

/// Liste, création / modification (upsert : le serveur crée ou met à jour selon l'identifiant), suppression. Implémenté par l'API et en mémoire pour la démonstration. Toute erreur sort en
/// [`Error::UserAdmin`](crate::Error::UserAdmin) avec un message français prêt à afficher ; le mot de passe n'est jamais conservé ni journalisé.
#[async_trait]
pub trait UserAdminStore: Send + Sync {
    async fn list(&self) -> Result<Vec<UserDto>>;

    /// Crée le compte s'il n'existe pas (mot de passe obligatoire), le met à jour sinon (mot de passe vide = inchangé).
    async fn upsert(&self, request: &UserUpsertRequest) -> Result<UserDto>;

    /// Vrai si le compte existait ; erreur (409 côté serveur) pour son propre compte ou le dernier administrateur actif.
    async fn delete(&self, username: &str) -> Result<bool>;
}

/// Règles de gestion des comptes partagées par le formulaire du poste, le magasin de démonstration et les tests : elles reprennent celles du serveur (mot de passe de 8 caractères minimum,
/// dernier administrateur actif intouchable, jamais son propre compte) et ajoutent la forme de l'identifiant exigée à la création depuis le poste.
pub mod user_admin_rules {
    use std::collections::HashSet;

    use radio_contracts::{UserDto, UserRole, text};
    use uuid::Uuid;

    pub const USERNAME_MIN_LENGTH: usize = 3;
    pub const USERNAME_MAX_LENGTH: usize = 32;
    pub const PASSWORD_MIN_LENGTH: usize = 8;
    pub const GENERATED_PASSWORD_LENGTH: usize = 12;

    /// Erreur de forme de l'identifiant (`None` si valide) : 3 à 32 caractères, lettres, chiffres, point, tiret, soulignement.
    pub fn username_error(username: &str) -> Option<String> {
        let name = username.trim();
        if name.is_empty() {
            return Some("Identifiant obligatoire.".to_owned());
        }
        if !(USERNAME_MIN_LENGTH..=USERNAME_MAX_LENGTH).contains(&text::len(name)) {
            return Some(format!("Identifiant de {USERNAME_MIN_LENGTH} à {USERNAME_MAX_LENGTH} caractères."));
        }
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
            return Some("Identifiant : lettres, chiffres, point, tiret ou soulignement uniquement (pas d'espace ni d'accent).".to_owned());
        }
        None
    }

    /// Erreur de mot de passe (`None` si valide) ; `required` = création ou réinitialisation.
    pub fn password_error(password: &str, required: bool) -> Option<String> {
        if password.is_empty() {
            return required.then(|| "Mot de passe obligatoire (8 caractères minimum) : saisissez-le ou cliquez sur Générer.".to_owned());
        }
        (text::len(password) < PASSWORD_MIN_LENGTH).then(|| format!("Mot de passe de {PASSWORD_MIN_LENGTH} caractères minimum."))
    }

    pub fn same_user(a: &str, b: &str) -> bool {
        text::eq_ignore_case(a.trim(), b.trim())
    }

    pub fn username_taken(users: &[UserDto], username: &str) -> bool {
        users.iter().any(|u| same_user(&u.username, username))
    }

    /// Vrai si le compte est le seul administrateur actif : le désactiver, le rétrograder ou le supprimer bloquerait toute administration.
    pub fn is_last_enabled_admin(users: &[UserDto], user: &UserDto) -> bool {
        let admin = |u: &UserDto| u.is_enabled && u.role == UserRole::Admin;
        admin(user) && users.iter().filter(|u| admin(u)).count() <= 1
    }

    /// Mot de passe lisible à l'écran et au téléphone : lettres et chiffres sans les caractères ambigus (0/O, 1/l/I), 12 caractères (environ 69 bits), tiré du générateur cryptographique.
    pub fn generate_password(length: usize) -> String {
        const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        // Tirage sans biais : un octet au-delà du plus grand multiple de l'alphabet est rejeté. Les octets fixes d'un UUID v4 (version, variante) ne servent pas.
        let limit = (256 / ALPHABET.len() * ALPHABET.len()) as u8;
        let random = std::iter::repeat_with(|| {
            let bytes = Uuid::new_v4().into_bytes();
            bytes.into_iter().enumerate().filter(|(i, _)| !matches!(i, 6 | 8)).map(|(_, b)| b)
        });
        random
            .flatten()
            .filter(|b| *b < limit)
            .take(length)
            .map(|b| char::from(ALPHABET[usize::from(b) % ALPHABET.len()]))
            .collect()
    }

    /// Codes de stations normalisés comme le serveur (majuscules, sans vide) ; vide = toutes les stations.
    pub fn normalize_stations(codes: &[String]) -> Vec<String> {
        let mut seen = HashSet::new();
        let upper = codes.iter().map(|c| text::upper(c.trim()));
        upper.filter(|c| !c.is_empty() && seen.insert(c.clone())).collect()
    }
}
