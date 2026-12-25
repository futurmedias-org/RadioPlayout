//! Une page HTML telle qu'un navigateur la lit : espaces sans effet retires, entites decodees, attributs ranges, valeurs au hasard et dates du moment masquees.

use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveDateTime, Utc};
use radio_server_core::grid_time::find_time_zone;
use regex::{Captures, Regex};
use ring::digest::{SHA256, digest};

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Open(String, Vec<(String, String)>),
    Close(String),
    Text(String),
}

const INLINE: [&str; 17] = [
    "a", "b", "strong", "em", "span", "code", "small", "time", "svg", "rect", "path", "input", "button", "label", "img", "i", "abbr",
];

/// Une page ordinaire : ni script, ni style en ligne.
pub fn parse(html: &str) -> Vec<Node> {
    let mut nodes = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        if at > 0 {
            nodes.push(Node::Text(decode(&rest[..at])));
        }
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.split_once("-->").unwrap().1;
            continue;
        }
        let (tag, after) = split_tag(rest);
        rest = after;
        if tag.starts_with('!') {
            nodes.push(Node::Open(tag.to_ascii_lowercase(), Vec::new()));
        } else if let Some(name) = tag.strip_prefix('/') {
            nodes.push(Node::Close(name.trim().to_ascii_lowercase()));
        } else {
            nodes.push(open(tag));
        }
    }
    if !rest.is_empty() {
        nodes.push(Node::Text(decode(rest)));
    }
    nodes
}

/// « <a href="x>y"> » : la fin d'une balise ne se cherche pas dans un attribut.
fn split_tag(text: &str) -> (&str, &str) {
    let mut quoted = false;
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '>' if !quoted => return (&text[1..i], &text[i + 1..]),
            _ => {}
        }
    }
    panic!("balise sans fin : {}", &text[..text.len().min(80)]);
}

fn open(tag: &str) -> Node {
    static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"([^\s=/"]+)(?:="([^"]*)")?"#).unwrap());
    let tag = tag.trim_end_matches('/');
    let (name, rest) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
    let mut attributes: Vec<_> = ATTRIBUTE
        .captures_iter(rest)
        .map(|c| (c[1].to_owned(), decode(c.get(2).map_or("", |v| v.as_str()))))
        .collect();
    attributes.sort();
    Node::Open(name.to_ascii_lowercase(), attributes)
}

