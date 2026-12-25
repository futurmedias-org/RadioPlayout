//! Choix d'une police : famille (`avares://...#Inter`), graisse et italique, puis repli sur les polices du systeme pour un caractere absent.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use skia_safe::{FontMgr, FontStyle, font_style};

use super::{FontFace, Simulations};
use crate::assets::Assets;

/// Nom que donne Avalonia a la police par defaut de l'application.
pub const DEFAULT_FAMILY: &str = "$Default";

/// Une police demandee.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Typeface {
    pub family: Rc<str>,
    pub weight: i32,
    pub italic: bool,
}

/// Une police du dossier d'une famille : famille, graisse, contenu.
struct Installed {
    family: String,
    weight: i32,
    bytes: Vec<u8>,
}

/// Police de secours cherchee pour un caractere : lui, la graisse et l'italique.
type Fallback = (char, i32, bool);

/// Les polices de l'application, chargees a la premiere demande.
pub struct FontLibrary {
    assets: Rc<dyn Assets>,
    default_family: Rc<str>,
    folders: RefCell<HashMap<String, Rc<Vec<Installed>>>>,
    faces: RefCell<HashMap<Typeface, Option<Rc<FontFace>>>>,
    fallbacks: RefCell<HashMap<Fallback, Option<Rc<FontFace>>>>,
}

impl FontLibrary {
    /// `default_family` remplace une famille absente ou inconnue.
    pub fn new(assets: Rc<dyn Assets>, default_family: &str) -> Self {
        Self {
            assets,
            default_family: default_family.into(),
            folders: RefCell::default(),
            faces: RefCell::default(),
            fallbacks: RefCell::default(),
        }
    }

    /// Police d'une famille, ou a defaut celle de l'application. Vide seulement si meme celle-ci est absente.
    pub fn face(&self, typeface: &Typeface) -> Option<Rc<FontFace>> {
        if let Some(face) = self.faces.borrow().get(typeface) {
            return face.clone();
        }
        let face = typeface
            .family
            .split(',')
            .map(str::trim)
            .filter(|family| !family.is_empty() && *family != DEFAULT_FAMILY)
            .find_map(|family| self.load(family, typeface))
            .or_else(|| self.load(&self.default_family, typeface));
        self.faces.borrow_mut().insert(typeface.clone(), face.clone());
        face
    }

    /// Police du systeme qui contient un caractere.
    pub fn fallback(&self, c: char, typeface: &Typeface) -> Option<Rc<FontFace>> {
        let key = (c, typeface.weight, typeface.italic);
        if let Some(face) = self.fallbacks.borrow().get(&key) {
            return face.clone();
        }
        let slant = if typeface.italic {
            font_style::Slant::Italic
        } else {
            font_style::Slant::Upright
        };
        let style = FontStyle::new(typeface.weight.into(), font_style::Width::NORMAL, slant);
        let face = FontMgr::new()
            .match_family_style_character("", style, &["fr-FR"], c as i32)
            .and_then(|typeface| FontFace::from_typeface(typeface).ok())
            .map(Rc::new);
        self.fallbacks.borrow_mut().insert(key, face.clone());
        face
    }

    /// Charge une famille embarquee : `avares://Application/Dossier#Famille`.
    fn load(&self, family: &str, typeface: &Typeface) -> Option<Rc<FontFace>> {
        let (folder, name) = family.split_once('#')?;
        let installed = self.folder(folder);
        let weights: Vec<i32> = installed.iter().filter(|f| f.family == name).map(|f| f.weight).collect();
        let weight = nearest_weight(&weights, typeface.weight)?;
        let font = installed.iter().find(|f| f.family == name && f.weight == weight)?;
        let simulations = Simulations {
            oblique: typeface.italic,
            bold: typeface.weight >= 600 && weight < typeface.weight,
        };
        FontFace::with_simulations(font.bytes.clone(), simulations).ok().map(Rc::new)
    }

    fn folder(&self, folder: &str) -> Rc<Vec<Installed>> {
        if let Some(fonts) = self.folders.borrow().get(folder) {
            return fonts.clone();
        }
        let fonts: Vec<Installed> = self
            .assets
            .list(folder)
            .into_iter()
            .filter(|uri| uri.ends_with(".ttf") || uri.ends_with(".otf"))
            .filter_map(|uri| self.assets.load(&uri))
            .filter_map(|bytes| {
                let face = FontFace::new(bytes.clone()).ok()?;
                Some(Installed {
                    family: face.family()?,
                    weight: face.weight(),
                    bytes,
                })
            })
            .collect();
        let fonts = Rc::new(fonts);
        self.folders.borrow_mut().insert(folder.to_owned(), fonts.clone());
        fonts
    }
}

/// Graisse la plus proche, dans l'ordre d'essai d'Avalonia (`TryFindWeightFallback`).
fn nearest_weight(weights: &[i32], wanted: i32) -> Option<i32> {
    let up = |end: i32| (0..).map(|i| wanted + i * 50).take_while(move |w| *w <= end);
    let down = || (0..).map(|i| wanted - i * 50).take_while(|w| *w >= 100);
    let order: Vec<i32> = if wanted < 400 {
        down().chain(up(900)).collect()
    } else if wanted <= 500 {
        up(500).chain(down()).chain(up(900)).collect()
    } else {
        up(900).chain(down()).collect()
    };
    if weights.contains(&wanted) {
        return Some(wanted);
    }
    order.into_iter().find(|w| weights.contains(w)).or_else(|| weights.first().copied())
}

#[cfg(test)]
mod tests {
    use super::nearest_weight;

    #[test]
    fn nearest_weight_follows_avalonia_order() {
        assert_eq!(nearest_weight(&[400, 600, 700], 500), Some(400));
        assert_eq!(nearest_weight(&[400, 600, 700], 900), Some(700));
        assert_eq!(nearest_weight(&[400, 500, 700], 600), Some(700));
        assert_eq!(nearest_weight(&[400, 700], 300), Some(400));
        assert_eq!(nearest_weight(&[], 400), None);
    }
}
