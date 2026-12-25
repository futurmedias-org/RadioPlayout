//! `user` et `tls` : comptes de l'API et certificat du serveur.

use std::path::Path;

use radio_contracts::text::eq_ignore_case;
use radio_contracts::{UserDto, UserRole, UserUpsertRequest, access_summary, permission_catalog};
use radio_server_api::security::{TlsCommands, UserService};
use radio_server_data::Station;

use super::format::{machine, parts};
use super::{COMMAND_LINE, Cli, UNKNOWN, audit, unknown};
use crate::error::{HostError, Result};

const PASSWORD_LENGTH: usize = 14;

/// Certificat auto-signe de l'API (ADR-0039) : `fingerprint` l'affiche (et le cree s'il manque), `renew` le remplace.
pub fn tls(cli: &Cli<'_>, command: &str) -> Result<u8> {
    let directory = cli.options.get("dir").map_or(cli.settings.tls_directory.as_path(), Path::new);
    let mut text = Vec::new();
    let code = TlsCommands::run(command, directory, &mut text)?;
    crate::output::write(&String::from_utf8_lossy(&text));
    match u8::try_from(code).unwrap_or(1) {
        UNKNOWN => Ok(unknown()),
        code => Ok(code),
    }
}

/// Droits par regles (ADR-0059) ; `--role` reste accepte comme raccourci qui ecrit les regles de cet ancien role.
pub async fn run(cli: &Cli<'_>, args: &[&str]) -> Result<u8> {
    let accounts = Accounts {
        cli,
        users: UserService::new(cli.db()?),
    };
    match args {
        ["list", ..] => accounts.list().await,
        ["show", name, ..] => accounts.show(name).await,
        ["totp-reset", name, ..] => accounts.reset_totp(name).await,
        ["add" | "set", name, ..] => accounts.save(name).await,
        ["remove", name, ..] => accounts.remove(name).await,
        ["enable", name, ..] => accounts.enable(name, true).await,
        ["disable", name, ..] => accounts.enable(name, false).await,
        _ => Ok(unknown()),
    }
}

struct Accounts<'a> {
    cli: &'a Cli<'a>,
    users: UserService,
}

