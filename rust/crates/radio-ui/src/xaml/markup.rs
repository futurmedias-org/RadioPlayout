//! Extensions de balisage : `{Binding Titre, Converter={x:Static c:Convertisseurs.Majuscules}}`.

use super::XamlValue;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MarkupError {
    #[error("accolade fermante attendue dans « {0} »")]
    Unclosed(String),
    #[error("texte en trop après l'accolade fermante dans « {0} »")]
    Trailing(String),
    #[error("nom d'extension attendu dans « {0} »")]
    Name(String),
}

/// `{Nom positionnel, Nom=valeur}`.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkupExtension {
    /// Nom tel qu'il est ecrit, prefixe compris : `Binding`, `x:Static`, `c:Key`.
    pub name: String,
    pub positional: Vec<MarkupValue>,
    pub named: Vec<(String, MarkupValue)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MarkupValue {
    Text(String),
    Markup(MarkupExtension),
}

impl MarkupExtension {
    /// Un argument nomme.
    pub fn argument(&self, name: &str) -> Option<&MarkupValue> {
        self.named.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

/// Valeur d'un attribut : une extension si elle commence par `{`, sauf `{}` qui echappe le reste.
pub(super) fn value(source: &str) -> Result<XamlValue, MarkupError> {
    if let Some(text) = source.strip_prefix("{}") {
        return Ok(XamlValue::Text(text.to_owned()));
    }
    if !source.starts_with('{') {
        return Ok(XamlValue::Text(source.to_owned()));
    }
    let mut reader = Reader { source, rest: source };
    let extension = reader.extension()?;
    if !reader.rest.trim().is_empty() {
        return Err(MarkupError::Trailing(source.to_owned()));
    }
    Ok(XamlValue::Markup(extension))
}

struct Reader<'a> {
    source: &'a str,
    rest: &'a str,
}

impl Reader<'_> {
    fn skip_blanks(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn take(&mut self, expected: char) -> bool {
        match self.rest.strip_prefix(expected) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn extension(&mut self) -> Result<MarkupExtension, MarkupError> {
        self.take('{');
        self.skip_blanks();
        let end = self
            .rest
            .find(|c: char| c.is_whitespace() || c == '}' || c == ',')
            .ok_or_else(|| self.unclosed())?;
        if end == 0 {
            return Err(MarkupError::Name(self.source.to_owned()));
        }
        let mut extension = MarkupExtension {
            name: self.rest[..end].to_owned(),
            positional: Vec::new(),
            named: Vec::new(),
        };
        self.rest = &self.rest[end..];
        loop {
            self.skip_blanks();
            if self.take('}') {
                return Ok(extension);
            }
            if self.take(',') {
                continue;
            }
            if self.rest.is_empty() {
                return Err(self.unclosed());
            }
            match self.argument_name() {
                Some(name) => {
                    let value = self.argument()?;
                    extension.named.push((name, value));
                }
                None => {
                    let value = self.argument()?;
                    extension.positional.push(value);
                }
            }
        }
    }

    /// `Nom=` : un identifiant suivi d'un signe egal. `Mode==` ou un chemin de liaison n'en sont pas.
    fn argument_name(&mut self) -> Option<String> {
        let end = self
            .rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == ':'))?;
        let after = self.rest[end..].trim_start();
        if end == 0 || !after.starts_with('=') {
            return None;
        }
        let name = self.rest[..end].to_owned();
        self.rest = &after[1..];
        self.skip_blanks();
        Some(name)
    }

    fn argument(&mut self) -> Result<MarkupValue, MarkupError> {
        // `{}` au debut d'une valeur (StringFormat={}{0:0.0}) echappe la suite.
        if let Some(rest) = self.rest.strip_prefix("{}") {
            self.rest = rest;
            return self.text().map(MarkupValue::Text);
        }
        if self.rest.starts_with('{') {
            return self.extension().map(MarkupValue::Markup);
        }
        for quote in ['\'', '"'] {
            if self.take(quote) {
                let end = self.rest.find(quote).ok_or_else(|| self.unclosed())?;
                let text = self.rest[..end].to_owned();
                self.rest = &self.rest[end + 1..];
                return Ok(MarkupValue::Text(text.strip_prefix("{}").map(str::to_owned).unwrap_or(text)));
            }
        }
        self.text().map(MarkupValue::Text)
    }

    /// Texte nu, jusqu'a la virgule ou l'accolade fermante de ce niveau ; parentheses, crochets et accolades internes gardent leurs virgules.
    fn text(&mut self) -> Result<String, MarkupError> {
        let mut depth = 0usize;
        for (i, c) in self.rest.char_indices() {
            match c {
                '(' | '[' | '{' => depth += 1,
                '}' if depth == 0 => return Ok(self.cut(i)),
                ',' if depth == 0 => return Ok(self.cut(i)),
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        Err(self.unclosed())
    }

    fn cut(&mut self, end: usize) -> String {
        let text = self.rest[..end].trim_end().to_owned();
        self.rest = &self.rest[end..];
        text
    }

    fn unclosed(&self) -> MarkupError {
        MarkupError::Unclosed(self.source.to_owned())
    }
}
