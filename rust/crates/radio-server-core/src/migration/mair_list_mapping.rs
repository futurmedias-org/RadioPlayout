//! Porte de `Migration/MairListMapping.cs`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::Path;
use std::sync::LazyLock;

use indexmap::IndexMap;
use radio_contracts::text::{cmp_ordinal, eq_ignore_case, is_blank, len, upper};
use radio_contracts::{ItemKind, json};
use radio_server_data::normalize_search_text;
use regex::Regex;
use serde_json::{Map, Value};

use super::mair_list_model::padded;
use super::{MairListSnapshot, MlFolder, MlStorage, MlSubplaylist, parse_long, parse_xml, slug};
use crate::error::{CoreError, Result};
use crate::support::read_text;

/// Regle par nom : un dossier ou un stockage dont le nom contient l'un des motifs (separes par « | », compares sans accents ni casse) recoit la famille
/// `kind`.
#[derive(Debug, Clone, PartialEq)]
pub struct MairListNameRule {
    pub pattern: String,
    pub kind: ItemKind,
}

impl MairListNameRule {
    pub fn new(pattern: &str, kind: ItemKind) -> Self {
        MairListNameRule {
            pattern: pattern.to_owned(),
            kind,
        }
    }

    pub fn matches(&self, name: &str) -> bool {
        let name = normalize(name);
        self.pattern.split('|').map(normalize).any(|m| !m.is_empty() && name.contains(&m))
    }
}

/// Liste d'ecran imposee pour une sous-playlist mAirList : code de la liste et minute d'insertion (`None` = deduits du nom).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MairListScreen {
    pub code: Option<String>,
    pub minute: Option<i32>,
}

/// Famille retenue pour un dossier mAirList, et pourquoi (rapport de simulation, --print-mapping).
#[derive(Debug, Clone, PartialEq)]
pub struct MairListFolderDecision {
    pub folder: MlFolder,
    pub kind: ItemKind,
    pub reason: String,
    pub explicit: bool,
}

/// Valeurs par identifiant ou par nom, sans tenir compte de la casse.
#[derive(Debug, Clone, PartialEq)]
pub struct NameMap<V>(IndexMap<String, (String, V)>);

impl<V> Default for NameMap<V> {
    fn default() -> Self {
        NameMap(IndexMap::new())
    }
}

impl<V> NameMap<V> {
    /// Faux si le nom y est deja : rien n'est change.
    pub fn insert(&mut self, name: &str, value: V) -> bool {
        let entry = self.0.entry(upper(name.trim()));
        let is_new = matches!(entry, indexmap::map::Entry::Vacant(_));
        entry.or_insert_with(|| (name.trim().to_owned(), value));
        is_new
    }

    pub fn get(&self, name: &str) -> Option<&V> {
        self.0.get(&upper(name.trim())).map(|(_, value)| value)
    }

    /// L'identifiant d'abord, puis le nom.
    fn of(&self, idx: i64, name: &str) -> Option<&V> {
        self.get(&idx.to_string()).or_else(|| self.get(name))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.0.values().map(|(name, value)| (name.as_str(), value))
    }
}

/// Correspondance entre une base mAirList et le schema Radio (ADR-0032, complement du 2026-10-30) : familles des dossiers et des stockages, dossiers de
/// rotation prioritaires, listes d'ecran. Tout ce qui n'est pas impose ici est deduit par des regles sur les noms (dossiers « Musique », « Habillage »,
/// « Pub »…, sous-playlists « Écran H15 »…). Se lit depuis un fichier JSON (commentaires admis) : `migrate-mairlist … --mapping correspondance.json` ;
/// `--print-mapping` ecrit la correspondance deduite d'une base, a relire et corriger.
#[derive(Debug, Clone, PartialEq)]
pub struct MairListMapping {
    /// Familles imposees par dossier : cle = identifiant mAirList (folders.idx) ou nom du dossier ; vaut pour ses sous-dossiers.
    pub folders: NameMap<ItemKind>,
    /// Famille par defaut des racines de scan : cle = identifiant (storages.idx) ou nom du stockage mAirList.
    pub storages: NameMap<ItemKind>,
    /// Regles supplementaires sur le nom des dossiers racines (et des stockages), essayees avant les regles integrees.
    pub root_rules: Vec<MairListNameRule>,
    /// Regles supplementaires sur le nom des sous-dossiers (affinent la famille heritee), essayees avant les regles integrees.
    pub subfolder_rules: Vec<MairListNameRule>,
    /// Faux : seules les regles et familles de ce fichier s'appliquent (un dossier sans correspondance devient « Other »).
    pub built_in_rules: bool,
    /// Dossiers de rotation (identifiant ou nom), du plus prioritaire au moins prioritaire : categorie principale d'un element range dans plusieurs
    /// dossiers. Vide : les dossiers tires par les modeles musicaux et les modeles d'heure, dans leur ordre d'apparition.
    pub rotation_folders: Vec<String>,
    /// Prefixe du code des listes d'ecran dont la minute se lit dans le nom de la sous-playlist (« H15 » → ECRAN15).
    pub screen_code_prefix: String,
    /// Listes d'ecran imposees : cle = identifiant (subplaylists.idx) ou nom de la sous-playlist.
    pub screens: NameMap<MairListScreen>,
}

