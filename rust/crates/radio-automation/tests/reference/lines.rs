//! Un fichier de reference et le tirage au sort qui l'accompagne.

use std::path::Path;

/// Ecart admis sur un instant, en millisecondes : le moteur date un depart avec l'horodatage reel du thread audio.
const TIME: f64 = 50.0;
/// Duree d'un tour de l'automation, en millisecondes.
const STEP: f64 = 20.0;
/// Ecart admis sur un niveau.
const LEVEL: f64 = 2e-4;

/// xorshift64, comme l'outil C#.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: i32) -> i32 {
        ((self.next() >> 11) % n as u64) as i32
    }

    pub fn one(&mut self, n: i32) -> bool {
        self.below(n) == 0
    }

    pub fn range(&mut self, from: i32, to: i32) -> i32 {
        from + self.below(to - from + 1)
    }

    pub fn pick<T: Clone>(&mut self, values: &[T]) -> T {
        values[self.below(values.len() as i32) as usize].clone()
    }

    pub fn maybe(&mut self, one_in: i32, from: i32, to: i32) -> Option<i32> {
        self.one(one_in).then(|| self.range(from, to))
    }
}

/// Un texte sur une ligne.
pub fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out
}

/// Un fichier produit sur une ligne : sous Windows, .NET y coupe les lignes en `\r\n`, la reference vient de Linux.
pub fn esc_file(text: &str) -> String {
    esc(&if cfg!(windows) {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    })
}

pub fn unesc(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next().unwrap() {
                'r' => '\r',
                'n' => '\n',
                't' => '\t',
                '0' => '\0',
                other => other,
            },
            c => c,
        });
    }
    out
}

pub fn or_dash(text: Option<impl ToString>) -> String {
    text.map_or_else(|| "-".to_owned(), |t| t.to_string())
}

pub fn bit(value: bool) -> u8 {
    value.into()
}

pub fn join<T: ToString>(values: impl IntoIterator<Item = T>, separator: &str) -> String {
    values.into_iter().map(|v| v.to_string()).collect::<Vec<_>>().join(separator)
}

/// Les lignes attendues, comparees au fur et a mesure ; le bilan tombe a [`finish`](Self::finish).
pub struct Lines {
    name: &'static str,
    expected: Vec<String>,
    actual: Vec<String>,
}

impl Lines {
    pub fn open(name: &'static str) -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(format!("{name}.txt"));
        let text = std::fs::read_to_string(path).unwrap();
        Lines {
            name,
            expected: text.strip_suffix('\n').unwrap().split('\n').map(str::to_owned).collect(),
            actual: Vec::new(),
        }
    }

    pub fn add(&mut self, line: impl Into<String>) {
        self.actual.push(line.into());
    }

    /// Les entrees des lignes attendues suivantes de forme « {before}entree{after}… », dans l'ordre ; s'arrete a la premiere autre ligne.
    pub fn inputs(&self, before: &str, after: &str) -> Vec<String> {
        let rest = self.expected[self.actual.len()..].iter();
        rest.map_while(|line| Some(line.strip_prefix(before)?.split_once(after)?.0.to_owned()))
            .collect()
    }

    /// Ligne attendue suivante : pour les entrees ecrites a la main, lues dans le fichier de reference.
    pub fn peek(&self) -> Option<&str> {
        self.expected.get(self.actual.len()).map(String::as_str)
    }

    pub fn finish(self) {
        if let Ok(dir) = std::env::var("RADIO_REF_OUT") {
            std::fs::write(Path::new(&dir).join(format!("{}.txt", self.name)), self.actual.join("\n") + "\n").unwrap();
        }
        let mut errors = Vec::new();
        for (i, (expected, actual)) in self.expected.iter().zip(&self.actual).enumerate() {
            if !same(expected, actual) {
                errors.push(format!("{}:{}\n  attendu {expected}\n  obtenu  {actual}", self.name, i + 1));
            }
        }
        let sizes = (self.expected.len(), self.actual.len());
        assert!(
            errors.is_empty() && sizes.0 == sizes.1,
            "{} ligne(s) differente(s), {sizes:?} lignes\n{}",
            errors.len(),
            errors[..errors.len().min(8)].join("\n")
        );
    }
}

/// Le tour d'une ligne « 219 antenne=… », et le reste ; 0 pour les autres lignes, comparees en entier.
fn step(line: &str) -> (u32, &str) {
    let split = line.strip_prefix(' ').and_then(|line| line.split_once(" antenne="));
    split.and_then(|(step, rest)| Some((step.parse().ok()?, rest))).unwrap_or((0, line))
}

fn same(expected: &str, actual: &str) -> bool {
    expected == actual || {
        let (expected, actual) = (step(expected), step(actual));
        let (a, b) = (split(expected.1), split(actual.1));
        // Un depart date un peu plus tot ou plus tard deplace d'autant le tour ou la ligne change d'etat.
        f64::from(expected.0.abs_diff(actual.0)) * STEP <= TIME && a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| a == b || near(a, b))
    }
}

/// Une ligne en mots, un nombre a tolerance (« @ », « ~ ») etant toujours un mot a lui seul.
fn split(line: &str) -> Vec<&str> {
    let mut words = Vec::new();
    for word in line.split(' ') {
        match word.find(['@', '~']) {
            Some(at) => words.extend([&word[..at], &word[at..]]),
            None => words.push(word),
        }
    }
    words
}

fn near(a: &str, b: &str) -> bool {
    let number = |s: &str, mark: char| s.strip_prefix(mark)?.parse::<f64>().ok();
    let close = |mark, tolerance: f64| match (number(a, mark), number(b, mark)) {
        (Some(a), Some(b)) => (a - b).abs() <= tolerance,
        _ => false,
    };
    close('@', TIME) || close('~', LEVEL)
}