pub fn decode(text: &str) -> String {
    static ENTITY: LazyLock<Regex> = LazyLock::new(|| Regex::new("&(#x?[0-9A-Fa-f]+|[a-z]+);").unwrap());
    let decoded = ENTITY.replace_all(text, |c: &Captures| match &c[1] {
        "amp" => "&".into(),
        "lt" => "<".into(),
        "gt" => ">".into(),
        "quot" => "\"".into(),
        "nbsp" => "\u{a0}".into(),
        code => {
            let number = code.strip_prefix('#').unwrap_or_else(|| panic!("entite inconnue : {code}"));
            let value = match number.strip_prefix('x') {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            char::from_u32(value.unwrap()).unwrap().to_string()
        }
    });
    decoded.into_owned()
}

/// Une ligne par bloc. Un espace a cote d'un bloc, ou apres un autre espace, ne se voit pas.
pub fn lines(nodes: &[Node]) -> Vec<String> {
    let mut lines = vec![String::new()];
    // Au bord d'un bloc : l'espace qui suit ne se voit pas.
    let mut edge = true;
    let mut space = false;
    let mut after_space = false;
    let mut i = 0;
    while i < nodes.len() {
        let node = &nodes[i];
        let block = match node {
            Node::Open(name, _) | Node::Close(name) => !INLINE.contains(&name.as_str()),
            Node::Text(_) => false,
        };
        if block {
            (edge, space, after_space) = (true, false, false);
        }
        match node {
            Node::Text(text) => {
                for c in text.chars() {
                    if matches!(c, ' ' | '\n' | '\r' | '\t') {
                        space = true;
                        continue;
                    }
                    if space && !edge && !after_space {
                        lines.last_mut().unwrap().push(' ');
                    }
                    (space, edge, after_space) = (false, false, false);
                    lines.last_mut().unwrap().push(c);
                }
            }
            Node::Open(name, attributes) => {
                // Un champ cache ne prend aucune place.
                let hidden = name == "input" && attributes.iter().any(|(n, v)| n == "type" && v == "hidden");
                if !block && !hidden {
                    if space && !edge && !after_space {
                        lines.last_mut().unwrap().push(' ');
                        after_space = true;
                    }
                    space = false;
                }
                if block && !lines.last().unwrap().is_empty() {
                    lines.push(String::new());
                }
                let line = lines.last_mut().unwrap();
                if name == "svg" {
                    let end = i + nodes[i..].iter().position(|n| *n == Node::Close("svg".into())).unwrap();
                    *line += &drawing(attributes, &nodes[i..end]);
                    i = end + 1;
                    (edge, after_space) = (false, false);
                    continue;
                }
                *line += &tag(name, attributes);
                if !block && !hidden && matches!(name.as_str(), "input" | "img") {
                    (edge, after_space) = (false, false);
                }
            }
            Node::Close(name) => {
                let line = lines.last_mut().unwrap();
                *line += &format!("</{name}>");
                if block {
                    lines.push(String::new());
                }
            }
        }
        i += 1;
    }
    lines.retain(|l| !l.is_empty());
    lines
}

fn tag(name: &str, attributes: &[(String, String)]) -> String {
    let mut out = format!("<{name}");
    for (attribute, value) in attributes {
        let value = match (name, attribute.as_str()) {
            // L'ordre et les doubles espaces d'une liste de classes n'ont pas d'effet.
            (_, "class") => value.split_whitespace().collect::<Vec<_>>().join(" "),
            ("input", "value") if attributes.iter().any(|(n, v)| n == "name" && v == "__af") => "<jeton>".into(),
            _ => value.clone(),
        };
        // Razor ecrit un attribut vide la ou le portage l'omet.
        if value.is_empty() && matches!(attribute.as_str(), "class" | "value" | "placeholder") {
            continue;
        }
        out += &format!(" {attribute}=\"{}\"", value.replace('"', "&quot;"));
    }
    out + ">"
}

/// Une icone par son empreinte ; un QR code, au hasard, par sa seule forme.
fn drawing(attributes: &[(String, String)], content: &[Node]) -> String {
    let is_qr = attributes.iter().any(|(n, v)| n == "class" && v == "qr");
    let of = |name: &str| attributes.iter().find(|(n, _)| n == name).map_or("", |(_, v)| v);
    if is_qr {
        return format!("[qr {} {}]", of("width"), of("aria-label"));
    }
    let hash = digest(&SHA256, format!("{content:?}").as_bytes());
    let hash: String = hash.as_ref()[..4].iter().map(|b| format!("{b:02x}")).collect();
    format!("[icone {} {hash}]", of("width"))
}

pub fn text(html: &str) -> String {
    let nodes = parse(html);
    let texts = nodes.iter().filter_map(|n| match n {
        Node::Text(text) => Some(text.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Ce qui change d'un essai a l'autre : dates du moment, cle d'un telephone, codes de secours.
pub fn mask(text: &str) -> String {
    static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d\d/\d\d/\d{4} \d\d:\d\d(:\d\d)?").unwrap());
    static SHORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d\d/\d\d \d\d:\d\d:\d\d").unwrap());
    static DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{4}-\d\d-\d\d\b").unwrap());
    static UNIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"suivi=\d{10}").unwrap());
    static READ_AT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(Lu à <span class="mono">)\d\d:\d\d:\d\d"#).unwrap());
    static UPTIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d+ min \d\d s\b").unwrap());
    static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:[A-Z2-7]{4} ){7}[A-Z2-7]{4}\b|\b[A-Z2-7]{32}\b").unwrap());
    static RECOVERY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[0-9A-Z]{4}(?:-[0-9A-Z]{4}){3}\b").unwrap());
    static TICKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"ticket=[\w-]{20,}").unwrap());
    static FREE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(<dt>Libre</dt>\s*<dd>|<dd>|small">)[\d,]+ [KMGT]io"#).unwrap());
    static AUDIO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(Horloge audio</span><span><span class="pill pill-ok">OK</span></span><span class="msg">)\d+"#).unwrap()
    });
    static SILENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(silence (?:à l'antenne )?depuis )\d\d:\d\d(:\d\d UTC)?").unwrap());
    static LOGGED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\d,]+ (?:o|Kio), 1 fichier\(s\)").unwrap());
    static LEVEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"prennent le son du bus tel quel|« traité » prennent le son du bus, réduit de [\d,]+ dB").unwrap());
    static STS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{8}-\d{6}-").unwrap());
    static MODIFIED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"last-modified: [^\n]+").unwrap());
    static PORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"127\.0\.0\.1(:|%3A)\d{4,5}").unwrap());
    static ELAPSED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(\ben |muted">)\d+ ms\b"#).unwrap());
    static HOUR_FILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r">\d\d\.mp3<").unwrap());
    static BUILD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(admin\.css\?v=)[0-9a-f]{12}|(contrat <span class="mono">)[\d.]+"#).unwrap());
    static WEEKDAY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:lundi|mardi|mercredi|jeudi|vendredi|samedi|dimanche) \d\d/\d\d\b").unwrap());
    let now = Utc::now().naive_utc();
    let near = |at: NaiveDateTime, minutes: i64| (at - now).num_minutes().abs() <= minutes;
    let text = STAMP.replace_all(text, |c: &Captures| {
        let format = if c.get(1).is_some() {
            "%d/%m/%Y %H:%M:%S"
        } else {
            "%d/%m/%Y %H:%M"
        };
        match NaiveDateTime::parse_from_str(&c[0], format) {
            Ok(at) if near(at, 180) => "<à l'instant>".to_owned(),
            _ => c[0].to_owned(),
        }
    });
    let text = SHORT.replace_all(&text, |c: &Captures| {
        let at = NaiveDateTime::parse_from_str(&format!("{}/{}", now.year(), &c[0]), "%Y/%d/%m %H:%M:%S");
        if at.is_ok_and(|at| near(at, 13 * 60)) {
            "<à l'instant>".to_owned()
        } else {
            c[0].to_owned()
        }
    });
    let text = DAY.replace_all(&text, |c: &Captures| match NaiveDate::parse_from_str(&c[0], "%Y-%m-%d") {
        Ok(day) if (day - now.date()).num_days().abs() <= 45 => format!("<jour{:+}>", (day - now.date()).num_days()),
        _ => c[0].to_owned(),
    });
    let text = UNIX.replace_all(&text, "suivi=<maintenant>");
    let text = READ_AT.replace_all(&text, "$1<heure>");
    let text = UPTIME.replace_all(&text, "<durée>");
    let text = TICKET.replace_all(&text, "ticket=<ticket>");
    let text = AUDIO.replace_all(&text, "$1<trames>");
    let text = SILENCE.replace_all(&text, "$1<durée>");
    let text = LOGGED.replace_all(&text, "<taille>, 1 fichier(s)");
    let text = LEVEL.replace_all(&text, "<niveau appliqué, suivi à part>");
    let text = STS.replace_all(&text, "<instant>-");
    let text = MODIFIED.replace_all(&text, "last-modified: <date>");
    let text = PORT.replace_all(&text, "127.0.0.1$1<port>");
    let text = ELAPSED.replace_all(&text, "${1}<n> ms");
    let text = HOUR_FILE.replace_all(&text, "><heure>.mp3<");
    // Suivis par `admin_assets` et par les contrats.
    let text = BUILD.replace_all(&text, "$1$2<version>");
    let text = FREE.replace_all(&text, "$1<espace libre>");
    let text = WEEKDAY.replace_all(&text, |c: &Captures| {
        let today = radio_contracts::DateTime::from(now.and_utc())
            .in_zone(find_time_zone(Some("Europe/Paris")))
            .naive()
            .date();
        let day = (0..14).find(|n| c[0].ends_with(&(today + Days::new(*n)).format(" %d/%m").to_string()));
        day.map_or_else(|| c[0].to_owned(), |n| format!("<jour{n:+}>"))
    });
    let text = KEY.replace_all(&text, "<clé>");
    RECOVERY.replace_all(&text, "<code de secours>").into_owned()
}

