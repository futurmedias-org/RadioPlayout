//! Audit lisible des gestes d'edition de la playlist d'antenne (`AirAudit` de `ApiServer.cs`) : la ligne est nommee (titre, artiste, nature, numero) et, pour un spot,
//! son ecran et sa campagne ; un deplacement dit devant quoi elle arrive ; un refus dit pourquoi.

use radio_automation::{EntryOrigin, PlaylistEntry};
use radio_contracts::{AirCommandDto, AirCommandResultDto, ItemKind, text};

const CAMPAIGN_PREFIX: &str = "PUB · ";

/// Commandes dont l'audit nomme les lignes, lues avant le geste.
pub(super) fn is_edit(kind: &str) -> bool {
    matches!(kind, "Remove" | "Move" | "MakeNext" | "Insert" | "SkipNext" | "Recycle")
}

pub(super) fn describe(cmd: &AirCommandDto, before: &[PlaylistEntry], after: &[PlaylistEntry], result: &AirCommandResultDto) -> String {
    let entry = match cmd.kind.as_str() {
        "SkipNext" => before.iter().find(|e| e.is_pending()),
        _ => cmd.entry_id.and_then(|id| before.iter().find(|e| e.id == id)),
    };
    let what = match (entry, cmd.entry_id) {
        (Some(entry), _) => line(entry),
        (None, Some(id)) => format!("ligne n° {id} (introuvable)"),
        (None, None) => "aucune ligne".to_owned(),
    };
    let done = entry.filter(|_| result.accepted);
    let place = |id| place(after, id);
    let text = match cmd.kind.as_str() {
        "Remove" => format!("Retrait de {what}"),
        "SkipNext" => format!("Saut du suivant : {what}"),
        "MakeNext" => format!("Jouer ensuite : {what}{}", done.map(|e| place(e.id)).unwrap_or_default()),
        // Position demandee comptee a partir de 1 dans la playlist affichee, la ligne retiree de sa place.
        "Move" => {
            let to = match (done, cmd.index) {
                (Some(e), _) => place(e.id),
                (None, Some(index)) => format!(", vers la position {}", i64::from(index) + 1),
                (None, None) => String::new(),
            };
            format!("Déplacement de {what}{to}")
        }
        "Insert" => inserted(cmd, before, after),
        "Recycle" => format!(
            "Recyclage de {what}{}",
            done.map(|e| recycled(e, before, after)).unwrap_or_default()
        ),
        kind => kind.to_owned(),
    };
    let message = result.message.as_deref().unwrap_or_default();
    if !result.accepted {
        return format!("{text} — refusé : {message}");
    }
    if message.is_empty() {
        text
    } else {
        format!("{text} — {message}")
    }
}

/// « Titre » de Artiste (nature) · écran « … » · campagne « … » · ligne n° N.
pub(super) fn line(e: &PlaylistEntry) -> String {
    let mut out = format!("« {} »", e.title);
    if !text::is_blank(Some(&e.artist)) {
        out += &format!(" de {}", e.artist);
    }
    out += &format!(" ({})", kind(e.kind));
    if let Some(screen) = e.screen.as_deref().filter(|s| !s.is_empty()) {
        out += &format!(" · écran « {screen} »");
    }
    if let Some(campaign) = e.note.as_deref().and_then(|note| note.strip_prefix(CAMPAIGN_PREFIX)) {
        out += &format!(" · campagne « {} »", campaign.trim());
    }
    out + &format!(" · ligne n° {}", e.id)
}

fn place(after: &[PlaylistEntry], id: i64) -> String {
    let Some(index) = after.iter().position(|e| e.id == id) else {
        return String::new();
    };
    match after[index + 1..].iter().find(|e| e.is_pending()) {
        None => ", en fin de playlist".to_owned(),
        Some(next) => format!(", avant « {} »", next.title),
    }
}

fn is_new(before: &[PlaylistEntry], e: &PlaylistEntry) -> bool {
    !before.iter().any(|known| known.id == e.id)
}

/// Place de la copie recyclee : la ligne nouvelle, en attente, du meme fichier et du meme titre que l'original.
fn recycled(original: &PlaylistEntry, before: &[PlaylistEntry], after: &[PlaylistEntry]) -> String {
    let copy = after
        .iter()
        .rfind(|e| is_new(before, e) && e.is_pending() && e.file_path == original.file_path && e.title == original.title);
    copy.map(|copy| format!(", copie ligne n° {}{}", copy.id, place(after, copy.id)))
        .unwrap_or_default()
}

/// Lignes ajoutees par cette insertion : a la main, du meme element ou du meme fichier. Une ligne ajoutee en meme temps par le moteur n'est pas comptee.
fn inserted(cmd: &AirCommandDto, before: &[PlaylistEntry], after: &[PlaylistEntry]) -> String {
    let path = cmd.file_path.as_deref().filter(|p| !p.is_empty());
    let same = |e: &PlaylistEntry| match (cmd.media_item_id, path) {
        (Some(media), _) => e.media_item_id == Some(media),
        (None, Some(path)) => e.file_path == path || e.command_text() == path,
        (None, None) => false,
    };
    let added: Vec<_> = after
        .iter()
        .filter(|e| is_new(before, e) && e.origin == EntryOrigin::Manual && same(e))
        .collect();
    let Some(last) = added.last() else {
        return match (cmd.media_item_id, path) {
            (Some(media), _) => format!("Insertion de l'élément n° {media}"),
            (None, Some(path)) => format!("Insertion de « {path} »"),
            (None, None) => "Insertion de rien".to_owned(),
        };
    };
    let place = place(after, last.id);
    let names: Vec<_> = added.iter().map(|e| line(e)).collect();
    format!("Insertion de {}{place}", names.join(", "))
}

fn kind(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Music => "musique",
        ItemKind::Jingle => "jingle",
        ItemKind::Id => "identifiant",
        ItemKind::Sweeper => "virgule sonore",
        ItemKind::Ad => "spot",
        ItemKind::News => "info",
        ItemKind::Voicetrack => "voice track",
        ItemKind::Bed => "tapis",
        ItemKind::Hook => "extraits à venir",
        ItemKind::Stream => "flux",
        ItemKind::Command => "commande",
        _ => "autre",
    }
}
