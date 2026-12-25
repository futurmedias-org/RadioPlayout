//! Porte de `Alerts/DiscordWebhookUrl.cs`.

use std::fmt;
use std::sync::LazyLock;

use radio_contracts::text;
use regex::Regex;

static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\A(?i:https)://(?<host>(?i:(?:ptb\.|canary\.)?(?:discord|discordapp)\.com))/api/webhooks/(?<id>[0-9]{5,30})/(?<token>[A-Za-z0-9_\-]{10,200})/?\z",
    )
    .expect("motif d'adresse")
});

/// Adresse de webhook Discord validee (ADR-0053) : https, hotes officiels (discord.com, discordapp.com, variantes ptb et canary), port par defaut,
/// chemin /api/webhooks/{id}/{jeton}, ni identifiants, ni requete, ni fragment. Le texte saisi doit correspondre en entier : c'est ce qui empeche de faire
/// appeler une adresse interne au serveur. Le seul moyen d'envoyer passe par ce type
/// ([`DiscordWebhookClient::send`](super::DiscordWebhookClient::send)) et il n'existe aucune option pour assouplir la regle ; les tests redirigent par le
/// client HTTP, jamais en changeant la validation. L'afficher, meme avec `{:?}`, rend la forme masquee : une interpolation par megarde ne divulgue pas le
/// jeton.
#[derive(Clone, PartialEq, Eq)]
pub struct DiscordWebhookUrl {
    host: String,
    id: String,
    token: String,
}

impl DiscordWebhookUrl {
    pub const MAX_LENGTH: usize = 512;

    pub fn parse(text: Option<&str>) -> Option<Self> {
        let text = text?.trim();
        if text::len(text) > Self::MAX_LENGTH {
            return None;
        }
        let m = PATTERN.captures(text)?;
        Some(DiscordWebhookUrl {
            host: m["host"].to_ascii_lowercase(),
            id: m["id"].to_owned(),
            token: m["token"].to_owned(),
        })
    }

    /// Forme canonique, a ne transmettre qu'a la base et a Discord (hote en minuscules, sans barre finale).
    pub fn secret(&self) -> String {
        format!("https://{}{}", self.host, self.path())
    }

    pub(super) fn host(&self) -> &str {
        &self.host
    }

    pub(super) fn path(&self) -> String {
        format!("/api/webhooks/{}/{}", self.id, self.token)
    }

    /// Forme affichable : l'hote et la fin de l'identifiant du webhook, jamais le jeton.
    pub fn masked(&self) -> String {
        format!("https://{}/api/webhooks/…{}/••••••", self.host, &self.id[self.id.len() - 4..])
    }

    /// Forme masquee d'une adresse enregistree ; une valeur qui n'est pas valide (base modifiee a la main) n'est jamais recopiee.
    pub fn mask(stored: Option<&str>) -> String {
        Self::parse(stored).map_or_else(|| "adresse non valide".to_owned(), |url| url.masked())
    }
}

impl fmt::Display for DiscordWebhookUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}

impl fmt::Debug for DiscordWebhookUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}
