//! Ordre et chemin des categories et des dossiers de la mediatheque.
//!
//! D'abord ce que la station a numerote (« 1 Musique », « 1-1 Musique club », « 10 Archives » : le numero compte comme un nombre), puis les noms par ordre
//! alphabetique, enfin ce qu'un signe en tete met a part (« _Archives »). L'arbre se parcourt parents d'abord ; un chemin s'ecrit « Bruitages › Foule ».

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

use radio_contracts::{CategoryDto, text};
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

/// Entre les niveaux d'un chemin de categorie.
pub const SEPARATOR: &str = " › ";

/// Categories dans l'ordre de l'arbre : chaque parent suivi de ses enfants. Un parent inconnu range a la racine ; une boucle ne fait rien perdre.
pub fn pre_order(categories: &[CategoryDto]) -> Vec<CategoryDto> {
    let ids: HashSet<i32> = categories.iter().map(|c| c.id).collect();
    let mut by_parent: HashMap<Option<i32>, Vec<&CategoryDto>> = HashMap::new();
    for c in categories {
        let parent = c.parent_id.filter(|p| *p != c.id && ids.contains(p));
        by_parent.entry(parent).or_default().push(c);
    }
    for siblings in by_parent.values_mut() {
        siblings.sort_by(|a, b| compare(&a.name, &b.name).then(a.id.cmp(&b.id)));
    }
    let mut result = Vec::with_capacity(categories.len());
    let mut seen = HashSet::new();
    // Une pile, dans l'ordre inverse : la profondeur de l'arbre vient du serveur.
    let mut pending: Vec<&CategoryDto> = by_parent.get(&None).into_iter().flatten().rev().copied().collect();
    while let Some(c) = pending.pop() {
        if seen.insert(c.id) {
            result.push(c.clone());
            pending.extend(by_parent.get(&Some(c.id)).into_iter().flatten().rev().copied());
        }
    }
    result.extend(categories.iter().filter(|c| seen.insert(c.id)).cloned());
    result
}

/// Chemin d'une categorie depuis la racine ; le nom seul pour une categorie de premier niveau, ou si la liste ne contient pas ses parents.
pub fn path(category: &CategoryDto, all: &[CategoryDto]) -> String {
    let mut parts = vec![category.name.as_str()];
    let mut current = category;
    for _ in 0..32 {
        let parent = current
            .parent_id
            .filter(|p| *p != current.id)
            .and_then(|p| all.iter().find(|c| c.id == p));
        let Some(parent) = parent else { break };
        parts.push(&parent.name);
        current = parent;
    }
    parts.reverse();
    parts.join(SEPARATOR)
}

/// Le texte (un chemin replie) contient-il tous les mots du filtre ? « bruit foule » trouve « Bruitages › Foule ».
pub fn matches_filter(folded_text: &str, filter: &str) -> bool {
    fold(filter).split(' ').all(|word| folded_text.contains(word))
}

/// Sans casse ni accents (« Émissions » -> « EMISSIONS »).
pub fn fold(text: &str) -> String {
    text.chars().map(fold_char).collect()
}

fn fold_char(c: char) -> char {
    let base = if c as u32 > 127 {
        let first = c.nfd().next().unwrap_or(c);
        if first.general_category() == GeneralCategory::NonspacingMark {
            c
        } else {
            first
        }
    } else {
        c
    };
    text::upper_char(base)
}

fn is_letter(c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Letter
}

fn is_letter_or_digit(c: char) -> bool {
    is_letter(c) || c.general_category() == GeneralCategory::DecimalNumber
}

/// Ordre des dossiers freres : « 1 x », « 1-1 x », « 2 x », « 10 x », « Émissions », « fun », « _depot ». Il ne depend pas des reglages du poste.
pub fn compare(x: &str, y: &str) -> Ordering {
    let set_aside = |name: &str| name.chars().next().is_some_and(|c| !is_letter_or_digit(c));
    let (mut a, mut b) = (x.trim(), y.trim());
    let (aside_a, aside_b) = (set_aside(a), set_aside(b));
    if aside_a != aside_b {
        return aside_a.cmp(&aside_b);
    }
    if aside_a {
        a = a.trim_start_matches(|c| !is_letter_or_digit(c));
        b = b.trim_start_matches(|c| !is_letter_or_digit(c));
    }
    compare_names(a, b).then_with(|| text::cmp_ordinal(x, y))
}

fn compare_names(x: &str, y: &str) -> Ordering {
    let (x, y): (Vec<char>, Vec<char>) = (x.chars().collect(), y.chars().collect());
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if x[i].is_ascii_digit() && y[j].is_ascii_digit() {
            let (a, b) = (number(&x, &mut i), number(&y, &mut j));
            let order = a.len().cmp(&b.len()).then_with(|| a.cmp(b));
            if order.is_ne() {
                return order;
            }
            continue;
        }
        let order = rank(x[i]).cmp(&rank(y[j])).then_with(|| fold_char(x[i]).cmp(&fold_char(y[j])));
        if order.is_ne() {
            return order;
        }
        i += 1;
        j += 1;
    }
    (x.len() - i).cmp(&(y.len() - j))
}

/// Suite de chiffres a partir de `at`, sans ses zeros de tete.
fn number<'a>(text: &'a [char], at: &mut usize) -> &'a [char] {
    let start = *at;
    while text.get(*at).is_some_and(char::is_ascii_digit) {
        *at += 1;
    }
    let digits = &text[start..*at];
    let zeros = digits.iter().take_while(|c| **c == '0').count();
    &digits[zeros..]
}

/// 0 espace, 1 ponctuation et symboles, 2 chiffre, 3 lettre.
fn rank(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_ascii_digit() {
        2
    } else if is_letter(c) {
        3
    } else {
        1
    }
}