impl Default for MairListMapping {
    fn default() -> Self {
        MairListMapping {
            folders: NameMap::default(),
            storages: NameMap::default(),
            root_rules: Vec::new(),
            subfolder_rules: Vec::new(),
            built_in_rules: true,
            rotation_folders: Vec::new(),
            screen_code_prefix: Self::DEFAULT_SCREEN_CODE_PREFIX.to_owned(),
            screens: NameMap::default(),
        }
    }
}

/// Regles integrees sur le nom des dossiers racines et des stockages, dans l'ordre (la premiere qui correspond l'emporte).
pub static BUILT_IN_ROOT_RULES: LazyLock<Vec<MairListNameRule>> = LazyLock::new(|| {
    vec![
        MairListNameRule::new("musique|music|titres|chansons|songs", ItemKind::Music),
        MairListNameRule::new("habillage|jingle|jing|imaging|identite", ItemKind::Jingle),
        MairListNameRule::new("pub|publicite|advert|spots|annonceurs|commercial", ItemKind::Ad),
        MairListNameRule::new("voice|voix", ItemKind::Voicetrack),
        MairListNameRule::new("info|news|journal|flash", ItemKind::News),
        MairListNameRule::new("tapis|bed", ItemKind::Bed),
        MairListNameRule::new("flux|stream|relais", ItemKind::Stream),
        MairListNameRule::new("script|commande|command", ItemKind::Command),
    ]
});

/// Regles integrees sur le nom des sous-dossiers : elles affinent la famille heritee de la racine.
pub static BUILT_IN_SUBFOLDER_RULES: LazyLock<Vec<MairListNameRule>> = LazyLock::new(|| {
    vec![
        MairListNameRule::new("sweeper", ItemKind::Sweeper),
        MairListNameRule::new("top horaire|station id|stationid|identifiant", ItemKind::Id),
    ]
});

/// Dossiers « corbeille » : jamais retenus comme categorie principale s'il y a mieux.
pub const TRASH_MARKERS: [&str; 3] = ["corbeille", "trash", "poubelle"];

static HOUR_MINUTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[^A-Za-z0-9])(?:\d{1,2})?H\s*(\d{1,2})(?:[^0-9]|$)").expect("motif"));
static COLON_MINUTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":(\d{2})(?:[^0-9]|$)").expect("motif"));