/// Ecart arrondi d'une date de cookie.
pub fn expiry(date: &str) -> String {
    let at = DateTime::parse_from_str(&date.replace("GMT", "+0000"), "%a, %d %b %Y %H:%M:%S %z").unwrap_or_else(|e| panic!("{e} : {date}"));
    let minutes = (at.with_timezone(&Utc) - Utc::now()).num_seconds() as f64 / 60.0;
    match minutes {
        _ if at.timestamp() == 0 => "1970".into(),
        m if m.abs() > 600.0 * 1440.0 => at.format("%Y-%m-%d %H:%M").to_string(),
        // A cinq minutes pres : une base de reference et un essai charge ne vont pas a la meme allure.
        m => format!("{:+} min", (m / 5.0).ceil() as i64 * 5),
    }
}

/// Un formulaire de la page : ou il va, ce qu'il envoie.
#[derive(Debug, Default)]
pub struct Form {
    pub method: String,
    pub action: String,
    pub multipart: bool,
    pub fields: Vec<(String, String)>,
}

/// Le formulaire dont le `nth`-ieme bouton d'envoi porte ce texte, tel qu'un navigateur l'enverrait.
pub fn form_of(html: &str, page: &str, button: &str, nth: usize) -> Form {
    let nodes = parse(html);
    let mut found = 0;
    let mut start = None;
    for (i, node) in nodes.iter().enumerate() {
        match node {
            Node::Open(name, _) if name == "form" => start = Some(i),
            Node::Close(name) if name == "form" => start = None,
            Node::Open(name, attributes) if name == "button" => {
                let end = i + nodes[i..].iter().position(|n| *n == Node::Close("button".into())).unwrap();
                let label: String = nodes[i..end]
                    .iter()
                    .filter_map(|n| if let Node::Text(t) = n { Some(t.as_str()) } else { None })
                    .collect();
                let said = attributes
                    .iter()
                    .any(|(n, v)| matches!(n.as_str(), "aria-label" | "title") && v == button);
                if label.trim() != button && !said {
                    continue;
                }
                found += 1;
                if found == nth {
                    let start = start.expect("bouton hors d'un formulaire");
                    return read_form(&nodes[start..], page, attributes);
                }
            }
            _ => {}
        }
    }
    panic!("bouton « {button} » n° {nth} absent de {page} :\n{}", text(html));
}

