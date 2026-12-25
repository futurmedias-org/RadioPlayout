//! Porte de `Admin/Ui.cs` : icones (Lucide, licence ISC : `Assets/LICENSE-Lucide.txt`, traits du poste), pastilles d'etat toujours ecrites (la couleur ne porte
//! jamais seule une information), formats de date, de taille et de duree.
//!
//! Le seul endroit qui ecrit du HTML hors des modeles : ce que rend [`Html`] n'est plus echappe par eux.

use std::borrow::{Borrow, Cow};
use std::fmt;

use askama::filters::HtmlSafe;
use chrono::{Local, TimeDelta};
use radio_contracts::{DateTime, EncoderState, EncoderStatusDto, HealthStatus, ItemKind, ProcessingState, text};
use radio_server_core::grid_time::find_time_zone;

use crate::security::TotpAccountState;
use crate::support::html_encode;

/// Du HTML deja sur : ecrit ici, tout texte variable echappe.
pub struct Html(Cow<'static, str>);

impl Html {
    pub(super) const EMPTY: Self = Self(Cow::Borrowed(""));
}

impl fmt::Display for Html {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl HtmlSafe for Html {}

/// Trace d'une icone : trait de 2, grille 24 x 24.
fn icon_path(name: &str) -> &'static str {
    match name {
        "gauge" => "M 12 14 l 4 -4 M3.34 19a10 10 0 1 1 17.32 0",
        "radio-tower" => {
            "M4.9 16.1C1 12.2 1 5.8 4.9 1.9 M7.8 4.7a6.14 6.14 0 0 0-.8 7.5 M10 9A2 2 0 1 0 14 9A2 2 0 1 0 10 9Z M16.2 4.8c2 2 2.26 5.11.8 7.47 M19.1 1.9a9.96 9.96 0 0 1 0 14.1 M9.5 18h5 M 8 22 l 4 -11 4 11"
        }
        "radio" => {
            "M16.247 7.761a6 6 0 0 1 0 8.478 M19.075 4.933a10 10 0 0 1 0 14.134 M4.925 19.067a10 10 0 0 1 0-14.134 M7.753 16.239a6 6 0 0 1 0-8.478 M10 12A2 2 0 1 0 14 12A2 2 0 1 0 10 12Z"
        }
        "user-round" => "M7 8A5 5 0 1 0 17 8A5 5 0 1 0 7 8Z M20 21a8 8 0 0 0-16 0",
        "sliders" => "M10 5H3 M12 19H3 M14 3v4 M16 17v4 M21 12h-9 M21 19h-5 M21 5h-7 M8 10v4 M8 12H3",
        "library" => {
            "M4 3H10A1 1 0 0 1 11 4V20A1 1 0 0 1 10 21H4A1 1 0 0 1 3 20V4A1 1 0 0 1 4 3Z M7 3v18 M20.4 18.9c.2.5-.1 1.1-.6 1.3l-1.9.7c-.5.2-1.1-.1-1.3-.6L11.1 5.1c-.2-.5.1-1.1.6-1.3l1.9-.7c.5-.2 1.1.1 1.3.6Z"
        }
        "file-audio" => {
            "M4 6.835V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.706.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2h-.343 M14 2v5a1 1 0 0 0 1 1h5 M2 19a2 2 0 0 1 4 0v1a2 2 0 0 1-4 0v-4a6 6 0 0 1 12 0v4a2 2 0 0 1-4 0v-1a2 2 0 0 1 4 0"
        }
        "history" => "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8 M3 3v5h5 M12 7v5l4 2",
        "key-round" => {
            "M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z M16 7.5A0.5 0.5 0 1 0 17 7.5A0.5 0.5 0 1 0 16 7.5Z"
        }
        "log-out" => "M 16 17 l 5 -5 -5 -5 M21 12H9 M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4",
        "external-link" => "M15 3h6v6 M10 14 21 3 M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6",
        "triangle-alert" => "M 21.73 18 l -8 -14 a 2 2 0 0 0 -3.48 0 l -8 14 A 2 2 0 0 0 4 21 h 16 a 2 2 0 0 0 1.73 -3 M12 9v4 M12 17h.01",
        "circle-check" => "M2 12A10 10 0 1 0 22 12A10 10 0 1 0 2 12Z M 16 9 l -5.5 5.5 L 8 12",
        "server" => {
            "M4 2H20A2 2 0 0 1 22 4V8A2 2 0 0 1 20 10H4A2 2 0 0 1 2 8V4A2 2 0 0 1 4 2Z M4 14H20A2 2 0 0 1 22 16V20A2 2 0 0 1 20 22H4A2 2 0 0 1 2 20V16A2 2 0 0 1 4 14Z M6 6L6.01 6 M6 18L6.01 18"
        }
        "lock" => "M5 11H19A2 2 0 0 1 21 13V20A2 2 0 0 1 19 22H5A2 2 0 0 1 3 20V13A2 2 0 0 1 5 11Z M7 11V7a5 5 0 0 1 10 0v4",
        "plus" => "M5 12h14 M12 5v14",
        "refresh-cw" => {
            "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8 M21 3v5h-5 M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16 M8 16H3v5"
        }
        "download" => "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4 M 7 10 l 5 5 5 -5 M12 15V3",
        "mic" => "M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z M19 10v2a7 7 0 0 1-14 0v-2 M12 19v3",
        "sun" => {
            "M8 12a4 4 0 1 0 8 0a4 4 0 1 0-8 0Z M12 2v2 M12 20v2 M4.93 4.93l1.41 1.41 M17.66 17.66l1.41 1.41 M2 12h2 M20 12h2 M6.34 17.66l-1.41 1.41 M19.07 4.93l-1.41 1.41"
        }
        "moon" => "M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z",
        "monitor" => "M4 3H20A2 2 0 0 1 22 5V15A2 2 0 0 1 20 17H4A2 2 0 0 1 2 15V5A2 2 0 0 1 4 3Z M8 21h8 M12 17v4",
        "menu" => "M4 6h16 M4 12h16 M4 18h16",
        "x" => "M18 6 6 18 M6 6l12 12",
        "arrow-left" => "M12 19l-7-7 7-7 M19 12H5",
        "bell" => {
            "M10.268 21a2 2 0 0 0 3.464 0 M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326"
        }
        "trash" => "M3 6h18 M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6 M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2 M10 11v6 M14 11v6",
        "info" => "M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0Z M12 16v-4 M12 8h.01",
        _ => "",
    }
}

/// Icone en SVG integre, decorative.
pub fn icon(name: &str, size: u32) -> Html {
    let path = icon_path(name);
    Html(
        format!(
            "<svg class=\"icon\" width=\"{size}\" height=\"{size}\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" \
             stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\" focusable=\"false\"><path d=\"{path}\"/></svg>"
        )
        .into(),
    )
}

/// Echantillon de la couleur d'une categorie ; rien si elle n'est pas #RRGGBB.
pub fn swatch(color: Option<&str>) -> Html {
    let hex = color
        .and_then(|c| c.strip_prefix('#'))
        .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
    match hex {
        None => Html::EMPTY,
        Some(hex) => Html(
            format!(
                "<svg class=\"icon\" width=\"14\" height=\"14\" viewBox=\"0 0 14 14\" aria-hidden=\"true\"><rect x=\"1\" y=\"1\" width=\"12\" height=\"12\" rx=\"3\" \
                 fill=\"#{hex}\"/></svg>"
            )
            .into(),
        ),
    }
}

/// Pastille d'etat ; tons : ok, info, warning, error, onair, ready, cue, auto, assist, live, neutral.
pub fn pill(text: &str, tone: &str) -> Html {
    Html(format!("<span class=\"pill pill-{}\">{}</span>", html_encode(tone), html_encode(text)).into())
}

pub fn health(status: HealthStatus) -> Html {
    match status {
        HealthStatus::Ok => pill("OK", "ok"),
        HealthStatus::Degraded => pill("DÉGRADÉ", "warning"),
        _ => pill("EN PANNE", "error"),
    }
}

pub fn encoder(status: &EncoderStatusDto) -> Html {
    if let Some(stalled) = status.stalled_seconds {
        return pill(&format!("BLOQUÉ ({} s)", text::fixed(stalled, 0)), "error");
    }
    match status.state {
        EncoderState::Streaming => pill("EN DIFFUSION", "ok"),
        EncoderState::Connecting => pill("CONNEXION", "info"),
        EncoderState::Retrying => pill("RECONNEXION", "warning"),
        EncoderState::Failed => pill("EN ÉCHEC", "error"),
        _ => pill("ARRÊTÉE", "neutral"),
    }
}

pub fn processing(state: ProcessingState, label: &str) -> Html {
    let tone = match state {
        ProcessingState::Processed => "ok",
        ProcessingState::Bypass => "warning",
        ProcessingState::Failsafe => "error",
        ProcessingState::Starting => "info",
        _ => "neutral",
    };
    pill(label, tone)
}

pub fn enabled(enabled: impl Borrow<bool>) -> Html {
    on_off(enabled, "ACTIVE", "DÉSACTIVÉE")
}

pub fn on_off(enabled: impl Borrow<bool>, on: &str, off: &str) -> Html {
    if *enabled.borrow() { pill(on, "ok") } else { pill(off, "neutral") }
}

/// Double authentification d'un compte : reliee, en cours (QR code affiche, premier code pas encore saisi), ou pas encore.
pub fn totp_state(state: Option<&TotpAccountState>) -> Html {
    match state {
        Some(state) if state.confirmed => pill("RELIÉ", "ok"),
        Some(state) if state.pending => pill("EN COURS", "warning"),
        _ => pill("PAS ENCORE", "neutral"),
    }
}

/// QR code en SVG integre : modules noirs sur fond blanc quel que soit le theme, quatre modules de marge (la zone de silence de la norme). Les modules contigus
/// d'une ligne sont reunis.
pub fn qr_code(rows: &[String], label: &str) -> Html {
    const MARGIN: usize = 4;
    let size = rows.len() + 2 * MARGIN;
    let mut path = String::new();
    for (y, row) in rows.iter().enumerate() {
        let row = row.as_bytes();
        let mut x = 0;
        while x < row.len() {
            let width = row[x..].iter().take_while(|module| **module == b'1').count();
            if width > 0 {
                path += &format!("M{} {}h{width}v1h-{width}z", x + MARGIN, y + MARGIN);
            }
            x += width.max(1);
        }
    }
    let label = html_encode(label);
    Html(
        format!(
            "<svg class=\"qr\" width=\"220\" height=\"220\" viewBox=\"0 0 {size} {size}\" role=\"img\" aria-label=\"{label}\" shape-rendering=\"crispEdges\">\
             <rect width=\"{size}\" height=\"{size}\" fill=\"#ffffff\"/><path d=\"{path}\" fill=\"#000000\"/></svg>"
        )
        .into(),
    )
}

pub fn mode(mode: impl Borrow<i32>) -> Html {
    match mode.borrow() {
        0 => pill("AUTO", "auto"),
        1 => pill("ASSIST", "assist"),
        _ => pill("LIVE", "live"),
    }
}

/// Champ cache du jeton de formulaire.
pub(super) fn form_token(token: &str) -> Html {
    Html(format!("<input name=\"__af\" type=\"hidden\" value=\"{}\">", html_encode(token)).into())
}

/// Un attribut, absent sans valeur : `aria-current="page"`.
pub fn attribute(name: &'static str, value: Option<&str>) -> Html {
    match value {
        None => Html::EMPTY,
        Some(value) => Html(format!(" {name}=\"{}\"", html_encode(value)).into()),
    }
}

/// Un attribut sans valeur propre (`checked`, `selected`, `disabled`), ecrit comme Razor.
pub fn flag(name: &'static str, on: impl Borrow<bool>) -> Html {
    attribute(name, on.borrow().then_some(name))
}

/// Un instant, connu ou non.
pub trait Instant {
    fn instant(&self) -> Option<DateTime>;
}

impl Instant for DateTime {
    fn instant(&self) -> Option<DateTime> {
        Some(*self)
    }
}

impl Instant for Option<DateTime> {
    fn instant(&self) -> Option<DateTime> {
        *self
    }
}

impl<T: Instant> Instant for &T {
    fn instant(&self) -> Option<DateTime> {
        (**self).instant()
    }
}

/// Date et heure locales du serveur (« 31/10/2026 14:05:12 »).
pub fn local(utc: impl Instant) -> String {
    local_as(utc.instant(), "%d/%m/%Y %H:%M:%S")
}

/// Sans les secondes.
pub fn local_minutes(utc: impl Instant) -> String {
    local_as(utc.instant(), "%d/%m/%Y %H:%M")
}

pub fn local_as(utc: Option<DateTime>, format: &str) -> String {
    match utc {
        None => "—".to_owned(),
        Some(utc) => utc.naive().and_utc().with_timezone(&Local).format(format).to_string(),
    }
}

/// Date et heure dans le fuseau d'une station.
pub fn in_zone(utc: impl Instant, time_zone: &str) -> String {
    match utc.instant() {
        None => "—".to_owned(),
        Some(utc) => utc
            .in_zone(find_time_zone(Some(time_zone)))
            .naive()
            .format("%d/%m %H:%M:%S")
            .to_string(),
    }
}

/// Un nombre a virgule, comme en France : 1,5.
pub fn decimal(value: f64, decimals: usize) -> String {
    text::fixed(value, decimals).replace('.', ",")
}

/// Un nombre a virgule, quelle que soit la reference.
pub trait Real {
    fn real(&self) -> f64;
}

impl Real for f64 {
    fn real(&self) -> f64 {
        *self
    }
}

impl<T: Real> Real for &T {
    fn real(&self) -> f64 {
        (**self).real()
    }
}

/// Arrondi a l'unite.
pub fn rounded(value: impl Real) -> String {
    text::fixed(value.real(), 0)
}

pub fn bytes(bytes: impl Count) -> String {
    let bytes = bytes.count();
    for (shift, decimals, unit) in [(40, 1, "Tio"), (30, 1, "Gio"), (20, 1, "Mio"), (10, 0, "Kio")] {
        if bytes >= 1 << shift {
            return format!("{} {unit}", decimal(bytes as f64 / (1_i64 << shift) as f64, decimals));
        }
    }
    format!("{bytes} o")
}

pub fn duration(span: TimeDelta) -> String {
    let seconds = span.num_seconds();
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600, seconds / 60);
    if days >= 1 {
        format!("{days} j {} h", hours % 24)
    } else if hours >= 1 {
        format!("{hours} h {:02} min", minutes % 60)
    } else {
        format!("{minutes} min {:02} s", seconds % 60)
    }
}