/// Nom compare : sans accents, minuscules, lettres et chiffres separes par une espace.
fn normalize(name: &str) -> String {
    let text = normalize_search_text(&[Some(name)]);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl MairListMapping {
    /// Prefixe par defaut du code des listes d'ecran : « Écran pub H15 » → ECRAN15.
    pub const DEFAULT_SCREEN_CODE_PREFIX: &str = "ECRAN";

    pub fn effective_root_rules(&self) -> impl Iterator<Item = &MairListNameRule> {
        let built_in = if self.built_in_rules { BUILT_IN_ROOT_RULES.as_slice() } else { &[] };
        self.root_rules.iter().chain(built_in)
    }

    pub fn effective_subfolder_rules(&self) -> impl Iterator<Item = &MairListNameRule> {
        let built_in = if self.built_in_rules {
            BUILT_IN_SUBFOLDER_RULES.as_slice()
        } else {
            &[]
        };
        self.subfolder_rules.iter().chain(built_in)
    }

    // ------------------------------------------------------------------ lecture

    /// Lit un fichier de correspondance (JSON, commentaires admis) ; erreurs lisibles ([`CoreError::Argument`]).
    pub fn load(path: &str) -> Result<Self> {
        if !Path::new(path).is_file() {
            return Err(CoreError::argument(format!("Fichier de correspondance introuvable : {path}")));
        }
        Self::parse(&read_text(Path::new(path))?, Some(path))
    }

    /// `origin` : le nom du fichier, pour le message d'erreur.
    pub fn parse(text: &str, origin: Option<&str>) -> Result<Self> {
        let value: Value = serde_json::from_str(&plain_json(text)).map_err(|e| unreadable(origin, &e.to_string()))?;
        let mapping = match value {
            Value::Null => MairListMapping::default(),
            Value::Object(fields) => Self::from_fields(fields, origin)?,
            _ => return Err(unreadable(origin, "un objet est attendu")),
        };
        mapping.validate()?;
        Ok(mapping)
    }

    fn from_fields(fields: Map<String, Value>, origin: Option<&str>) -> Result<Self> {
        let mut mapping = MairListMapping::default();
        for (name, value) in fields {
            let bad = |what: String| unreadable(origin, &what);
            match name.to_lowercase().as_str() {
                "folders" => mapping.folders = names("folders", value, origin, |v| kind(&v))?,
                "storages" => mapping.storages = names("storages", value, origin, |v| kind(&v))?,
                "screens" => mapping.screens = names("screens", value, origin, screen)?,
                "rootrules" => mapping.root_rules = rules(value).map_err(|e| bad(format!("rootRules : {e}")))?,
                "subfolderrules" => mapping.subfolder_rules = rules(value).map_err(|e| bad(format!("subfolderRules : {e}")))?,
                "builtinrules" => {
                    mapping.built_in_rules = value
                        .as_bool()
                        .ok_or_else(|| bad("builtInRules : true ou false attendu".to_owned()))?;
                }
                "rotationfolders" => {
                    mapping.rotation_folders =
                        strings(value).ok_or_else(|| bad("rotationFolders : une liste de textes est attendue".to_owned()))?;
                }
                "screencodeprefix" => {
                    mapping.screen_code_prefix = match value {
                        Value::String(prefix) => prefix,
                        Value::Null => String::new(),
                        _ => return Err(bad("screenCodePrefix : un texte est attendu".to_owned())),
                    };
                }
                _ => return Err(bad(format!("propriété « {name} » inconnue"))),
            }
        }
        Ok(mapping)
    }

    /// Verifie les valeurs (prefixe et codes de liste, minutes, regles non vides).
    pub fn validate(&self) -> Result<()> {
        let prefix = &self.screen_code_prefix;
        if prefix.is_empty() || prefix.len() > 28 || !prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(CoreError::argument(format!(
                "screenCodePrefix « {prefix} » : lettres, chiffres ou « _ », 28 caracteres au plus"
            )));
        }
        for (key, screen) in self.screens.iter() {
            if let Some(minute) = screen.minute.filter(|m| !(0..=59).contains(m)) {
                return Err(CoreError::argument(format!("screens « {key} » : minute {minute} hors de 0 a 59")));
            }
            if let Some(code) = &screen.code
                && (!(1..=32).contains(&len(code.trim())) || eq_ignore_case(code.trim(), "MAIN"))
            {
                return Err(CoreError::argument(format!(
                    "screens « {key} » : code « {code} » invalide (1 a 32 caracteres, MAIN reserve)"
                )));
            }
        }
        if self
            .root_rules
            .iter()
            .chain(&self.subfolder_rules)
            .any(|r| is_blank(Some(&r.pattern)))
        {
            return Err(CoreError::argument("rootRules / subfolderRules : « match » vide"));
        }
        Ok(())
    }

    // ------------------------------------------------------------------ resolution

    /// Famille de chaque dossier : imposee, sinon regle de sous-dossier, sinon heritee du parent le plus proche, sinon regle de la racine.
    pub fn resolve_folders(&self, folders: &[MlFolder]) -> IndexMap<i64, MairListFolderDecision> {
        let by_idx = by_idx(folders);
        let mut result = IndexMap::new();
        for folder in folders {
            result.entry(folder.idx).or_insert_with(|| self.decide(folder, &by_idx));
        }
        result
    }

    fn decide(&self, folder: &MlFolder, by_idx: &HashMap<i64, &MlFolder>) -> MairListFolderDecision {
        let decision = |kind, reason: String, explicit| MairListFolderDecision {
            folder: folder.clone(),
            kind,
            reason,
            explicit,
        };
        let mut current = folder;
        for depth in 0..32 {
            let name = &current.name;
            let via = if depth == 0 {
                String::new()
            } else {
                format!(", hérité de « {} »", name.trim())
            };
            if let Some(kind) = self.folders.of(current.idx, name) {
                return decision(*kind, format!("imposé par la correspondance{via}"), true);
            }
            let Some(parent) = current.parent.and_then(|p| by_idx.get(&p)) else {
                return match self.effective_root_rules().find(|r| r.matches(name)) {
                    Some(rule) => decision(rule.kind, format!("règle « {} »{via}", rule.pattern), false),
                    None => decision(
                        ItemKind::Other,
                        format!("aucune règle ne correspond{via} : à préciser (folders)"),
                        false,
                    ),
                };
            };
            if let Some(rule) = self.effective_subfolder_rules().find(|r| r.matches(name)) {
                return decision(rule.kind, format!("règle « {} »{via}", rule.pattern), false);
            }
            current = parent;
        }
        decision(ItemKind::Other, "arborescence trop profonde".to_owned(), false)
    }

    /// Famille par defaut de la racine de scan d'un stockage : imposee, sinon regle sur son nom, sinon « Other ».
    pub fn storage_kind(&self, storage: &MlStorage) -> ItemKind {
        let imposed = self.storages.of(storage.idx, &storage.name).copied();
        let by_rule = || self.effective_root_rules().find(|r| r.matches(&storage.name)).map(|r| r.kind);
        imposed.or_else(by_rule).unwrap_or(ItemKind::Other)
    }

    /// Minute d'un ecran lue dans un nom : « Écran pub H15 », « PUB - H45 », « Écran de 14h30 » → 30, « Écran :45 ».
    pub fn minute_from_name(name: &str) -> Option<i32> {
        let found = HOUR_MINUTE.captures(name).or_else(|| COLON_MINUTE.captures(name))?;
        found[1].parse().ok().filter(|minute| *minute <= 59)
    }

    /// Liste d'ecran d'une sous-playlist : code et minute imposes, sinon minute lue dans le nom (code = prefixe + minute), sinon code tire du nom.
    /// Rend le code, la minute, et si la correspondance l'impose.
    pub fn screen_for(&self, subplaylist: &MlSubplaylist) -> (String, Option<i32>, bool) {
        let forced = self.screens.of(subplaylist.idx, &subplaylist.name);
        let minute = forced.and_then(|f| f.minute).or_else(|| Self::minute_from_name(&subplaylist.name));
        let code = match (forced.and_then(|f| f.code.as_deref()).filter(|c| !c.is_empty()), minute) {
            (Some(code), _) => upper(code.trim()),
            (None, Some(minute)) => format!("{}{minute:02}", upper(&self.screen_code_prefix)),
            (None, None) => slug(&subplaylist.name, 12),
        };
        (code, minute, forced.is_some())
    }

    /// Dossiers de rotation, le plus prioritaire en premier (le rang d'un dossier est sa place) : dossiers imposes (`rotation_folders`) d'abord ; sans eux,
    /// ceux que tirent les modeles musicaux et les modeles d'heure, dans leur ordre d'apparition. Un dossier absent n'a pas de rang.
    pub fn rotation_ranks(&self, snapshot: &MairListSnapshot) -> Vec<i64> {
        let folders = &snapshot.folders;
        let mut seen = HashSet::new();
        let imposed = self.rotation_folders.iter().filter_map(|key| {
            let key = key.trim();
            let by_idx = folders.iter().find(|f| f.idx.to_string() == key);
            let by_name = || folders.iter().find(|f| eq_ignore_case(f.name.trim(), key));
            Some(by_idx.or_else(by_name)?.idx)
        });
        if !self.rotation_folders.is_empty() {
            return imposed.filter(|idx| seen.insert(*idx)).collect();
        }
        let mut music: Vec<_> = snapshot.music_templates.iter().collect();
        music.sort_by_key(|t| t.idx);
        let mut hours: Vec<_> = snapshot.templates.iter().collect();
        hours.sort_by_key(|t| t.idx);
        let music = music.iter().flat_map(|t| folder_refs(&t.xml, "BlockConfigItem", None));
        let hours = hours.iter().flat_map(|t| folder_refs(&t.xml, "DBTemplateItem", Some("Random")));
        music.chain(hours).filter(|idx| seen.insert(*idx)).collect()
    }

    pub fn is_trash(folder_name: &str) -> bool {
        let name = normalize(folder_name);
        TRASH_MARKERS.iter().any(|marker| name.contains(marker))
    }

    /// Prefixe commun des stockages mAirList (defaultLocation) quand --prefix n'est pas donne : « Z:\musique\Pop » et « Z:\musique\Pubs »
    /// → « Z:\musique » ; un seul stockage → son dossier parent. Vide si les stockages n'ont rien en commun.
    pub fn common_storage_prefix(storages: &[MlStorage]) -> String {
        let paths = storages.iter().map(|s| s.default_location.replace('/', "\\"));
        let paths: Vec<String> = paths
            .map(|p| p.trim_end_matches('\\').to_owned())
            .filter(|p| !p.is_empty())
            .collect();
        let parts: Vec<Vec<&str>> = paths.iter().map(|p| p.split('\\').collect()).collect();
        let Some((first, others)) = parts.split_first() else {
            return String::new();
        };
        let shortest = parts.iter().map(Vec::len).min().unwrap_or(0);
        let common = (0..shortest)
            .take_while(|&i| others.iter().all(|p| eq_ignore_case(p[i], first[i])))
            .count();
        // Un stockage contenu dans un autre (ou seul) : garder un dossier propre a chacun.
        first[..common.min(shortest - 1)].join("\\")
    }

    // ------------------------------------------------------------------ ecriture (--print-mapping)

    /// Correspondance deduite d'une base, en JSON commente, prete a etre corrigee puis passee a --mapping : racines et dossiers dont la famille differe de
    /// celle du parent, stockages, listes d'ecran, dossiers de rotation. La relire telle quelle donne le meme resultat.
    pub fn describe(&self, snapshot: &MairListSnapshot) -> String {
        let decisions = self.resolve_folders(&snapshot.folders);
        let by_idx = by_idx(&snapshot.folders);
        let mut out = String::from("{\n");
        out += "  // Correspondance mAirList → Radio Playout déduite de la base source (radio-server migrate-mairlist --print-mapping).\n";
        out += "  // À relire, corriger, puis passer à « migrate-mairlist … --mapping <ce fichier> ». Documentation : docs/migration-mairlist.md.\n";
        let kinds = kind_names().filter(|n| *n != "Hook").collect::<Vec<_>>().join(", ");
        out += &format!("  // Familles : {kinds}.\n  \"builtInRules\": {},\n", self.built_in_rules);

        // Dossiers : les racines, et les sous-dossiers dont la famille change par rapport au parent.
        let mut listed: Vec<(String, &MairListFolderDecision)> = snapshot
            .folders
            .iter()
            .map(|f| (folder_path(f, &by_idx), &decisions[&f.idx]))
            .collect();
        listed.sort_by(|(a, _), (b, _)| cmp_ordinal(&upper(a), &upper(b)));
        listed.retain(|(_, d)| {
            let parent = d.folder.parent.and_then(|p| decisions.get(&p));
            parent.is_none_or(|parent| parent.kind != d.kind)
        });
        section(
            &mut out,
            "folders",
            '{',
            listed.iter().map(|(path, d)| {
                let entry = format!("{}: {}", quoted(&d.folder.idx.to_string()), quoted(&d.kind.to_string()));
                (entry, format!("{path} ({})", d.reason))
            }),
        );

        let mut storages: Vec<&MlStorage> = snapshot.storages.iter().collect();
        storages.sort_by_key(|s| s.idx);
        section(
            &mut out,
            "storages",
            '{',
            storages.iter().map(|s| {
                let entry = format!("{}: {}", quoted(s.name.trim()), quoted(&self.storage_kind(s).to_string()));
                (entry, s.default_location.clone())
            }),
        );

        out += "  // Dossiers de rotation, du plus prioritaire au moins prioritaire (catégorie principale d'un titre rangé dans plusieurs dossiers).\n";
        let ranked = self.rotation_ranks(snapshot);
        let ranked: Vec<&MlFolder> = ranked.iter().filter_map(|idx| by_idx.get(idx).copied()).collect();
        section(
            &mut out,
            "rotationFolders",
            '[',
            ranked.iter().map(|f| (quoted(&f.idx.to_string()), folder_path(f, &by_idx))),
        );

        out += &format!("  \"screenCodePrefix\": {},\n", quoted(&self.screen_code_prefix));
        let mut subplaylists: Vec<&MlSubplaylist> = snapshot.subplaylists.iter().collect();
        subplaylists.sort_by_key(|s| s.idx);
        section(
            &mut out,
            "screens",
            '{',
            subplaylists.iter().map(|s| {
                let (code, minute, _) = self.screen_for(s);
                let minute = minute.map_or("null".to_owned(), |m| m.to_string());
                let entry = format!(
                    "{}: {{ \"code\": {}, \"minute\": {minute} }}",
                    quoted(&s.idx.to_string()),
                    quoted(&code)
                );
                let target = s.target_duration_sec;
                let target = if target > 0 {
                    format!(" (cible {target} s)")
                } else {
                    String::new()
                };
                (entry, format!("{}{target}", s.name.trim()))
            }),
        );
        // Derniere partie : sans virgule.
        out.truncate(out.len() - 2);
        out + "\n}\n"
    }
}

