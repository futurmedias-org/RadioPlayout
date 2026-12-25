use std::borrow::Cow;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// `ex.Message` d'une erreur du systeme : le texte du systeme seul, sans le « (os error N) » de Rust.
pub(crate) fn io_message(error: &io::Error) -> String {
    let text = error.to_string();
    match error.raw_os_error() {
        Some(code) => text.strip_suffix(&format!(" (os error {code})")).map(str::to_owned).unwrap_or(text),
        None => text,
    }
}

/// Texte d'une erreur de resolution, sans le prefixe de Rust. .NET ne distingue pas un nom inconnu d'un nom sans adresse.
pub(crate) fn lookup_message(text: &str) -> Option<&str> {
    let detail = text.strip_prefix("failed to lookup address information: ")?;
    Some(match detail {
        "No address associated with hostname" => "Name or service not known",
        _ => detail,
    })
}

/// `ex.Message` d'une operation sur un fichier ou un dossier, chemin compris, comme .NET sous Linux.
pub(crate) fn file_message(path: &Path, error: &io::Error) -> String {
    let path = path.display();
    match error.kind() {
        io::ErrorKind::NotFound => format!("Could not find a part of the path '{path}'."),
        io::ErrorKind::AlreadyExists => format!("The file '{path}' already exists."),
        // Ouvrir un dossier comme un fichier : .NET parle d'un refus.
        io::ErrorKind::PermissionDenied | io::ErrorKind::IsADirectory => format!("Access to the path '{path}' is denied."),
        io::ErrorKind::InvalidFilename => format!("The path '{path}' is too long, or a component of the specified path is too long."),
        _ => format!("{} : '{path}'", io_message(error)),
    }
}

/// Pose le message de [`file_message`] sur l'erreur d'une operation.
pub(crate) fn with_path<T>(path: &Path, result: io::Result<T>) -> io::Result<T> {
    result.map_err(|e| io::Error::new(e.kind(), file_message(path, &e)))
}

/// `Uri.EscapeDataString` : tout sauf lettres, chiffres et `-_.~`, en UTF-8.
pub(crate) fn escape_data(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `Uri.UnescapeDataString` : une sequence « % » incomplete reste telle quelle.
pub(crate) fn unescape_data(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3).filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit())))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn url_encode(text: &str) -> String {
    escape_data(text).replace("%20", "+")
}

pub(crate) fn basic(user: &str, password: &str) -> String {
    STANDARD.encode(format!("{user}:{password}"))
}

/// `Encoding.ASCII.GetBytes` : un « ? » par unite UTF-16 hors ASCII.
pub(crate) fn ascii(text: &str) -> Vec<u8> {
    text.encode_utf16().map(|u| if u < 0x80 { u as u8 } else { b'?' }).collect()
}

/// Un octet, un caractere (Latin-1), comme `(char)octet`.
pub(crate) fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// `Math.Round(valeur, 1)` : moitie vers le pair.
pub(crate) fn round1(value: f64) -> f64 {
    (value * 10.0).round_ties_even() / 10.0
}

/// Decoupe une ligne d'arguments comme `ProcessStartInfo.Arguments` sur Linux : espaces et tabulations separent, les guillemets groupent,
/// « "" » dans des guillemets est un guillemet, une barre oblique inverse n'a de sens que devant un guillemet.
pub(crate) fn split_arguments(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut args = Vec::new();
    let mut i = 0;
    loop {
        while i < chars.len() && matches!(chars[i], ' ' | '\t') {
            i += 1;
        }
        if i == chars.len() {
            return args;
        }
        let mut arg = String::new();
        let mut quoted = false;
        while i < chars.len() {
            let from = i;
            while i < chars.len() && chars[i] == '\\' {
                i += 1;
            }
            let slashes = i - from;
            if slashes > 0 {
                if chars.get(i) == Some(&'"') {
                    arg.extend(std::iter::repeat_n('\\', slashes / 2));
                    if slashes % 2 != 0 {
                        arg.push('"');
                        i += 1;
                    }
                } else {
                    arg.extend(std::iter::repeat_n('\\', slashes));
                }
                continue;
            }
            match chars[i] {
                '"' if quoted && chars.get(i + 1) == Some(&'"') => {
                    arg.push('"');
                    i += 1;
                }
                '"' => quoted = !quoted,
                ' ' | '\t' if !quoted => break,
                c => arg.push(c),
            }
            i += 1;
        }
        args.push(arg);
    }
}