fn read_form(nodes: &[Node], page: &str, button: &[(String, String)]) -> Form {
    let of = |attributes: &[(String, String)], name: &str| attributes.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
    let Node::Open(_, form) = &nodes[0] else { unreachable!() };
    let action = of(button, "formaction").or_else(|| of(form, "action")).filter(|a| !a.is_empty());
    let mut out = Form {
        method: of(form, "method").unwrap_or("get".into()).to_ascii_uppercase(),
        action: action.unwrap_or_else(|| page.to_owned()),
        multipart: of(form, "enctype").is_some_and(|e| e == "multipart/form-data"),
        fields: Vec::new(),
    };
    let mut select: Option<(String, Option<String>, Option<String>)> = None;
    for node in &nodes[1..] {
        match node {
            Node::Close(name) if name == "form" => break,
            Node::Open(name, a) if name == "input" => {
                let (Some(field), None) = (of(a, "name"), of(a, "disabled")) else {
                    continue;
                };
                match of(a, "type").as_deref() {
                    Some("checkbox" | "radio") if of(a, "checked").is_none() => {}
                    Some("file") => {}
                    _ => out.fields.push((field, of(a, "value").unwrap_or_default())),
                }
            }
            Node::Open(name, a) if name == "select" => select = Some((of(a, "name").unwrap_or_default(), None, None)),
            Node::Open(name, a) if name == "option" => {
                if let Some((_, first, chosen)) = &mut select {
                    let value = of(a, "value").expect("option sans valeur");
                    first.get_or_insert(value.clone());
                    if of(a, "selected").is_some() {
                        *chosen = Some(value);
                    }
                }
            }
            Node::Close(name) if name == "select" => {
                let (name, first, chosen) = select.take().unwrap();
                out.fields.extend(chosen.or(first).map(|v| (name, v)));
            }
            Node::Open(name, _) if name == "textarea" => panic!("zone de texte non lue"),
            _ => {}
        }
    }
    if let Some(name) = of(button, "name") {
        out.fields.push((name, of(button, "value").unwrap_or_default()));
    }
    out
}

pub fn escape(text: &str) -> String {
    percent_encoding::utf8_percent_encode(text, percent_encoding::NON_ALPHANUMERIC).to_string()
}