/// Une partie du fichier : une ligne par valeur, suivie de son commentaire.
fn section(out: &mut String, name: &str, open: char, lines: impl ExactSizeIterator<Item = (String, String)>) {
    let close = if open == '{' { '}' } else { ']' };
    let count = lines.len();
    let mut text = format!("  \"{name}\": {open}\n");
    for (i, (entry, comment)) in lines.enumerate() {
        let comma = if i + 1 < count { "," } else { "" };
        let comment = comment.replace(['\r', '\n'], " ");
        writeln!(text, "{} // {comment}", padded(&format!("    {entry}{comma}"), 34)).expect("texte en memoire");
    }
    *out += &format!("{text}  {close},\n");
}

fn quoted(text: &str) -> String {
    json::DEFAULT.to_string(text).expect("texte en JSON")
}

fn by_idx(folders: &[MlFolder]) -> HashMap<i64, &MlFolder> {
    // Le premier d'un identifiant en double l'emporte.
    folders.iter().rev().map(|f| (f.idx, f)).collect()
}

fn folder_path(folder: &MlFolder, by_idx: &HashMap<i64, &MlFolder>) -> String {
    let parents = std::iter::successors(Some(folder), |f| f.parent.and_then(|p| by_idx.get(&p).copied()));
    let mut names: Vec<&str> = parents.take(32).map(|f| f.name.trim()).collect();
    names.reverse();
    names.join(" / ")
}

