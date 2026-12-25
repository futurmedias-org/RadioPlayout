//! Lecture des sources pour les gardes statiques : fichiers, litteraux de chaine (C# et Rust), geste ecrit a la main.

use std::path::{Path, PathBuf};

pub fn root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    here.ancestors().nth(3).unwrap().to_owned()
}

pub fn desktop() -> PathBuf {
    root().join("src/Client/Radio.Client.Desktop")
}

pub fn presentation() -> PathBuf {
    root().join("src/Client/Radio.Client.Presentation")
}

pub fn rust_sources() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap().join("src")
}

/// Fichiers d'une extension sous un dossier (hors obj et bin), avec leur texte.
pub fn files(dir: &Path, extension: &str) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if !path.ends_with("obj") && !path.ends_with("bin") {
                    folders.push(path);
                }
            } else if path.extension().is_some_and(|e| e == extension) {
                let text = std::fs::read_to_string(&path).unwrap();
                found.push((path, text));
            }
        }
    }
    found.sort();
    found
}

/// « src/…/Vue.axaml:12 ».
pub fn place(file: &Path, text: &str, at: usize) -> String {
    let root = root();
    let line = text.as_bytes()[..at].iter().filter(|b| **b == b'\n').count() + 1;
    format!("{}:{line}", file.strip_prefix(&root).unwrap_or(file).display())
}

/// Endroits ou un geste est ecrit a la Windows : « Ctrl+ », « Alt+ », « Maj+ », pas au milieu d'un mot.
pub fn written_gestures(text: &str) -> Vec<usize> {
    let starts_word = |at: usize| !text[..at].chars().next_back().is_some_and(char::is_alphanumeric);
    let mut found: Vec<usize> = ["Ctrl+", "Alt+", "Maj+"]
        .iter()
        .flat_map(|key| text.match_indices(key))
        .map(|(at, _)| at)
        .collect();
    found.retain(|at| starts_word(*at));
    found.sort();
    found
}

#[derive(Debug)]
pub struct Literal {
    pub text: String,
    pub start: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Language {
    CSharp,
    Rust,
}

pub fn csharp_literals(source: &str) -> Vec<Literal> {
    Reader::read(source, Language::CSharp)
}

pub fn rust_literals(source: &str) -> Vec<Literal> {
    Reader::read(source, Language::Rust)
}

/// Litteraux d'un source, hors commentaires ; les trous d'interpolation du C# sont lus a part.
struct Reader<'a> {
    source: &'a str,
    language: Language,
    at: usize,
    found: Vec<Literal>,
}

impl<'a> Reader<'a> {
    fn read(source: &'a str, language: Language) -> Vec<Literal> {
        let mut reader = Self {
            source,
            language,
            at: 0,
            found: Vec::new(),
        };
        while let Some(c) = reader.peek() {
            if reader.skips_comment() || reader.skips_char() || reader.reads_literal() {
                continue;
            }
            reader.at += c.len_utf8();
        }
        reader.found
    }