/// Duree d'un element : 3:25, 1:02:03 ; les heures au-dela du jour ne s'affichent pas, comme dans le C#.
pub fn clock(ms: impl Borrow<i32>) -> String {
    let ms = *ms.borrow();
    let seconds = ms.max(0) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    if ms >= 3_600_000 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Un nombre entier, quelle que soit sa taille.
pub trait Count {
    fn count(&self) -> i64;
}

impl Count for i32 {
    fn count(&self) -> i64 {
        (*self).into()
    }
}

impl Count for i64 {
    fn count(&self) -> i64 {
        *self
    }
}

impl<T: Count> Count for &T {
    fn count(&self) -> i64 {
        (**self).count()
    }
}

/// Un entier, milliers separes par l'espace fine insecable du francais.
pub fn number(n: impl Count) -> String {
    let n = n.count();
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(digit);
    }
    out
}

pub fn kind_label(kind: impl Borrow<ItemKind>) -> &'static str {
    match *kind.borrow() {
        ItemKind::Music => "Musique",
        ItemKind::Jingle => "Jingle",
        ItemKind::Id => "Identifiant",
        ItemKind::Sweeper => "Virgule sonore",
        ItemKind::Ad => "Publicité",
        ItemKind::News => "Information",
        ItemKind::Voicetrack => "Voice track",
        ItemKind::Bed => "Tapis",
        ItemKind::Hook => "Extraits à venir",
        ItemKind::Stream => "Flux",
        ItemKind::Command => "Commande",
        _ => "Autre",
    }
}
