//! Porte de `ActionModel.cs`.

use std::fmt;

use radio_contracts::text::eq_ignore_case;
use radio_contracts::{ArgumentError, InsertPosition};
use roxmltree::{Document, Node, ParsingOptions};

use crate::playlist_model::{EntryTiming, PlayoutMode};

/// Une action de playout. La serialisation XML et la syntaxe texte sont dans [`ActionList`].
#[derive(Clone, Debug, PartialEq)]
pub enum PlayoutAction {
    /// Insere un element (par identifiant de mediatheque ou par chemin) ; Hard / Soft = heure nominale de l'evenement + `offset_seconds`.
    InsertMedia {
        media_item_id: Option<i64>,
        file_path: Option<String>,
        position: InsertPosition,
        timing: EntryTiming,
        offset_seconds: i32,
    },
    /// Insere `count` elements tires d'une source (categorie / dossier virtuel) selon les regles de rotation.
    InsertFromSource {
        category_id: Option<i32>,
        virtual_folder_id: Option<i32>,
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        offset_seconds: i32,
    },
    /// Insere une liste de log separee (ecran pub H15, H45…) : les lignes planifiees de la liste pour l'heure nominale de l'evenement. La premiere ligne porte `timing` /
    /// heure nominale + `offset_seconds` ; les suivantes s'enchainent.
    InsertList {
        list: String,
        position: InsertPosition,
        timing: EntryTiming,
        offset_seconds: i32,
    },
    /// Insere un element « extraits à venir » : les hooks des `count` prochains titres, montes a la volee par l'automation (ADR-0029).
    InsertHook {
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        offset_seconds: i32,
    },
    PlayNext,
    Fade {
        seconds: Option<f64>,
    },
    Stop {
        fade: bool,
    },
    SkipNext,
    /// Reprise a l'heure courante (apres un direct, un silence...).
    Resume,
    SetMode {
        mode: PlayoutMode,
    },
    /// Declenche une cellule du cartwall (page par nom ou identifiant, cellule 0..n). Cote studio seulement.
    TriggerCart {
        page: Option<String>,
        index: i32,
    },
    StopCarts {
        fade: bool,
    },
    /// Ecrit dans le journal / les incidents. `level` : Info | Warning | Error.
    Log {
        level: String,
        message: String,
    },
    /// Execute une liste d'actions nommee (profondeur limitee, boucles refusees).
    RunList {
        name: String,
    },
}

