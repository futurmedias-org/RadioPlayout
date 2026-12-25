//! Fichiers du poste et textes des adresses. Pas d'équivalent dans `src/` : ce module tient lieu de `System.IO.File`, `System.Environment` et `System.Uri`.

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use url::Url;

/// Verrou de contrôle ; un abonné qui a paniqué en le tenant n'empoisonne pas le poste.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `File.ReadAllText` : UTF-8, ou ce que dit la marque d'ordre des octets ; un octet invalide devient « � ».
pub(crate) fn read_all_text(path: &Path) -> io::Result<String> {
    let bytes = fs::read(path)?;
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| unit(*b)).collect();
        String::from_utf16_lossy(&units)
    };
    Ok(match bytes.as_slice() {
        [0xEF, 0xBB, 0xBF, text @ ..] => String::from_utf8_lossy(text).into_owned(),
        [0xFF, 0xFE, text @ ..] => utf16(text, u16::from_le_bytes),
        [0xFE, 0xFF, text @ ..] => utf16(text, u16::from_be_bytes),
        text => String::from_utf8_lossy(text).into_owned(),
    })
}

/// `File.ReadAllLines`.
pub(crate) fn read_all_lines(path: &Path) -> io::Result<Vec<String>> {
    let text = read_all_text(path)?.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    Ok(lines)
}

/// Le chemin, avec `suffix` collé à la fin du nom (« client.json » → « client.json.tmp »).
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    PathBuf::from(name)
}

pub(crate) fn create_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => fs::create_dir_all(dir),
        _ => Ok(()),
    }
}

/// Écriture d'un coup : fichier temporaire, puis remplacement. Le fichier n'existe jamais à moitié écrit.
pub(crate) fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    let tmp = with_suffix(path, ".tmp");
    fs::write(&tmp, content)?;
    fs::rename(&tmp, path)
}

/// Un JSON sur plusieurs lignes au format du système : .NET termine ses lignes par CR LF sous Windows.
pub(crate) fn native_newlines(json: String) -> String {
    if cfg!(windows) { json.replace('\n', "\r\n") } else { json }
}

/// `Environment.MachineName`.
pub(crate) fn machine_name() -> String {
    #[cfg(unix)]
    {
        let mut buffer = [0u8; 256];
        // SAFETY: le tampon est à nous et sa taille est donnée.
        let failed = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0;
        let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
        let name = String::from_utf8_lossy(if failed { b"" } else { &buffer[..end] }).into_owned();
        name.split('.').next().unwrap_or_default().to_owned()
    }
    #[cfg(windows)]
    {
        use windows::Win32::System::WindowsProgramming::{GetComputerNameW, MAX_COMPUTERNAME_LENGTH};
        let mut buffer = [0u16; MAX_COMPUTERNAME_LENGTH as usize + 1];
        let mut len = buffer.len() as u32;
        // SAFETY: le tampon est à nous et `len` donne sa taille, puis celle du nom écrit.
        match unsafe { GetComputerNameW(Some(windows::core::PWSTR(buffer.as_mut_ptr())), &mut len) } {
            Ok(()) => String::from_utf16_lossy(&buffer[..len as usize]),
            Err(_) => std::env::var("COMPUTERNAME").unwrap_or_default(),
        }
    }
}

/// `ToLowerInvariant` : caractère par caractère.
pub(crate) fn lower(text: &str) -> String {
    text.chars()
        .map(|c| {
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(single), None) => single,
                _ => c,
            }
        })
        .collect()
}

/// Le nom, sans son dossier (`Path.GetFileName`).
pub(crate) fn file_name(path: &str) -> &str {
    let separator = |c| c == '/' || (cfg!(windows) && matches!(c, '\\' | ':'));
    path.rsplit(separator).next().unwrap_or(path)
}

/// `Path.GetExtension` : du dernier point à la fin du nom, vide s'il n'y en a pas (ou rien après lui).
pub(crate) fn extension(path: &str) -> &str {
    let name = file_name(path);
    match name.rfind('.') {
        Some(at) if at + 1 < name.len() => &name[at..],
        _ => "",
    }
}

/// `Uri.EscapeDataString` : seuls les caractères non réservés restent.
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

/// Ce que `System.Uri` fait d'un chemin écrit à la main (code de station non échappé) : espaces, accents et signes interdits échappés, le reste tel quel.
pub(crate) fn escape_path(text: &str) -> Cow<'_, str> {
    let kept = |b: u8| b.is_ascii_graphic() && !matches!(b, b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}');
    let bytes = text.as_bytes();
    let lone_percent = |i: usize| {
        bytes[i] == b'%' && !(bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit))
    };
    if bytes.iter().enumerate().all(|(i, b)| kept(*b) && !lone_percent(i)) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\\' {
            out.push('/');
        } else if kept(*b) && !lone_percent(i) {
            out.push(char::from(*b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Cow::Owned(out)
}

/// `Uri.TryCreate(…, UriKind.Absolute)` limité à http et https.
pub(crate) fn http_url(text: Option<&str>) -> Option<Url> {
    let text = text?.trim();
    let rest = ["http:", "https:"]
        .iter()
        .find_map(|s| text.get(..s.len()).filter(|t| t.eq_ignore_ascii_case(s)).map(|_| &text[s.len()..]))?;
    if !rest.starts_with(['/', '\\']) || !rest[1..].starts_with(['/', '\\']) || rest[2..].starts_with(['/', '\\']) {
        return None;
    }
    Url::parse(text).ok().filter(|u| u.host_str().is_some_and(|h| !h.is_empty()))
}