fn folder_refs(xml: &str, element: &str, class: Option<&str>) -> Vec<i64> {
    let Some(doc) = parse_xml(xml) else { return Vec::new() };
    let found = doc.descendants().filter(|e| e.has_tag_name(element));
    let found = found.filter(|e| class.is_none() || e.attribute("Class") == class);
    found.filter_map(|e| parse_long(e.attribute("Folder"))).collect()
}

// ------------------------------------------------------------------ JSON

fn kind_names() -> impl Iterator<Item = &'static str> {
    ItemKind::ALL.iter().filter_map(|k| k.name())
}

fn unreadable(origin: Option<&str>, detail: &str) -> CoreError {
    let kinds = kind_names().collect::<Vec<_>>().join(", ");
    let text = format!(
        "Correspondance mAirList {} illisible : {detail} (familles admises : {kinds})",
        origin.unwrap_or_default()
    );
    CoreError::argument(text.replace("  ", " "))
}

fn kind(value: &Value) -> std::result::Result<ItemKind, String> {
    let text = value.as_str().ok_or("un nom de famille est attendu")?;
    let known = ItemKind::ALL
        .iter()
        .find(|k| k.name().is_some_and(|n| n.eq_ignore_ascii_case(text.trim())));
    known.copied().ok_or_else(|| format!("famille « {text} » inconnue"))
}

