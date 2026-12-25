//! Lecture des formulaires des pages, comme les lie ASP.NET Core : formulaire, puis adresse de la route, puis parametres de l'adresse ; un texte vide vaut
//! « absent », une valeur illisible laisse la valeur par defaut.

use axum::body::Bytes;
use chrono::NaiveDate;
use radio_contracts::text;

use crate::http::{Ctx, Failure, Fields};

/// Un fichier envoye.
#[derive(Clone, Debug)]
pub struct Upload {
    pub field: String,
    pub file_name: String,
    pub content: Bytes,
}

/// Champs et fichiers d'un formulaire.
#[derive(Clone, Debug, Default)]
pub struct Form {
    pub fields: Fields,
    pub files: Vec<Upload>,
}

impl Form {
    /// Champs et fichiers d'un envoi, au plus.
    const MAX_PARTS: usize = 1024;

    /// `None` : le corps n'est pas un formulaire lisible.
    pub(super) async fn read(ctx: &mut Ctx, limit: usize) -> Result<Option<Self>, Failure> {
        let kind = ctx.header("content-type").unwrap_or_default().to_owned();
        let (name, parameters) = kind.split_once(';').unwrap_or((&kind, ""));
        if name.trim().eq_ignore_ascii_case("multipart/form-data") {
            let boundary = parameters
                .split(';')
                .filter_map(|p| p.split_once('='))
                .find(|(name, _)| name.trim().eq_ignore_ascii_case("boundary"))
                .map(|(_, value)| value.trim().trim_matches('"').to_owned());
            let content = ctx.bytes(limit).await?;
            return Ok(boundary
                .filter(|b| !b.is_empty() && b.len() <= 128)
                .and_then(|b| Self::parts(&content, &b)));
        }
        Ok(ctx.form(limit).await?.map(|fields| Self { fields, files: Vec::new() }))
    }

    /// Un corps multipart/form-data (RFC 7578) deja en memoire.
    fn parts(content: &Bytes, boundary: &str) -> Option<Self> {
        let mut form = Self::default();
        let delimiter = format!("\r\n--{boundary}");
        let mut at = if content.starts_with(&delimiter.as_bytes()[2..]) {
            delimiter.len() - 2
        } else {
            find(content, delimiter.as_bytes())? + delimiter.len()
        };
        for _ in 0..Self::MAX_PARTS {
            let rest = &content[at..];
            if rest.starts_with(b"--") {
                return Some(form);
            }
            // Fin de la ligne du separateur, puis les en-tetes du morceau.
            at += find(rest, b"\r\n")?;
            let head = find(&content[at..], b"\r\n\r\n")?;
            let headers = std::str::from_utf8(&content[at..at + head]).ok()?;
            at += head + 4;
            let length = find(&content[at..], delimiter.as_bytes())?;
            let body = content.slice(at..at + length);
            at += length + delimiter.len();
            let disposition = headers
                .split("\r\n")
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-disposition"))
                .map(|(_, value)| value)?;
            let field = parameter(disposition, "name")?;
            match parameter(disposition, "filename") {
                None => form.fields.push(field, String::from_utf8_lossy(&body).into_owned()),
                // Sans nom : le champ de fichier est reste vide.
                Some(name) if name.is_empty() && body.is_empty() => {}
                Some(file_name) => form.files.push(Upload {
                    field,
                    file_name,
                    content: body,
                }),
            }
        }
        None
    }
}

fn find(content: &[u8], needle: &[u8]) -> Option<usize> {
    let first = needle[0];
    let mut at = 0;
    while let Some(next) = content.get(at..)?.iter().position(|b| *b == first) {
        at += next;
        if content[at..].starts_with(needle) {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// Un parametre d'un en-tete : `name="valeur"`. Un navigateur ecrit %22 pour un guillemet.
fn parameter(header: &str, name: &str) -> Option<String> {
    let mut rest = header;
    while let Some(semicolon) = rest.find(';') {
        rest = rest[semicolon + 1..].trim_start();
        let (key, value) = rest.split_once('=')?;
        let (value, after) = match value.strip_prefix('"') {
            Some(quoted) => {
                let end = quoted.find('"')?;
                (&quoted[..end], &quoted[end + 1..])
            }
            None => value.split_at(value.find(';').unwrap_or(value.len())),
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value.trim().replace("%22", "\""));
        }
        rest = after;
    }
    None
}

/// Les valeurs d'une demande.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    ctx: &'a Ctx,
    prefix: &'static str,
}

impl Ctx {
    pub fn input(&self) -> Input<'_> {
        Input { ctx: self, prefix: "" }
    }

    /// Les champs « Input.… » d'une fiche.
    pub fn input_of(&self, prefix: &'static str) -> Input<'_> {
        Input { ctx: self, prefix }
    }
}

impl<'a> Input<'a> {
    fn all(self, name: &str) -> impl Iterator<Item = &'a str> {
        let name = format!("{}{name}", self.prefix);
        let form = &self.ctx.form.fields;
        let route = self.ctx.route.get(&name);
        let from_form = form.first(&name).is_some();
        let form = form.iter().filter(move |_| from_form);
        let query = self.ctx.query.iter().filter(move |_| !from_form && route.is_none());
        let route = route.filter(|_| !from_form);
        form.chain(query)
            .filter(move |(n, _)| text::eq_ignore_case(n, &name))
            .map(|(_, value)| value)
            .chain(route)
    }

    /// La premiere valeur, telle quelle.
    pub fn raw(self, name: &str) -> Option<&'a str> {
        self.all(name).next()
    }

    /// Un texte ; `None` s'il est absent ou blanc.
    pub fn text(self, name: &str) -> Option<&'a str> {
        self.raw(name).filter(|v| !v.trim().is_empty())
    }

    pub fn string(self, name: &str) -> Option<String> {
        self.text(name).map(str::to_owned)
    }

    pub fn read<T>(self, name: &str, read: impl Fn(&str) -> Option<T>) -> Option<T> {
        self.text(name).and_then(|v| read(v.trim()))
    }

    /// Une case a cocher ; fausse quand elle manque.
    pub fn flag(self, name: &str) -> bool {
        self.optional_flag(name).unwrap_or(false)
    }

    pub fn optional_flag(self, name: &str) -> Option<bool> {
        self.read(name, |v| match v.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        })
    }

    pub fn int(self, name: &str) -> Option<i32> {
        self.read(name, |v| v.parse().ok())
    }

    pub fn long(self, name: &str) -> Option<i64> {
        self.read(name, |v| v.parse().ok())
    }

    /// Une date : 2026-12-25, ou 12/25/2026 comme la lit la culture du serveur C#.
    pub fn date(self, name: &str) -> Option<NaiveDate> {
        self.read(name, |v| {
            ["%Y-%m-%d", "%m/%d/%Y"]
                .iter()
                .find_map(|format| NaiveDate::parse_from_str(v, format).ok())
        })
    }

    /// Toutes les valeurs d'un champ repete.
    pub fn texts(self, name: &str) -> Vec<String> {
        self.all(name).filter(|v| !v.trim().is_empty()).map(str::to_owned).collect()
    }

    /// Le fichier d'un champ.
    pub fn file(self, name: &str) -> Option<&'a Upload> {
        self.ctx.form.files.iter().find(|f| text::eq_ignore_case(&f.field, name))
    }
}
