//! Ordre des textes sous la culture francaise du poste, comme `string.CompareTo` : lettres d'abord, puis accents, puis casse ; les caracteres de commande ne comptent pas.

use unicode_normalization::UnicodeNormalization;

/// Signes, dans leur ordre ; viennent ensuite les chiffres, puis les lettres.
const SIGNS: &str = " _-–—,;:!?.·'‘’‚\"“”„«»()[]{}§¶@*/\\&#%`´^¯¨°©®+±÷×<=>|¦~¤¢$£¥€";
/// Accents, dans leur ordre.
const MARKS: &str = "\u{301}\u{300}\u{306}\u{302}\u{30c}\u{30a}\u{308}\u{30b}\u{303}\u{307}\u{338}\u{327}\u{328}\u{304}";
/// Entre les deux lettres d'une ligature.
const LIGATURE: u32 = 1000;

/// Cle de tri d'un texte.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextKey {
    letters: Vec<(u8, u32)>,
    accents: Vec<u32>,
    case: Vec<bool>,
}

impl TextKey {
    pub fn new(text: &str) -> Self {
        let mut key = TextKey::default();
        for c in text.nfkd() {
            match c {
                'œ' | 'Œ' => key.ligature('o', 'e', c == 'Œ'),
                'æ' | 'Æ' => key.ligature('a', 'e', c == 'Æ'),
                'ß' => key.ligature('s', 's', false),
                'ø' | 'Ø' => {
                    key.letter('o', c == 'Ø');
                    key.mark('\u{338}');
                }
                '\u{300}'..='\u{36f}' => key.mark(c),
                c if c.is_control() && !c.is_whitespace() => {}
                c => key.letter(c, c.is_uppercase()),
            }
        }
        key
    }

    fn letter(&mut self, c: char, upper: bool) {
        let c = if upper { c.to_lowercase().next().unwrap_or(c) } else { c };
        let class = if c.is_whitespace() {
            0
        } else if c.is_numeric() {
            2
        } else if c.is_alphabetic() {
            3
        } else {
            1
        };
        let rank = if class == 1 { SIGNS.chars().position(|s| s == c) } else { None };
        // Un signe inconnu vient apres les autres.
        let weight = rank.map_or(u32::from(c) + if class == 1 { 0x1_0000 } else { 0 }, |r| r as u32);
        self.letters.push((class, if class == 0 { 0 } else { weight }));
        self.accents.push(0);
        self.case.push(upper);
    }

    fn mark(&mut self, c: char) {
        let rank = MARKS.chars().position(|m| m == c).map_or(u32::from(c), |r| r as u32 + 1);
        self.accents.push(rank);
    }

    fn ligature(&mut self, first: char, second: char, upper: bool) {
        self.letter(first, upper);
        self.accents.push(LIGATURE);
        self.letter(second, upper);
    }
}