fn screen(value: Value) -> std::result::Result<MairListScreen, String> {
    let mut screen = MairListScreen::default();
    let fields = match value {
        Value::Object(fields) => fields,
        Value::Null => return Ok(screen),
        _ => return Err("un objet est attendu".to_owned()),
    };
    for (name, value) in fields {
        match (name.to_lowercase().as_str(), value) {
            ("code" | "minute", Value::Null) => {}
            ("code", Value::String(code)) => screen.code = Some(code),
            ("minute", value) => {
                let minute = value.as_i64().and_then(|m| i32::try_from(m).ok());
                screen.minute = Some(minute.ok_or("minute : un nombre entier est attendu")?);
            }
            ("code", _) => return Err("code : un texte est attendu".to_owned()),
            _ => return Err(format!("propriété « {name} » inconnue")),
        }
    }
    Ok(screen)
}

fn rules(value: Value) -> std::result::Result<Vec<MairListNameRule>, String> {
    let items = match value {
        Value::Array(items) => items,
        Value::Null => return Ok(Vec::new()),
        _ => return Err("une liste est attendue".to_owned()),
    };
    let rule = |item: Value| {
        let Value::Object(fields) = item else {
            return Err("un objet est attendu".to_owned());
        };
        let mut rule = MairListNameRule::new("", ItemKind::default());
        for (name, value) in fields {
            match name.to_lowercase().as_str() {
                "match" => rule.pattern = value.as_str().ok_or("match : un texte est attendu")?.to_owned(),
                "kind" => rule.kind = kind(&value)?,
                _ => return Err(format!("propriété « {name} » inconnue")),
            }
        }
        Ok(rule)
    };
    items.into_iter().map(rule).collect()
}