/// `Path.GetFullPath` : absolu, sans « . » ni « .. » ; les liens ne sont pas suivis.
pub(crate) fn full_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut full = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                full.pop();
            }
            part => full.push(part),
        }
    }
    full
}

/// Programme a lancer, cherche comme .NET : chemin absolu tel quel, dossier de notre programme, dossier courant, puis le PATH.
pub(crate) fn find_program(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        return Some(path.to_owned());
    }
    let own = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join(path)));
    if let Some(found) = own.filter(|p| p.is_file()) {
        return Some(found);
    }
    if let Some(found) = std::env::current_dir().ok().map(|dir| dir.join(path)).filter(|p| p.is_file()) {
        return Some(found);
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(path))
        .find(|p| is_executable(p))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Lit une sortie ligne a ligne jusqu'a sa fin (`ErrorDataReceived`) : « \n », « \r\n » ou « \r » terminent une ligne.
pub(crate) fn read_lines(stream: impl Read, mut on_line: impl FnMut(Cow<'_, str>)) {
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        for part in line.split(|&b| b == b'\r') {
            on_line(String::from_utf8_lossy(part));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_without_address_reads_like_an_unknown_name() {
        let lookup = |detail: &str| lookup_message(&format!("failed to lookup address information: {detail}")).map(str::to_owned);
        let unknown = Some("Name or service not known".to_owned());
        assert_eq!(lookup("No address associated with hostname"), unknown);
        assert_eq!(lookup("Name or service not known"), unknown);
        assert_eq!(
            lookup("Temporary failure in name resolution").as_deref(),
            Some("Temporary failure in name resolution")
        );
        assert_eq!(lookup_message("Connection refused"), None);
    }

    /// Decoupage observe sur un vrai processus lance par .NET (`rust/tools/reference-encoders`).
    #[test]
    fn arguments_are_split_like_dotnet() {
        let escape = |s: &str| {
            s.replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
                .replace('\t', "\\t")
        };
        let unescape = |s: &str| {
            let mut out = String::new();
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                out.push(match c {
                    '\\' => match chars.next() {
                        Some('n') => '\n',
                        Some('r') => '\r',
                        Some('t') => '\t',
                        Some('x') => {
                            let hex: String = chars.by_ref().take(2).collect();
                            char::from(u8::from_str_radix(&hex, 16).unwrap())
                        }
                        other => other.unwrap(),
                    },
                    c => c,
                });
            }
            out
        };
        let mut count = 0;
        for case in include_str!("../../tests/golden/split.txt").lines() {
            let (line, expected) = case.split_once("> = ").unwrap();
            let args = split_arguments(&unescape(line.strip_prefix('<').unwrap()));
            // L'outil a echappe chaque argument, puis la ligne entiere.
            let shown: String = args.iter().map(|a| format!("[{}]", escape(a).replace('\u{b}', "\\x0b"))).collect();
            assert_eq!(shown, unescape(expected), "{line}");
            count += 1;
        }
        assert_eq!(count, 27);
    }

    #[test]
    fn the_first_word_of_a_command_is_its_program() {
        let mut count = 0;
        for case in include_str!("../../tests/golden/arguments.txt").lines() {
            let Some(case) = case.strip_prefix("split-command <") else {
                continue;
            };
            let (command, expected) = case.split_once("> = ").unwrap();
            let raw = |s: &str| s.replace("\\t", "\t").replace("\\\\", "\\");
            let (program, arguments) = crate::ffmpeg_stream_encoder::split_command(&raw(command));
            assert_eq!(format!("<{program}> <{arguments}>"), raw(expected), "{command}");
            count += 1;
        }
        assert_eq!(count, 7);
    }
}
