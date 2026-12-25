//! Diagnostic du flux de mise a jour, sans fenetre ni antenne : `--update-check <adresse du flux>` dit si le poste est installe, sa version et ce que propose le flux ;
//! avec `--update-apply`, telecharge et applique a la sortie, sans relance. `RADIO_UPDATE_CHECK` vaut l'option : le poste qu'un installateur lance ne recoit pas
//! d'arguments, et ne doit pas ouvrir sa fenetre pendant un essai.

use std::{io::Write, sync::Arc};

use radio_client_presentation::services::{UpdateChannel, client_version};

use super::VelopackChannel;

const CHECK_OPTION: &str = "--update-check";
const APPLY_OPTION: &str = "--update-apply";
const CHECK_VARIABLE: &str = "RADIO_UPDATE_CHECK";

/// Code de sortie, si le diagnostic est demande : le programme s'arrete la.
pub fn run(args: &[String]) -> Option<u8> {
    let feed = requested_feed(args, std::env::var(CHECK_VARIABLE).ok())?;
    let Some(feed) = feed else {
        say(&format!("{CHECK_OPTION} : adresse du flux attendue"));
        return Some(2);
    };
    let applies = args.iter().any(|arg| arg.eq_ignore_ascii_case(APPLY_OPTION));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
    let done = runtime.map_err(|error| error.to_string()).and_then(|runtime| {
        // Validation ordinaire des certificats.
        runtime.block_on(check(&VelopackChannel::new(None), &feed, applies, &say))
    });
    Some(done.unwrap_or_else(|error| {
        say(&format!("echec : {error}"));
        1
    }))
}

/// `Some(None)` : l'option est la, sans adresse.
fn requested_feed(args: &[String], variable: Option<String>) -> Option<Option<String>> {
    let feed = match args.iter().position(|arg| arg.eq_ignore_ascii_case(CHECK_OPTION)) {
        Some(at) => args.get(at + 1).cloned(),
        None => Some(variable.filter(|feed| !feed.trim().is_empty())?),
    };
    Some(feed.filter(|feed| !feed.trim().is_empty() && !feed.starts_with("--")))
}

async fn check(channel: &dyn UpdateChannel, feed: &str, applies: bool, say: &(dyn Fn(&str) + Sync)) -> Result<u8, String> {
    let (is_installed, version) = (channel.is_installed(), channel.current_version());
    say(&format!(
        "installe={} version={version} affichee={}",
        if is_installed { "True" } else { "False" },
        client_version::current()
    ));
    if !is_installed {
        return Ok(3);
    }
    let Some(candidate) = channel.check(feed).await? else {
        say("a jour");
        return Ok(0);
    };
    say(&format!("candidat={}", candidate.version));
    if applies {
        channel.download(&candidate, Arc::new(|_| {})).await?;
        channel.apply_after_exit(&candidate, false)?;
        say("telecharge, applique a la sortie");
    }
    Ok(0)
}

/// Sans console ni redirection, personne ne lit : ce n'est pas une panne.
fn say(line: &str) {
    _ = writeln!(std::io::stdout(), "{line}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn the_feed_comes_from_the_option_then_from_the_variable() {
        let variable = || Some("http://variable".to_owned());
        assert_eq!(requested_feed(&args(&["--demo"]), None), None);
        assert_eq!(requested_feed(&args(&["--demo"]), Some("  ".to_owned())), None);
        assert_eq!(requested_feed(&args(&[]), variable()), Some(variable()));
        assert_eq!(
            requested_feed(&args(&["--UPDATE-CHECK", "http://option"]), variable()),
            Some(Some("http://option".to_owned()))
        );
        for incomplete in [&["--update-check"][..], &["--update-check", "--update-apply"]] {
            assert_eq!(requested_feed(&args(incomplete), variable()), Some(None));
        }
    }
}