    fn rest(&self) -> &'a str {
        &self.source[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn take(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += c.len_utf8();
        Some(c)
    }

    fn eats(&mut self, text: &str) -> bool {
        let found = self.rest().starts_with(text);
        if found {
            self.at += text.len();
        }
        found
    }

    fn skips_comment(&mut self) -> bool {
        let rest = self.rest();
        let end = if rest.starts_with("//") {
            rest.find('\n')
        } else if rest.starts_with("/*") {
            rest.find("*/").map(|end| end + 2)
        } else {
            return false;
        };
        self.at += end.unwrap_or(rest.len());
        true
    }

    /// Un caractere entre apostrophes ; une duree de vie n'en est pas un.
    fn skips_char(&mut self) -> bool {
        let mut chars = self.rest().char_indices();
        if chars.next().is_none_or(|(_, c)| c != '\'') {
            return false;
        }
        if chars.next().is_some_and(|(_, c)| c == '\\') {
            chars.next();
        }
        let closes = match chars.next() {
            Some((at, '\'')) => Some(at),
            // '\u{2212}', '\x1b'
            _ if self.rest().starts_with("'\\") => self.rest()[2..].find('\'').map(|at| at + 2),
            _ => None,
        };
        if let Some(at) = closes {
            self.at += at + 1;
        }
        closes.is_some()
    }

    fn reads_literal(&mut self) -> bool {
        let (start, before) = (self.at, self.source[..self.at].chars().next_back());
        let rest = self.rest();
        let Some(quote) = rest.find('"') else { return false };
        let prefix = &rest[..quote];
        match self.language {
            Language::CSharp => {
                if prefix.len() > 3 || !prefix.chars().all(|c| matches!(c, '$' | '@')) {
                    return false;
                }
                self.at += quote;
                self.csharp(start, prefix.contains('$'), prefix.contains('@'));
            }
            Language::Rust => {
                let raw = prefix.strip_prefix("br").or(prefix.strip_prefix('r'));
                let hashes = raw.filter(|hashes| hashes.bytes().all(|b| b == b'#'));
                if !(prefix.is_empty() || prefix == "b" || hashes.is_some())
                    || (!prefix.is_empty() && before.is_some_and(|c| c.is_alphanumeric() || c == '_'))
                {
                    return false;
                }
                self.at += quote + 1;
                self.rust(start, hashes.map(str::len));
            }
        }
        true
    }

    fn rust(&mut self, start: usize, hashes: Option<usize>) {
        let mut text = String::new();
        if let Some(count) = hashes {
            let close = format!("\"{}", "#".repeat(count));
            let end = self.rest().find(&close).unwrap_or(self.rest().len());
            text.push_str(&self.rest()[..end]);
            self.at += end + close.len();
        } else {
            while let Some(c) = self.take() {
                match c {
                    '"' => break,
                    '\\' => match self.take() {
                        Some('\n') => self.at += self.rest().len() - self.rest().trim_start().len(),
                        Some('u') => {
                            let code = self.rest().trim_start_matches('{').split('}').next().unwrap_or_default();
                            text.extend(u32::from_str_radix(code, 16).ok().and_then(char::from_u32));
                            self.at += code.len() + 2;
                        }
                        Some('n') => text.push('\n'),
                        other => text.extend(other),
                    },
                    c => text.push(c),
                }
            }
        }
        self.found.push(Literal { text, start });
    }

    fn csharp(&mut self, start: usize, interpolated: bool, verbatim: bool) {
        let raw = self.eats("\"\"\"");
        if !raw {
            self.eats("\"");
        }
        let mut text = String::new();
        loop {
            if raw && self.eats("\"\"\"")
                || verbatim && !self.rest().starts_with("\"\"") && self.eats("\"")
                || !raw && !verbatim && self.eats("\"")
            {
                break;
            }
            if verbatim && self.eats("\"\"") {
                text.push('"');
            } else if interpolated && !raw && self.eats("{{") {
                text.push('{');
            } else if interpolated && !raw && self.eats("}}") {
                text.push('}');
            } else if interpolated && self.eats("{") {
                // Du code, avec ses propres litteraux, jusqu'a l'accolade fermante.
                text.push('\u{1}');
                let mut depth = 1;
                while depth > 0 && self.peek().is_some() {
                    if self.reads_literal() {
                        continue;
                    }
                    match self.take() {
                        Some('{') => depth += 1,
                        Some('}') => depth -= 1,
                        _ => {}
                    }
                }
            } else if !raw && !verbatim && self.eats("\\") {
                text.extend(self.take());
            } else {
                match self.take() {
                    None | Some('\n') if !raw && !verbatim => break,
                    None => break,
                    Some(c) => text.push(c),
                }
            }
        }
        self.found.push(Literal { text, start });
    }
}

#[test]
fn literals_are_read_as_the_compilers_do() {
    let texts = |literals: Vec<Literal>| literals.into_iter().map(|literal| literal.text).collect::<Vec<_>>();
    let csharp = r#"var a = "un"; // "non" var b = '"';
var c = $"deux {F("trois")} {{x}}"; var d = @"qua""tre"; /* "non" */ var e = "";"#;
    assert_eq!(texts(csharp_literals(csharp)), ["un", "trois", "deux \u{1} {x}", "qua\"tre", ""]);
    let rust = "let a: &'a str = \"un \\\"mot\\\"\"; let c = '\"'; // \"non\"\nlet d = r#\"de\"ux\"#; let e = \"\\u{2212}1\"; let f = '\\u{e9}'; g(\"fin\")";
    assert_eq!(texts(rust_literals(rust)), ["un \"mot\"", "de\"ux", "−1", "fin"]);
}
