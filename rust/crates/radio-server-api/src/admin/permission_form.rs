//! Porte de `Admin/PermissionForm.cs` : le formulaire des droits d'un compte, sans script.
//!
//! Un bloc « toutes les stations », puis un bloc d'exceptions par station ; dans chaque bloc, un choix rapide par categorie et le detail droit par droit. Une regle
//! en base correspond a une case : ce qu'on relit est ce qui s'applique. Un champ absent (case grisee, l'acteur ne detient pas ce droit) garde l'etat precedent.
//! La garde reste celle de [`UserService::change`](crate::security::UserService::change) : griser ici n'est qu'une politesse.

use radio_contracts::{
    AccountAccess, PermissionCategory, PermissionInfo, PermissionRuleDto, PermissionScope, perm, permission_catalog, text,
};

pub const INHERIT: &str = "inherit";
pub const ALLOW: &str = "allow";
pub const DENY: &str = "deny";
pub const QUICK_NONE: &str = "none";
pub const QUICK_ALL: &str = "all";
pub const QUICK_CUSTOM: &str = "custom";
/// Portee « toutes les stations » dans les noms de champs.
pub const ALL_SCOPE: &str = "*";

/// Une station du formulaire : code, nom.
pub type StationName = (String, String);

/// Un droit du formulaire : son etat a cette portee, et si cet acteur peut l'accorder.
#[derive(Clone, Debug)]
pub struct PermissionRowView {
    pub permission: PermissionInfo,
    pub state: &'static str,
    pub can_allow: bool,
    pub field_name: String,
}

/// Une categorie du formulaire : choix rapide et detail droit par droit.
#[derive(Clone, Debug)]
pub struct PermissionCategoryView {
    pub category: PermissionCategory,
    pub quick: &'static str,
    pub can_choose_all: bool,
    pub rows: Vec<PermissionRowView>,
    pub field_name: String,
    pub granted_count: usize,
}

/// Un bloc du formulaire : toutes les stations, ou les exceptions d'une station.
#[derive(Clone, Debug)]
pub struct PermissionBlockView {
    pub scope: String,
    pub station: Option<String>,
    pub station_name: Option<String>,
    pub categories: Vec<PermissionCategoryView>,
    pub has_rules: bool,
}

pub fn category_field(scope: &str, category: &str) -> String {
    format!("c|{scope}|{category}")
}

pub fn permission_field(scope: &str, code: &str) -> String {
    format!("p|{scope}|{code}")
}

/// Les blocs du formulaire pour ces regles ; `actor` : ce qu'il peut accorder, le reste est grise.
pub fn build(
    rules: &[PermissionRuleDto],
    catalog: &[PermissionCategory],
    stations: &[StationName],
    actor: &AccountAccess,
) -> Vec<PermissionBlockView> {
    let block = |station: Option<&str>, name: Option<&str>| build_block(station, name, rules, catalog, actor);
    let mut blocks = vec![block(None, None)];
    blocks.extend(stations.iter().map(|(code, name)| block(Some(code), Some(name))));
    // Regle sur une station qui n'existe plus : elle reste visible, on peut la retirer.
    let mut orphans: Vec<String> = Vec::new();
    for named in rules.iter().filter_map(|r| r.station.as_deref()).map(text::upper) {
        if !orphans.contains(&named) && !stations.iter().any(|(code, _)| text::eq_ignore_case(code, &named)) {
            orphans.push(named);
        }
    }
    blocks.extend(orphans.iter().map(|code| block(Some(code), None)));
    blocks
}

fn same_station(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => text::eq_ignore_case(a, b),
        _ => false,
    }
}

