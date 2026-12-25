//! Un fichier de reference en texte : une valeur par ligne, « cle = valeur », echappee comme par l'outil C#.

use std::collections::VecDeque;
use std::fmt::Display;
use std::num::ParseFloatError;
use std::path::PathBuf;

use crate::SAMPLE;

pub struct Lines {
    name: String,
    expected: VecDeque<String>,
    count: usize,
    errors: Vec<String>,
    different: usize,
    worst: f64,
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..' ' | '\u{7f}' => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}

impl Lines {
    pub fn open(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
        let text = std::fs::read_to_string(path).unwrap();
        Lines {
            name: name.to_owned(),
            expected: text.strip_suffix('\n').unwrap().split('\n').map(str::to_owned).collect(),
            count: 0,
            errors: Vec::new(),
            different: 0,
            worst: 0.0,
        }
    }

    fn next(&mut self) -> String {
        self.count += 1;
        self.expected.pop_front().unwrap_or_else(|| "(fin du fichier)".to_owned())
    }

    fn error(&mut self, expected: &str, actual: &str) {
        let short = |s: &str| s.chars().take(600).collect::<String>();
        self.errors.push(format!(
            "{}:{}\n  attendu {}\n  obtenu  {}",
            self.name,
            self.count,
            short(expected),
            short(actual)
        ));
        assert!(self.errors.len() < 12, "{}", self.errors.join("\n"));
    }

    /// Ligne suivante, au caractere pres ; `None` s'ecrit `<null>`.
    pub fn add<'a>(&mut self, key: &str, value: impl Into<Option<&'a str>>) {
        let actual = format!("{} = {}", escape(key), value.into().map_or("<null>".to_owned(), escape));
        // Machine sans DNS : meme cas (nom inconnu), autre texte du systeme.
        let actual = actual.replace("Temporary failure in name resolution", "Name or service not known");
        let expected = self.next();
        if actual != expected {
            self.error(&expected, &actual);
        }
    }

    pub fn show(&mut self, key: &str, value: impl Display) {
        self.add(key, value.to_string().as_str());
    }

    /// Ligne suivante, corrigee a dessein : la reference garde `csharp`, la version Rust rend autre chose.
    pub fn corrected(&mut self, key: &str, value: impl Display, csharp: impl Display) {
        assert_ne!(value.to_string(), csharp.to_string(), "{key} : plus rien a corriger");
        self.show(key, csharp);
    }

    /// Ligne suivante, des echantillons `f32`, a [`SAMPLE`] pres.
    pub fn samples(&mut self, key: &str, values: &[f32]) {
        let values: Vec<f64> = values.iter().map(|&v| v.into()).collect();
        self.list(key, &values, |v| v.parse::<f32>().map(f64::from), |_| SAMPLE);
    }

    /// Ligne suivante, une liste de nombres separes par des espaces ou des virgules, a la tolerance pres.
    pub fn numbers(&mut self, key: &str, values: &[f64], tolerance: impl Fn(f64) -> f64) {
        self.list(key, values, str::parse, tolerance);
    }

    fn list(&mut self, key: &str, values: &[f64], parse: impl Fn(&str) -> Result<f64, ParseFloatError>, tolerance: impl Fn(f64) -> f64) {
        let expected = self.next();
        let prefix = format!("{} = ", escape(key));
        let Some(list) = expected.strip_prefix(&prefix) else {
            return self.error(&expected, &prefix);
        };
        let wanted: Vec<f64> = list
            .split([' ', ','])
            .filter(|v| !v.is_empty())
            .map(|v| parse(v).unwrap_or_else(|_| panic!("{v} n'est pas un nombre")))
            .collect();
        if wanted.len() != values.len() {
            return self.error(
                &format!("{prefix}{} valeurs", wanted.len()),
                &format!("{prefix}{} valeurs", values.len()),
            );
        }
        for (i, (&a, &e)) in values.iter().zip(&wanted).enumerate() {
            if a == e || a.is_nan() && e.is_nan() {
                continue;
            }
            self.different += 1;
            let gap = (a - e).abs();
            if gap <= tolerance(e) {
                self.worst = self.worst.max(gap);
            } else {
                return self.error(&format!("{prefix}[{i}] {e}"), &format!("{prefix}[{i}] {a}"));
            }
        }
    }

    /// Passe les lignes de cette famille, comparees ailleurs.
    pub fn skip(&mut self, prefix: &str) {
        while self.expected.front().is_some_and(|l| l.starts_with(prefix)) {
            self.next();
        }
    }

    pub fn finish(mut self) {
        if let Some(next) = self.expected.front().cloned() {
            self.count += 1;
            self.error(&format!("{next} (et {} de plus)", self.expected.len() - 1), "(fin)");
        }
        assert!(self.errors.is_empty(), "{}", self.errors.join("\n"));
        println!(
            "{} : {} lignes, {} nombres differents, ecart maximal {:e}",
            self.name, self.count, self.different, self.worst
        );
    }
}