impl Accounts<'_> {
    async fn list(&self) -> Result<u8> {
        let phones = self.users.totp_states().await?;
        for u in self.users.list().await? {
            let off = if u.is_enabled { " " } else { "x" };
            let seen = u
                .last_login_utc
                .map_or_else(|| "jamais connecte".to_owned(), |at| format!("vu {}", machine(at, "%d/%m %H:%M")));
            let linked = phones.get(&u.id).is_some_and(|phone| phone.confirmed);
            let phone = if linked { "telephone relie" } else { "telephone a relier" };
            say!(
                "{:>3} {off} {:<20} {:<20} {:<24} {seen:<16} {phone}",
                u.id,
                u.username,
                rights(&u),
                u.display_name
            );
        }
        Ok(0)
    }

    async fn find(&self, name: &str) -> Result<Option<UserDto>> {
        Ok(self.users.list().await?.into_iter().find(|user| user.username == name))
    }

    async fn stations(&self) -> Result<Vec<String>> {
        let stations = self.cli.db()?.context().query::<Station>().to_list().await?;
        Ok(stations.into_iter().map(|station| station.code).collect())
    }

    /// Ce que le compte peut faire reellement, puis ses regles telles qu'elles sont ecrites.
    async fn show(&self, name: &str) -> Result<u8> {
        let Some(user) = self.find(name).await? else {
            tracing::warn!("Compte {name} inconnu");
            return Ok(1);
        };
        let access = user.access();
        let lines = access_summary::lines(&access, &self.stations().await?, None);
        if let Some(sentence) = access_summary::sentence(&access, &lines) {
            say!("{sentence}");
        }
        for line in &lines {
            say!("{} ({}) : {}", line.category, line.r#where, line.labels.join(", "));
        }
        for rule in user.rules.iter().flatten() {
            say!("  {}", permission_catalog::rule_text(rule));
        }
        Ok(0)
    }

    /// Dernier administrateur enferme dehors (ADR-0056) : efface son second facteur, sans passer par l'API.
    async fn reset_totp(&self, name: &str) -> Result<u8> {
        let removed = self.users.reset_totp(name).await?;
        let (details, message) = if removed {
            (
                "téléphone et codes de secours effacés (ligne de commande)",
                "telephone et codes de secours effaces ; il en reliera un a sa prochaine connexion par mot de passe",
            )
        } else {
            ("rien à effacer (ligne de commande)", "aucun telephone relie, rien a effacer")
        };
        audit(self.cli, name, "totp.reset", None, details).await?;
        tracing::info!("Compte {name} : {message}");
        Ok(0)
    }

    /// `--allow` et `--deny` s'ajoutent aux regles du compte ; `--clear` repart de rien. `--role` les remplace par celles de cet ancien role, sur `--stations`.
    /// Sans rien de tout cela, un compte neuf n'a aucun droit.
    async fn save(&self, name: &str) -> Result<u8> {
        let options = self.cli.options;
        let existing = self.find(name).await?;
        let mut password = options.owned("password");
        if existing.is_none() && password.is_none() {
            let generated = UserService::generate_password(PASSWORD_LENGTH);
            say!("Mot de passe genere pour {name} : {generated}  (a transmettre, non conserve)");
            password = Some(generated);
        }
        let shortcut = options.has("role") || options.has("stations");
        let edits_rules = ["allow", "deny", "clear"].iter().any(|key| options.has(key));
        if shortcut && edits_rules {
            tracing::warn!("--role et --stations remplacent toutes les regles : ne les melangez pas avec --allow, --deny ou --clear");
            return Ok(UNKNOWN);
        }
        let rules = match edits_rules {
            true => Some(self.edited_rules(existing.as_ref()).await?),
            false if existing.is_none() && !shortcut => Some(Vec::new()),
            false => None,
        };
        let role = match options.get("role") {
            Some(role) => UserRole::parse(role).ok_or_else(|| HostError::argument(format!("Requested value '{role}' was not found.")))?,
            None => existing.as_ref().map_or(UserRole::Observer, |user| user.role),
        };
        let is_super_admin = if options.has("super") {
            Some(true)
        } else {
            options.has("no-super").then_some(false)
        };
        let stations = |list: &str| list.split(',').filter(|code| !code.is_empty()).map(str::to_owned).collect();
        let request = UserUpsertRequest {
            username: name.to_owned(),
            display_name: options
                .owned("name")
                .or_else(|| existing.as_ref().map(|user| user.display_name.clone()))
                .unwrap_or_else(|| name.to_owned()),
            password,
            role,
            is_enabled: !options.has("disabled") && existing.as_ref().is_none_or(|user| user.is_enabled),
            allowed_stations: options
                .get("stations")
                .map(stations)
                .or_else(|| existing.map(|user| user.allowed_stations)),
            is_super_admin,
            rules,
        };
        let change = self.users.change(&request, None).await?;
        audit(self.cli, COMMAND_LINE, "user.upsert", None, &change.summary).await?;
        tracing::info!("Compte {} : {}", change.user.username, rights(&change.user));
        Ok(0)
    }

    async fn edited_rules(&self, existing: Option<&UserDto>) -> Result<Vec<radio_contracts::PermissionRuleDto>> {
        let options = self.cli.options;
        let kept = existing.and_then(|user| user.rules.clone()).filter(|_| !options.has("clear"));
        let mut rules = kept.unwrap_or_default();
        for (key, deny) in [("allow", false), ("deny", true)] {
            rules.extend(
                options
                    .get(key)
                    .into_iter()
                    .flat_map(parts)
                    .map(|text| permission_catalog::parse(text, deny)),
            );
        }
        // Une station mal ecrite ferait une regle qui ne decide jamais rien : refusee comme un droit inconnu.
        let known = self.stations().await?;
        let is_known = |station: &&str| known.iter().any(|code| eq_ignore_case(code, station));
        if let Some(station) = rules
            .iter()
            .filter_map(|rule| rule.station.as_deref())
            .find(|station| !is_known(station))
        {
            return Err(HostError::argument(format!("Station inconnue : « {station} ».")));
        }
        Ok(rules)
    }

    async fn remove(&self, name: &str) -> Result<u8> {
        let deleted = self.users.delete(name, None).await?;
        if deleted {
            audit(self.cli, COMMAND_LINE, "user.delete", None, name).await?;
        }
        tracing::info!("Compte {name} {}", if deleted { "supprime" } else { "inconnu" });
        Ok(0)
    }

    async fn enable(&self, name: &str, is_enabled: bool) -> Result<u8> {
        let user = self
            .find(name)
            .await?
            .ok_or_else(|| HostError::argument(format!("Compte inconnu : {name}")))?;
        let request = UserUpsertRequest {
            username: user.username,
            display_name: user.display_name,
            role: user.role,
            is_enabled,
            allowed_stations: Some(user.allowed_stations),
            ..Default::default()
        };
        let change = self.users.change(&request, None).await?;
        audit(self.cli, COMMAND_LINE, "user.upsert", None, &change.summary).await?;
        tracing::info!("Compte {name} {}", if is_enabled { "active" } else { "desactive" });
        Ok(0)
    }
}

fn rights(user: &UserDto) -> String {
    match user.is_super_admin {
        Some(true) => "super administrateur".to_owned(),
        _ => format!("{} regle(s)", user.rules.as_ref().map_or(0, Vec::len)),
    }
}