fn build_block(
    station: Option<&str>,
    name: Option<&str>,
    rules: &[PermissionRuleDto],
    catalog: &[PermissionCategory],
    actor: &AccountAccess,
) -> PermissionBlockView {
    let scope = station.unwrap_or(ALL_SCOPE);
    let mine: Vec<&PermissionRuleDto> = rules.iter().filter(|r| same_station(r.station.as_deref(), station)).collect();
    let categories = catalog
        .iter()
        .filter_map(|category| {
            let rows: Vec<PermissionRowView> = category
                .permissions
                .iter()
                .filter(|p| station.is_none() || p.scope == PermissionScope::Station)
                .map(|p| {
                    let state = state_of(&p.code, &mine);
                    PermissionRowView {
                        permission: p.clone(),
                        state,
                        can_allow: state == ALLOW || actor.holds_for_grant(&p.code, station),
                        field_name: permission_field(scope, &p.code),
                    }
                })
                .collect();
            if rows.is_empty() {
                return None;
            }
            let quick = quick_of(category, &mine, station);
            Some(PermissionCategoryView {
                category: category.clone(),
                quick,
                can_choose_all: quick == QUICK_ALL || rows.iter().all(|r| r.can_allow),
                granted_count: rows.iter().filter(|r| r.state == ALLOW).count(),
                rows,
                field_name: category_field(scope, &category.code),
            })
        })
        .collect();
    PermissionBlockView {
        scope: scope.to_owned(),
        station: station.map(str::to_owned),
        station_name: name.map(str::to_owned),
        categories,
        has_rules: !mine.is_empty(),
    }
}

fn state_of(code: &str, rules: &[&PermissionRuleDto]) -> &'static str {
    let mut state = INHERIT;
    for rule in rules.iter().filter(|r| permission_catalog::matches(&r.pattern, code)) {
        if rule.deny {
            return DENY;
        }
        state = ALLOW;
    }
    state
}

fn quick_of(category: &PermissionCategory, rules: &[&PermissionRuleDto], station: Option<&str>) -> &'static str {
    let joker = format!("{}.*", category.code);
    let touching: Vec<_> = rules
        .iter()
        .filter(|r| r.pattern == perm::EVERYTHING || r.pattern == joker || category.permissions.iter().any(|p| p.code == r.pattern))
        .collect();
    if touching.is_empty() {
        return if station.is_none() { QUICK_NONE } else { INHERIT };
    }
    let exact = touching.iter().any(|r| !r.pattern.ends_with('*'));
    if !exact && touching.iter().all(|r| !r.deny) {
        return QUICK_ALL;
    }
    if !exact && touching.iter().all(|r| r.deny) && station.is_some() {
        return QUICK_NONE;
    }
    QUICK_CUSTOM
}

/// Les regles qu'exprime un formulaire envoye. Sont gardees telles quelles celles d'une application qui n'est plus declaree : le formulaire n'en dit rien, elles
/// n'ont pas a disparaitre.
pub fn parse<'a>(
    form: impl Fn(&str) -> Option<&'a str>,
    before: &[PermissionRuleDto],
    catalog: &[PermissionCategory],
    stations: &[StationName],
) -> Vec<PermissionRuleDto> {
    let mut result = Vec::new();
    for block in build(before, catalog, stations, &AccountAccess::SUPER) {
        let rule = |pattern: String, deny: bool| PermissionRuleDto {
            pattern,
            station: block.station.clone(),
            deny,
        };
        for category in &block.categories {
            let quick = match form(&category.field_name) {
                Some(value @ (QUICK_ALL | QUICK_NONE | QUICK_CUSTOM)) => value,
                Some(INHERIT) if block.station.is_some() => INHERIT,
                _ => category.quick,
            };
            let joker = format!("{}.*", category.category.code);
            match quick {
                QUICK_ALL => result.push(rule(joker, false)),
                QUICK_NONE if block.station.is_some() => result.push(rule(joker, true)),
                QUICK_CUSTOM => {
                    for row in &category.rows {
                        let state = match form(&row.field_name) {
                            Some(state @ (ALLOW | DENY | INHERIT)) => state,
                            _ => row.state,
                        };
                        if state != INHERIT {
                            result.push(rule(row.permission.code.to_string(), state == DENY));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let shows_applications = catalog.iter().any(|c| c.code == permission_catalog::APPLICATIONS_CATEGORY);
    let shown = |pattern: &str| {
        catalog.iter().flat_map(|c| &c.permissions).any(|p| p.code == pattern)
            || (shows_applications && pattern.strip_prefix(permission_catalog::APPLICATIONS_PREFIX) == Some("*"))
    };
    for rule in before {
        if rule.pattern.starts_with(permission_catalog::APPLICATIONS_PREFIX) && !shown(&rule.pattern) && !result.contains(rule) {
            result.push(rule.clone());
        }
    }
    result
}
