//! Ce que le serveur exige d'une categorie nouvelle, et pourquoi une categorie ne peut pas partir. Le serveur reste juge ; la demonstration repond comme lui.

use radio_client_core::{Error, Result};
use radio_contracts::{CategoryCreateRequest, ItemKind, text};

pub const MAX_CODE_LENGTH: usize = 32;
pub const MAX_NAME_LENGTH: usize = 128;

/// Natures proposees a la creation, dans l'ordre de la fiche.
pub const KINDS: &[ItemKind] = ItemKind::ALL;

/// Couleurs proposees d'un clic ; une couleur libre reste possible.
pub const SWATCHES: &[&str] = &[
    "#3B82F6", "#0EA5E9", "#10B981", "#84CC16", "#F59E0B", "#EF4444", "#EC4899", "#8B5CF6", "#64748B",
];

/// Vrai pour « #RRGGBB » (espaces autour ignores).
pub fn is_color(color: &str) -> bool {
    let color = color.trim();
    color.len() == 7
        && color
            .strip_prefix('#')
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Elements encore ranges dans la categorie, fichiers manquants compris.
pub fn has_items(code: &str, count: usize) -> String {
    format!("La catégorie {code} porte encore {count} élément(s) : déplacez-les ou supprimez-les d'abord.")
}

pub fn has_secondary_items(code: &str, count: usize) -> String {
    format!("La catégorie {code} porte encore {count} élément(s) en catégorie secondaire : retirez-les d'abord de cette catégorie.")
}

pub fn has_children(code: &str) -> String {
    format!("La catégorie {code} a des sous-catégories : supprimez-les d'abord.")
}

pub fn duplicate(code: &str) -> String {
    format!("La catégorie {code} existe déjà pour cette station.")
}

/// Code, nom et couleur nettoyes comme le fait le serveur, ou sa phrase de refus. L'appelant verifie le doublon de code.
pub fn clean(request: &CategoryCreateRequest) -> Result<(String, String, Option<String>)> {
    let refuse = |why: String| Err(Error::InvalidArgument(why));
    let code = request.code.trim();
    if code.is_empty() {
        return refuse("Code de catégorie obligatoire.".to_owned());
    }
    if text::len(code) > MAX_CODE_LENGTH {
        return refuse(format!("Code de catégorie : {MAX_CODE_LENGTH} caractères au plus."));
    }
    let name = request.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or(code);
    if text::len(name) > MAX_NAME_LENGTH {
        return refuse(format!("Nom de catégorie : {MAX_NAME_LENGTH} caractères au plus."));
    }
    let color = match request.color.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        Some(color) if is_color(color) => Some(color.to_ascii_uppercase()),
        Some(_) => return refuse("Couleur : format #RRGGBB attendu (ex. #6C9CFF).".to_owned()),
        None => None,
    };
    if request.kind.name().is_none() {
        return refuse("Nature inconnue.".to_owned());
    }
    Ok((code.to_owned(), name.to_owned(), color))
}