impl PlayoutAction {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::InsertMedia { .. } => "InsertMedia",
            Self::InsertFromSource { .. } => "InsertFromSource",
            Self::InsertList { .. } => "InsertList",
            Self::InsertHook { .. } => "InsertHook",
            Self::PlayNext => "PlayNext",
            Self::Fade { .. } => "Fade",
            Self::Stop { .. } => "Stop",
            Self::SkipNext => "SkipNext",
            Self::Resume => "Resume",
            Self::SetMode { .. } => "SetMode",
            Self::TriggerCart { .. } => "TriggerCart",
            Self::StopCarts { .. } => "StopCarts",
            Self::Log { .. } => "Log",
            Self::RunList { .. } => "RunList",
        }
    }

    /// Parametres ecrits, dans l'ordre ; un parametre absent ou un decalage nul ne s'ecrit pas.
    fn attributes(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        let mut attr = |name, value: Option<String>| out.extend(value.map(|v| (name, v)));
        let timed = |position: &InsertPosition, timing: &EntryTiming, offset: i32| {
            [
                ("position", Some(position.to_string())),
                ("timing", Some(timing.to_string())),
                ("offsetSeconds", (offset != 0).then(|| offset.to_string())),
            ]
        };
        match self {
            Self::InsertMedia {
                media_item_id,
                file_path,
                position,
                timing,
                offset_seconds,
            } => {
                attr("mediaItemId", media_item_id.map(|v| v.to_string()));
                attr("filePath", file_path.clone());
                timed(position, timing, *offset_seconds).into_iter().for_each(|(n, v)| attr(n, v));
            }
            Self::InsertFromSource {
                category_id,
                virtual_folder_id,
                count,
                position,
                timing,
                offset_seconds,
            } => {
                attr("categoryId", category_id.map(|v| v.to_string()));
                attr("virtualFolderId", virtual_folder_id.map(|v| v.to_string()));
                attr("count", Some(count.to_string()));
                timed(position, timing, *offset_seconds).into_iter().for_each(|(n, v)| attr(n, v));
            }
            Self::InsertList {
                list,
                position,
                timing,
                offset_seconds,
            } => {
                attr("list", Some(list.clone()));
                timed(position, timing, *offset_seconds).into_iter().for_each(|(n, v)| attr(n, v));
            }
            Self::InsertHook {
                count,
                position,
                timing,
                offset_seconds,
            } => {
                attr("count", Some(count.to_string()));
                timed(position, timing, *offset_seconds).into_iter().for_each(|(n, v)| attr(n, v));
            }
            Self::Fade { seconds } => attr("seconds", seconds.map(net_double)),
            Self::Stop { fade } | Self::StopCarts { fade } => attr("fade", Some(fade.to_string())),
            Self::SetMode { mode } => attr("mode", Some(mode.to_string())),
            Self::TriggerCart { page, index } => {
                attr("page", page.clone());
                attr("index", Some(index.to_string()));
            }
            Self::Log { level, message } => {
                attr("level", Some(level.clone()));
                attr("message", Some(message.clone()));
            }
            Self::RunList { name } => attr("name", Some(name.clone())),
            Self::PlayNext | Self::SkipNext | Self::Resume => {}
        }
        out
    }

    /// Une seule fabrique pour le XML et le texte ; `get` rend un parametre par son nom.
    fn build<'a>(kind: &str, get: &dyn Fn(&str) -> Option<&'a str>) -> Result<Self, ArgumentError> {
        let text = |n: &str| get(n).map(str::to_owned);
        let int = |n: &str| get(n).map(parse_i32).transpose();
        let int_or = |n: &str, alias: &str| int(n).and_then(|v| if v.is_some() { Ok(v) } else { int(alias) });
        let long = |n: &str| get(n).map(parse_i64).transpose();
        let flag = |n: &str, default| get(n).map_or(default, |v| eq_ignore_case(v, "true") || v == "1");
        let invalid = |n: &str, v: &str| ArgumentError(format!("{kind} : valeur {n}={v} invalide"));
        let position = || match get("position") {
            Some(v) => parse_enum(
                v,
                InsertPosition::ALL,
                InsertPosition::name,
                InsertPosition::value,
                InsertPosition::from_value,
            )
            .ok_or_else(|| invalid("position", v)),
            None => Ok(InsertPosition::Next),
        };
        let timing = || match get("timing") {
            Some(v) => parse_enum(v, EntryTiming::ALL, EntryTiming::name, EntryTiming::value, EntryTiming::from_value)
                .ok_or_else(|| invalid("timing", v)),
            None => Ok(EntryTiming::Normal),
        };
        let offset = || int_or("offsetSeconds", "offset").map(Option::unwrap_or_default);
        let refused = |why: &str| Err(ArgumentError(why.to_owned()));
        let required = |v: Option<String>, why: &str| v.ok_or_else(|| ArgumentError(why.to_owned()));
        Ok(match kind.to_lowercase().as_str() {
            "insertmedia" => {
                let media_item_id = match long("mediaItemId")? {
                    Some(id) => Some(id),
                    None => long("id")?,
                };
                let file_path = text("filePath").or_else(|| text("file"));
                let action = Self::InsertMedia {
                    media_item_id,
                    position: position()?,
                    timing: timing()?,
                    offset_seconds: offset()?,
                    file_path: file_path.clone(),
                };
                if media_item_id.is_none() && file_path.is_none_or(|p| p.is_empty()) {
                    return refused("InsertMedia : mediaItemId ou filePath obligatoire");
                }
                action
            }
            "insertfromsource" => {
                let category_id = int_or("categoryId", "category")?;
                let virtual_folder_id = int_or("virtualFolderId", "folder")?;
                let count = int("count")?.unwrap_or(1);
                let action = Self::InsertFromSource {
                    category_id,
                    virtual_folder_id,
                    count,
                    position: position()?,
                    timing: timing()?,
                    offset_seconds: offset()?,
                };
                if !(1..=50).contains(&count) {
                    return refused("InsertFromSource : count entre 1 et 50");
                }
                action
            }
            "insertlist" => Self::InsertList {
                list: required(
                    text("list").or_else(|| text("name")),
                    "InsertList : list obligatoire (code de la liste de log)",
                )?,
                position: position()?,
                timing: timing()?,
                offset_seconds: offset()?,
            },
            "inserthook" => {
                let count = int("count")?.unwrap_or(3);
                let action = Self::InsertHook {
                    count,
                    position: position()?,
                    timing: timing()?,
                    offset_seconds: offset()?,
                };
                if !(1..=10).contains(&count) {
                    return refused("InsertHook : count entre 1 et 10");
                }
                action
            }
            "playnext" => Self::PlayNext,
            "fade" => Self::Fade {
                seconds: get("seconds").map(parse_f64).transpose()?,
            },
            "stop" => Self::Stop { fade: flag("fade", true) },
            "skipnext" => Self::SkipNext,
            "resume" => Self::Resume,
            "setmode" => {
                let mode = required(text("mode"), "SetMode : mode obligatoire")?;
                let parsed = parse_enum(
                    &mode,
                    PlayoutMode::ALL,
                    PlayoutMode::name,
                    PlayoutMode::value,
                    PlayoutMode::from_value,
                );
                Self::SetMode {
                    mode: parsed.ok_or_else(|| ArgumentError(format!("SetMode : mode {mode} inconnu")))?,
                }
            }
            "triggercart" => Self::TriggerCart {
                page: text("page"),
                index: int("index")?.ok_or_else(|| ArgumentError("TriggerCart : index obligatoire".to_owned()))?,
            },
            "stopcarts" => Self::StopCarts { fade: flag("fade", true) },
            "log" => Self::Log {
                level: text("level").unwrap_or_else(|| "Info".to_owned()),
                message: text("message").unwrap_or_default(),
            },
            "runlist" => Self::RunList {
                name: required(text("name"), "RunList : name obligatoire")?,
            },
            _ => return Err(ArgumentError(format!("Action inconnue : {kind}"))),
        })
    }

    fn from_element(element: Node) -> Result<Self, ArgumentError> {
        Self::build(element.tag_name().name(), &|name| element.attribute(name))
    }
}