fn strings(value: Value) -> Option<Vec<String>> {
    match value {
        Value::Null => Some(Vec::new()),
        Value::Array(items) => items.into_iter().map(|i| i.as_str().map(str::to_owned)).collect(),
        _ => None,
    }
}

/// Cles sans tenir compte de la casse : un doublon est une erreur.
fn names<V>(
    section: &str,
    value: Value,
    origin: Option<&str>,
    read: impl Fn(Value) -> std::result::Result<V, String>,
) -> Result<NameMap<V>> {
    let mut map = NameMap::default();
    let fields = match value {
        Value::Object(fields) => fields,
        Value::Null => return Ok(map),
        _ => return Err(unreadable(origin, &format!("{section} : un objet est attendu"))),
    };
    for (name, value) in fields {
        let value = read(value).map_err(|e| unreadable(origin, &format!("{section} « {name} » : {e}")))?;
        if !map.insert(&name, value) {
            return Err(CoreError::argument(format!(
                "Correspondance mAirList : « {name} » apparait deux fois dans {section}"
            )));
        }
    }
    Ok(map)
}

/// Le meme texte sans ses commentaires ni ses virgules finales, remplaces par des espaces : une erreur garde sa ligne.
fn plain_json(text: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    // Derniere virgule sans rien derriere, et ce qui la precedait.
    let mut comma: Option<usize> = None;
    let mut before = '[';
    let blank = |c: char| if c == '\n' { '\n' } else { ' ' };
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('"', _) => {
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
                (comma, before) = (None, c);
            }
            ('/', Some('/')) => {
                out.push(' ');
                while let Some(c) = chars.next_if(|c| *c != '\n') {
                    out.push(blank(c));
                }
            }
            ('/', Some('*')) => {
                let mut previous = ' ';
                chars.next();
                for c in chars.by_ref() {
                    out.push(blank(c));
                    if previous == '*' && c == '/' {
                        break;
                    }
                    previous = c;
                }
            }
            (c, _) if c.is_whitespace() => out.push(c),
            (',', _) => {
                // « [, ] » et « , , » restent des erreurs.
                comma = (!matches!(before, '[' | '{' | ',' | ':')).then_some(out.len());
                before = c;
                out.push(c);
            }
            (c, _) => {
                if matches!(c, ']' | '}')
                    && let Some(at) = comma
                {
                    out[at] = ' ';
                }
                (comma, before) = (None, c);
                out.push(c);
            }
        }
    }
    out.into_iter().collect()
}
