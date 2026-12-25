//! Options de la ligne de commande : `--cle [valeur]`, dans n'importe quel ordre, melees aux arguments.

use std::collections::HashMap;

use radio_contracts::text::parse_int;

/// Options suivies d'une valeur ; les autres sont de simples drapeaux.
const WITH_VALUE: &[&str] = &[
    "tz",
    "kind",
    "color",
    "category",
    "parallel",
    "take",
    "count",
    "hard",
    "minutes",
    "rate",
    "code",
    "note",
    "artist",
    "title",
    "album",
    "window",
    "tolerance",
    "slow",
    "seed",
    "item",
    "horizon",
    "at",
    "hourly",
    "once",
    "days",
    "hours",
    "from",
    "to",
    "lead",
    "second",
    "actions",
    "name",
    "gain-db",
    "poll-ms",
    "return-delay",
    "probe-port",
    "host",
    "port",
    "mount",
    "password",
    "user",
    "codec",
    "bitrate",
    "stream-name",
    "description",
    "genre",
    "url",
    "metadata",
    "delay",
    "metadata-mount",
    "processor",
    "ffmpeg-args",
    "seconds",
    "format",
    "text",
    "json",
    "xml",
    "webhook",
    "kinds",
    "gc-minutes",
    "by",
    "after-log",
    "before-log",
    "over-log",
    "vt-days",
    "date",
    "slot",
    "out",
    "emergency-category",
    "filler-short",
    "filler-long",
    "silence-dbfs",
    "silence-seconds",
    "logger-root",
    "logger-bitrate",
    "logger-days",
    "role",
    "stations",
    "api-port",
    "api-bind",
    "api-tls",
    "api-tls-port",
    "api-http",
    "dir",
    "gpio",
    "console",
    "console-mapping",
    "rotation",
    "list",
    "minute",
    "order",
    "sequence",
    "target",
    "media",
    "priority",
    "advertiser",
    "notes",
    "track",
    "max-penalty",
    "p-track",
    "p-title",
    "p-artist",
    "p-album",
    "p-energy",
    "max-per-hour",
    "allow",
    "deny",
    "set",
    "duration",
    "source",
    "root",
    "prefix",
    "asrun-from",
    "cmd",
    "low-latency",
    "restore",
    "export",
    "mapping",
    "screen-prefix",
    "conversation",
    "max-stations",
    "auto-generate",
    "auto-generate-at",
    "auto-generate-days",
    "auto-generate-alert",
    "source-timeout",
];

#[derive(Debug, Default)]
pub struct Options(HashMap<String, String>);

/// Les options et les arguments qui restent.
pub fn parse(args: &[String]) -> (Options, Vec<String>) {
    let mut options = HashMap::new();
    let mut positional = Vec::new();
    let mut args = args.iter().peekable();
    while let Some(arg) = args.next() {
        let Some(key) = arg.strip_prefix("--") else {
            positional.push(arg.clone());
            continue;
        };
        let value = match takes_value(key) {
            true => args.next_if(|next| !next.starts_with("--")).cloned(),
            false => None,
        };
        options.insert(key.to_lowercase(), value.unwrap_or_else(|| "true".to_owned()));
    }
    (Options(options), positional)
}

/// `--b1`, `--b2`… : blocs d'une sequence musicale.
fn takes_value(key: &str) -> bool {
    let block = |digits: &str| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    WITH_VALUE.contains(&key) || key.strip_prefix('b').is_some_and(block)
}

/// `double.TryParse` en culture invariante.
pub fn parse_double(text: &str) -> Option<f64> {
    text.trim().parse().ok()
}

impl Options {
    pub fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    pub fn owned(&self, key: &str) -> Option<String> {
        self.get(key).map(str::to_owned)
    }

    /// Entier de l'option ; `fallback` si elle manque ou ne se lit pas.
    pub fn int(&self, key: &str, fallback: i32) -> i32 {
        self.opt_int(key).unwrap_or(fallback)
    }

    pub fn opt_int(&self, key: &str) -> Option<i32> {
        self.get(key).and_then(parse_int)
    }

    pub fn opt_double(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(parse_double)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_map(&self) -> &HashMap<String, String> {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> (Options, Vec<String>) {
        parse(&line.split(' ').map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn melange_les_options_et_les_arguments() {
        let (options, positional) = read("run --minutes 5 RADIO --no-api --API-Port 81 --b12 HIT,JC --bis x");
        assert_eq!(positional, ["run", "RADIO", "81", "x"]);
        assert_eq!(options.int("minutes", 0), 5);
        assert_eq!(options.get("no-api"), Some("true"));
        // Une option a valeur s'ecrit en minuscules.
        assert_eq!(options.get("api-port"), Some("true"));
        assert_eq!(options.get("b12"), Some("HIT,JC"));
        assert_eq!(options.get("bis"), Some("true"));
    }

    #[test]
    fn une_option_n_en_avale_pas_une_autre() {
        let (options, positional) = read("vt list --days --user");
        assert_eq!(positional, ["vt", "list"]);
        assert_eq!((options.get("days"), options.get("user")), (Some("true"), Some("true")));
        assert_eq!(options.int("days", 7), 7);
    }

    /// La version C# les lisait comme des drapeaux : `--auto-generate off` activait la generation.
    #[test]
    fn les_reglages_de_generation_gardent_leur_valeur() {
        let (options, _) = read("station set RADIO --auto-generate off --auto-generate-at 03:30");
        assert_eq!(
            (options.get("auto-generate"), options.get("auto-generate-at")),
            (Some("off"), Some("03:30"))
        );
    }
}