/// Liste ordonnee d'actions. Format XML versionne :
/// `<ActionList version="1" name="..."><InsertMedia mediaItemId="12" position="Next" timing="Hard" offsetSeconds="0"/><PlayNext/>...</ActionList>`.
/// Syntaxe texte equivalente (CLI, REST) : `InsertMedia id=12 position=Next timing=Hard; PlayNext; SetMode mode=Auto`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActionList {
    pub name: Option<String>,
    pub actions: Vec<PlayoutAction>,
}

impl ActionList {
    pub const VERSION: i32 = 1;

    pub fn new(name: Option<&str>, actions: Vec<PlayoutAction>) -> Self {
        ActionList {
            name: name.map(str::to_owned),
            actions,
        }
    }

    // ------------------------------------------------------------------
    // XML
    // ------------------------------------------------------------------

    /// Refuse seulement un caractere interdit en XML (caractere de controle dans un texte).
    pub fn to_xml(&self) -> Result<String, ArgumentError> {
        let line = if cfg!(windows) { "\r\n" } else { "\n" };
        let mut out = format!("<ActionList version=\"{}\"", Self::VERSION);
        if let Some(name) = self.name.as_ref().filter(|n| !n.is_empty()) {
            write_attribute(&mut out, "name", name)?;
        }
        if self.actions.is_empty() {
            out.push_str(" />");
            return Ok(out);
        }
        out.push('>');
        for action in &self.actions {
            out.push_str(line);
            out.push_str("  <");
            out.push_str(action.kind());
            for (name, value) in action.attributes() {
                write_attribute(&mut out, name, &value)?;
            }
            out.push_str(" />");
        }
        out.push_str(line);
        out.push_str("</ActionList>");
        Ok(out)
    }

