//! Verification indulgente d'un preset Stereo Tool (.sts, ADR-0041). Un .sts est un fichier texte de reglages (sections « [ … ] » et lignes
//! « clé=valeur », comme le .stereo_tool.rc de la version web) ; Thimeo ne documente pas son format et un preset protege peut etre binaire.
//! On refuse donc seulement ce qui ne peut pas en etre un : fichier vide ou enorme, et les formats reconnus d'autre chose (programme, archive,
//! PDF, audio, image, page web d'un telechargement rate). Le reste passe, avec un avertissement s'il ne ressemble pas a des reglages : c'est
//! stereo_tool_cmd qui juge au demarrage, et un preset qu'il refuse fait passer le traitement en secours brut, jamais l'antenne en silence.

/// Verdict sur un fichier propose comme preset Stereo Tool : refus (avec la raison) ou acceptation (avec d'eventuels avertissements).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StsCheck {
    pub accepted: bool,
    pub refusal: Option<String>,
    pub warnings: Vec<String>,
    pub looks_like_stereo_tool: bool,
}

pub const MIN_BYTES: i64 = 16;
pub const MAX_BYTES: i64 = 16 * 1024 * 1024;
/// Octets du debut du fichier examines.
pub const HEAD_BYTES: usize = 64 * 1024;

pub fn check(head: &[u8], length: i64, file_name: Option<&str>) -> StsCheck {
    if length < MIN_BYTES {
        return refuse(format!(
            "fichier vide ou tronqué ({length} octet{})",
            if length > 1 { "s" } else { "" }
        ));
    }
    if length > MAX_BYTES {
        return refuse(format!(
            "fichier trop gros pour un preset Stereo Tool ({:.1} Mo, 16 Mo au plus)",
            length as f64 / (1024.0 * 1024.0)
        ));
    }
    if let Some(other) = foreign(head) {
        return refuse(format!("ce fichier est {other}, pas un preset Stereo Tool (.sts)"));
    }

    let mut warnings = Vec::new();
    let ext = extension(file_name.unwrap_or_default()).to_lowercase();
    if ext != ".sts" {
        warnings.push(if ext.is_empty() {
            "fichier sans extension : un preset Stereo Tool porte d'habitude l'extension .sts".to_owned()
        } else {
            format!("extension « {ext} » : un preset Stereo Tool porte d'habitude l'extension .sts")
        });
    }

    let mut marker = false;
    if head.contains(&0) {
        warnings.push("fichier binaire : accepté (preset protégé ?) ; Stereo Tool dira au démarrage s'il sait le lire".to_owned());
    } else {
        let text = String::from_utf8_lossy(head);
        let folded = text.to_ascii_lowercase();
        marker = folded.contains("stereo tool") || folded.contains("stereotool");
        let lines = || text.split('\n').map(str::trim);
        let is_section = |line: &str| line.starts_with('[') && line.ends_with(']');
        let sections = lines().any(is_section);
        let pairs = lines().any(|line| !is_section(line) && line.find('=').is_some_and(|at| at > 0));
        if !sections && !pairs {
            warnings.push(
                "aucune section « [ … ] » ni ligne « clé=valeur » : vérifiez qu'il s'agit bien d'un preset exporté par Stereo Tool"
                    .to_owned(),
            );
        }
    }
    StsCheck {
        accepted: true,
        refusal: None,
        warnings,
        looks_like_stereo_tool: marker,
    }
}

fn refuse(reason: String) -> StsCheck {
    StsCheck {
        accepted: false,
        refusal: Some(reason),
        warnings: Vec::new(),
        looks_like_stereo_tool: false,
    }
}

/// `Path.GetExtension` : du dernier point du nom, compris ; vide pour un point final.
fn extension(file_name: &str) -> &str {
    let name = file_name.rsplit('/').next().unwrap_or_default();
    match name.rfind('.') {
        Some(at) if at + 1 < name.len() => &name[at..],
        _ => "",
    }
}

/// Nature reconnue d'un fichier qui n'est pas un preset (« un programme Linux »…), `None` sinon.
fn foreign(h: &[u8]) -> Option<&'static str> {
    if h.starts_with(b"\x7FELF") {
        return Some("un programme Linux (ELF)");
    }
    if h.starts_with(b"MZ") {
        return Some("un programme Windows");
    }
    if h.starts_with(b"PK\x03\x04") {
        return Some("une archive ZIP (décompressez-la et envoyez le .sts qu'elle contient)");
    }
    if h.starts_with(b"%PDF") {
        return Some("un document PDF");
    }
    if h.starts_with(b"ID3") || (h.len() >= 2 && h[0] == 0xFF && h[1] & 0xE0 == 0xE0 && h[1] != 0xFE) {
        return Some("un fichier audio MP3");
    }
    if h.starts_with(b"RIFF") {
        return Some("un fichier audio WAV");
    }
    if h.starts_with(b"OggS") || h.starts_with(b"fLaC") {
        return Some("un fichier audio (Ogg / FLAC)");
    }
    if h.starts_with(b"\x89PNG") || h.starts_with(b"GIF8") || h.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("une image");
    }
    let start = String::from_utf8_lossy(&h[..h.len().min(512)]);
    let start = start.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']).to_lowercase();
    if start.starts_with("<!doctype html") || start.starts_with("<html") || (start.starts_with("<?xml") && start.contains("<html")) {
        return Some("une page web (téléchargement raté ?)");
    }
    None
}