    pub fn from_xml(xml: &str) -> Result<Self, ArgumentError> {
        let options = ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        };
        let document = Document::parse_with_options(xml, options).map_err(|e| match e {
            // Un champ vide : le texte de .NET, que l'exploitant lit.
            roxmltree::Error::NoRootNode => ArgumentError("Root element is missing.".to_owned()),
            e => ArgumentError(e.to_string()),
        })?;
        let root = document.root_element();
        let tag = root.tag_name().name();
        if tag != "ActionList" {
            return Err(ArgumentError(format!("Racine attendue : ActionList, trouvé : {tag}")));
        }
        let version = root.attribute("version").map_or(Ok(1), parse_i32)?;
        if version > Self::VERSION {
            return Err(ArgumentError(format!(
                "Version de liste d'actions {version} non prise en charge (max {})",
                Self::VERSION
            )));
        }
        let actions = root.children().filter(Node::is_element).map(PlayoutAction::from_element);
        Ok(ActionList {
            name: root.attribute("name").map(str::to_owned),
            actions: actions.collect::<Result<_, _>>()?,
        })
    }

    // ------------------------------------------------------------------
    // Syntaxe texte : `Kind cle=valeur cle2="valeur avec espaces"; Kind2 ...`
    // ------------------------------------------------------------------

    pub fn parse_text(text: &str, name: Option<&str>) -> Result<Self, ArgumentError> {
        let mut list = ActionList::new(name, Vec::new());
        for statement in split_statements(text) {
            let statement = statement.trim();
            if statement.is_empty() {
                continue;
            }
            let tokens = tokenize(statement)?;
            let (kind, parameters) = tokens.split_first().expect("au moins un mot");
            let mut attributes = Vec::with_capacity(parameters.len());
            for token in parameters {
                match token.split_once('=') {
                    Some((name, value)) if !name.is_empty() => attributes.push((name, value)),
                    _ => {
                        return Err(ArgumentError(format!(
                            "{kind} : paramètre « {token} » attendu sous la forme cle=valeur"
                        )));
                    }
                }
            }
            // Un parametre repete : le dernier gagne.
            let get = |name: &str| attributes.iter().rev().find(|(n, _)| eq_ignore_case(n, name)).map(|(_, v)| *v);
            list.actions.push(PlayoutAction::build(kind, &get)?);
        }
        Ok(list)
    }

    pub fn to_text(&self) -> String {
        let statement = |action: &PlayoutAction| {
            let mut out = action.kind().to_owned();
            for (name, value) in action.attributes() {
                let quote = if value.contains(' ') { "\"" } else { "" };
                out.push_str(&format!(" {name}={quote}{value}{quote}"));
            }
            out
        };
        self.actions.iter().map(statement).collect::<Vec<_>>().join("; ")
    }
}

impl fmt::Display for ActionList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} : {} action(s)",
            self.name.as_deref().unwrap_or("(sans nom)"),
            self.actions.len()
        )
    }
}

fn split_statements(text: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    text.split(move |c| {
        quoted ^= c == '"';
        !quoted && matches!(c, ';' | '\n')
    })
}

fn tokenize(statement: &str) -> Result<Vec<String>, ArgumentError> {
    let mut quoted = false;
    let tokens: Vec<String> = statement
        .split(|c: char| {
            quoted ^= c == '"';
            !quoted && c.is_whitespace()
        })
        .map(|token| token.replace('"', ""))
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        Err(ArgumentError("Action vide".to_owned()))
    } else {
        Ok(tokens)
    }
}

/// Attribut echappe comme l'ecrit .NET.
fn write_attribute(out: &mut String, name: &str, value: &str) -> Result<(), ArgumentError> {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            '\0'..='\x1F' | '\u{FFFE}' | '\u{FFFF}' => {
                let shown = if c == '\0' { '.' } else { c }; // le C# ecrit un point pour le caractere nul
                return Err(ArgumentError(format!(
                    "'{shown}', hexadecimal value 0x{:02X}, is an invalid character.",
                    u32::from(c)
                )));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(())
}

// ------------------------------------------------------------------
// Nombres et enumerations lus comme .NET (culture invariante)
// ------------------------------------------------------------------

fn is_net_space(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r')
}

fn bad_number(text: &str) -> ArgumentError {
    ArgumentError(format!("The input string '{text}' was not in a correct format."))
}

fn parse_integer<T: std::str::FromStr<Err = std::num::ParseIntError>>(text: &str, type_name: &str) -> Result<T, ArgumentError> {
    use std::num::IntErrorKind::{NegOverflow, PosOverflow};
    text.trim_matches(is_net_space)
        .parse()
        .map_err(|e: std::num::ParseIntError| match e.kind() {
            PosOverflow | NegOverflow => ArgumentError(format!("Value was either too large or too small for an {type_name}.")),
            _ => bad_number(text),
        })
}

/// `int.Parse(text, CultureInfo.InvariantCulture)`.
pub(super) fn parse_i32(text: &str) -> Result<i32, ArgumentError> {
    parse_integer(text, "Int32")
}

fn parse_i64(text: &str) -> Result<i64, ArgumentError> {
    parse_integer(text, "Int64")
}

/// `double.Parse(text, CultureInfo.InvariantCulture)` : point decimal, virgules de milliers ignorees dans la partie entiere.
fn parse_f64(text: &str) -> Result<f64, ArgumentError> {
    let t = text.trim_matches(is_net_space);
    let (sign, unsigned) = match t.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, t.strip_prefix('+').unwrap_or(t)),
    };
    if unsigned.eq_ignore_ascii_case("infinity") {
        return Ok(sign * f64::INFINITY);
    }
    if unsigned.eq_ignore_ascii_case("nan") {
        return Ok(f64::NAN);
    }
    let point = unsigned.find('.').unwrap_or(unsigned.len());
    let (whole, rest) = unsigned.split_at(point);
    let whole = if whole.starts_with(|c: char| c.is_ascii_digit()) {
        whole.replace(',', "")
    } else {
        whole.to_owned()
    };
    let number = whole + rest;
    match number.parse::<f64>() {
        Ok(value) if number.starts_with(|c: char| c.is_ascii_digit() || c == '.') => Ok(sign * value),
        _ => Err(bad_number(text)),
    }
}

/// `double.ToString(CultureInfo.InvariantCulture)`.
fn net_double(value: f64) -> String {
    match value {
        v if v.is_nan() => "NaN".to_owned(),
        v if v.is_infinite() => if v > 0.0 { "Infinity" } else { "-Infinity" }.to_owned(),
        v => {
            // Meme regle que le JSON du contrat, sauf l'exposant : au-dela de 15 chiffres.
            let scientific = format!("{v:E}");
            let (mantissa, exponent) = scientific.split_once('E').expect("notation scientifique");
            let exponent: i32 = exponent.parse().expect("exposant");
            if v != 0.0 && !(-5..15).contains(&exponent) {
                format!("{mantissa}E{}{:02}", if exponent < 0 { '-' } else { '+' }, exponent.abs())
            } else {
                v.to_string()
            }
        }
    }
}

/// `Enum.TryParse` sans tenir compte de la casse : un nombre, un nom, ou plusieurs noms separes par des virgules (valeurs combinees).
fn parse_enum<T: Copy>(
    text: &str,
    all: &[T],
    name: fn(T) -> Option<&'static str>,
    value: fn(T) -> i32,
    from_value: fn(i32) -> T,
) -> Option<T> {
    let text = text.trim();
    if let Ok(number) = text.parse() {
        return Some(from_value(number));
    }
    let mut combined = 0;
    for part in text.split(',') {
        let part = part.trim();
        combined |= value(*all.iter().find(|v| name(**v).is_some_and(|n| n.eq_ignore_ascii_case(part)))?);
    }
    Some(from_value(combined))
}
