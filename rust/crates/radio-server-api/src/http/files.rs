//! Reponse portee par un fichier (`Results.File` du C#) : validateurs, demande conditionnelle, une plage d'octets.

use std::io::SeekFrom;
use std::path::PathBuf;

use axum::body::Body;
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_MATCH, IF_MODIFIED_SINCE, IF_NONE_MATCH,
    IF_RANGE, IF_UNMODIFIED_SINCE, LAST_MODIFIED, RANGE,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use chrono::{NaiveDateTime, Timelike};
use radio_contracts::DateTime;
use radio_server_core::airchecks::AircheckRemoteRead;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use super::Ctx;
use super::reply::{Failure, Response, empty};
use crate::error::ApiError;
use radio_server_core::CoreError;

/// Lecture du fichier par blocs : un client lent ne tient jamais plus que cela en memoire.
const BLOCK: usize = 64 * 1024;

/// D'ou viennent les octets.
pub enum Source {
    Disk(PathBuf),
    /// Pige deja sur le stockage S3 : le serveur relaie le flux.
    Remote(AircheckRemoteRead),
}

pub struct FileReply<'a> {
    pub source: Source,
    pub length: u64,
    pub content_type: &'a str,
    /// Nom propose au navigateur, qui enregistre alors au lieu de jouer.
    pub download_name: Option<&'a str>,
    pub last_modified: Option<DateTime>,
    /// Validateur fort, guillemets compris.
    pub etag: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Condition {
    Unspecified,
    NotModified,
    ShouldProcess,
    Failed,
}

/// Ce que la demande veut du fichier.
#[derive(Debug, PartialEq, Eq)]
enum Wanted {
    Whole,
    /// Premier octet et longueur.
    Part(u64, u64),
    Unsatisfiable,
}

/// Date d'un en-tete HTTP.
pub fn http_date(at: DateTime) -> String {
    at.naive().format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

fn header<'h>(headers: &'h HeaderMap, name: &HeaderName) -> Option<&'h str> {
    headers.get(name)?.to_str().ok()
}

fn parse_date(value: &str) -> Option<NaiveDateTime> {
    ["%a, %d %b %Y %H:%M:%S GMT", "%A, %d-%b-%y %H:%M:%S GMT", "%a %b %e %H:%M:%S %Y"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(value.trim(), format).ok())
}

/// `None` : l'en-tete manque. `strong` : un validateur faible ne vaut rien.
fn any_tag(headers: &HeaderMap, name: &HeaderName, etag: &str, strong: bool) -> Option<bool> {
    let mut tags = headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .peekable();
    tags.peek()?;
    Some(tags.any(|tag| {
        tag == "*"
            || match tag.strip_prefix("W/") {
                Some(weak) => !strong && weak == etag,
                None => tag == etag,
            }
    }))
}

fn condition(headers: &HeaderMap, last_modified: Option<NaiveDateTime>, etag: Option<&str>) -> Condition {
    use Condition as C;
    let mut state = C::Unspecified;
    if let Some(etag) = etag {
        if let Some(found) = any_tag(headers, &IF_MATCH, etag, true) {
            state = state.max(if found { C::ShouldProcess } else { C::Failed });
        }
        if let Some(found) = any_tag(headers, &IF_NONE_MATCH, etag, false) {
            state = state.max(if found { C::NotModified } else { C::ShouldProcess });
        }
    }
    let now = DateTime::utc_now().naive();
    let date = |name| header(headers, name).and_then(parse_date).filter(|at| *at <= now);
    if let Some(written) = last_modified {
        if let Some(since) = date(&IF_MODIFIED_SINCE) {
            state = state.max(if since < written { C::ShouldProcess } else { C::NotModified });
        }
        if let Some(since) = date(&IF_UNMODIFIED_SINCE) {
            state = state.max(if since >= written { C::ShouldProcess } else { C::Failed });
        }
    }
    state
}

/// Une reprise ne melange jamais deux versions d'un fichier remplace.
fn if_range_holds(headers: &HeaderMap, last_modified: Option<NaiveDateTime>, etag: Option<&str>) -> bool {
    let Some(value) = header(headers, &IF_RANGE).map(str::trim) else {
        return true;
    };
    match parse_date(value) {
        Some(seen) => last_modified.is_none_or(|written| written <= seen),
        None => etag.is_none_or(|etag| value == etag),
    }
}

fn wanted(headers: &HeaderMap, length: u64) -> Wanted {
    let mut values = headers.get_all(RANGE).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return Wanted::Whole;
    };
    // Plusieurs plages, ou une plage illisible : le fichier entier. L'unite n'est pas regardee, comme par ASP.NET Core.
    let range = value
        .to_str()
        .ok()
        .and_then(|v| v.split_once('='))
        .filter(|(unit, _)| !unit.is_empty())
        .and_then(|(_, range)| range.trim().split_once('-'));
    let Some((from, to)) = range else { return Wanted::Whole };
    let bound = |text: &str| match text.trim() {
        "" => Ok(None),
        text if text.bytes().all(|b| b.is_ascii_digit()) => text.parse::<u64>().map(Some).map_err(|_| ()),
        _ => Err(()),
    };
    let (first, last) = match (bound(from), bound(to)) {
        (Ok(None), Ok(None)) | (Err(()), _) | (_, Err(())) => return Wanted::Whole,
        (Ok(first), Ok(last)) => (first, last),
    };
    match (first, last) {
        (Some(first), Some(last)) if last < first => Wanted::Whole,
        (Some(first), _) if first >= length => Wanted::Unsatisfiable,
        (Some(first), last) => {
            let last = last.unwrap_or(u64::MAX).min(length - 1);
            Wanted::Part(first, last - first + 1)
        }
        (None, Some(0)) => Wanted::Unsatisfiable,
        (None, _) if length == 0 => Wanted::Unsatisfiable,
        (None, suffix) => {
            let count = suffix.unwrap_or(0).min(length);
            Wanted::Part(length - count, count)
        }
    }
}

/// `Content-Disposition` d'un telechargement : nom reduit a l'ASCII, puis nom exact (RFC 5987).
pub fn disposition(name: &str) -> String {
    let is_token = |b: u8| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b);
    // Une unite UTF-16 hors ASCII par « _ ».
    let mut plain = String::new();
    for c in name.chars() {
        match c {
            ' '..='~' => plain.push(c),
            _ => (0..c.len_utf16()).for_each(|_| plain.push('_')),
        }
    }
    if plain.is_empty() || !plain.bytes().all(is_token) {
        plain = format!("\"{}\"", plain.replace('\\', "\\\\").replace('"', "\\\""));
    }
    let mut exact = String::new();
    for b in name.bytes() {
        if is_token(b) && !b"*'%".contains(&b) {
            exact.push(char::from(b));
        } else {
            exact.push_str(&format!("%{b:02X}"));
        }
    }
    format!("attachment; filename={plain}; filename*=UTF-8''{exact}")
}

fn set(response: &mut Response, name: HeaderName, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        response.headers_mut().insert(name, value);
    }
}

fn io(error: std::io::Error) -> Failure {
    ApiError::Core(CoreError::Io(error)).into()
}

async fn open(source: Source, from: u64) -> Result<Box<dyn AsyncRead + Send + Unpin>, Failure> {
    match source {
        Source::Disk(path) => {
            let mut file = tokio::fs::File::open(path).await.map_err(io)?;
            if from > 0 {
                file.seek(SeekFrom::Start(from)).await.map_err(io)?;
            }
            Ok(Box::new(file))
        }
        Source::Remote(read) => {
            let from = i64::try_from(from).unwrap_or(i64::MAX);
            read.read_from(from).await.map_err(|e| io(std::io::Error::other(e.to_string())))
        }
    }
}

/// Repond a la demande par le fichier. `feed` : regles des fichiers statiques d'ASP.NET Core, ou les validateurs refuses n'ont aucun en-tete.
pub async fn serve(ctx: &Ctx, file: FileReply<'_>, feed: bool) -> Result<Response, Failure> {
    let headers = &ctx.parts.headers;
    let written = file.last_modified.map(|at| at.naive().with_nanosecond(0).unwrap_or(at.naive()));
    let etag = file.etag.as_deref();
    let validators = |response: &mut Response| {
        if let Some(at) = file.last_modified {
            set(response, LAST_MODIFIED, &http_date(at));
        }
        if let Some(etag) = etag {
            set(response, ETAG, etag);
        }
    };
    let state = condition(headers, written, etag);
    let short = match state {
        Condition::NotModified => Some(StatusCode::NOT_MODIFIED),
        Condition::Failed => Some(StatusCode::PRECONDITION_FAILED),
        _ => None,
    };
    if let Some(status) = short {
        let mut response = empty(status);
        if !feed || status == StatusCode::NOT_MODIFIED {
            validators(&mut response);
        }
        if feed && status == StatusCode::NOT_MODIFIED {
            set(&mut response, CONTENT_TYPE, file.content_type);
            set(&mut response, ACCEPT_RANGES, "bytes");
        }
        return Ok(response);
    }
    let head = ctx.method() == Method::HEAD;
    // Le C# ne fait pas de plage pour une demande HEAD d'un fichier statique.
    let part = if !(feed && head) && if_range_holds(headers, written, etag) {
        wanted(headers, file.length)
    } else {
        Wanted::Whole
    };
    let (status, from, count) = match part {
        Wanted::Whole => (StatusCode::OK, 0, file.length),
        Wanted::Part(from, count) => (StatusCode::PARTIAL_CONTENT, from, count),
        Wanted::Unsatisfiable => {
            let mut response = empty(StatusCode::RANGE_NOT_SATISFIABLE);
            set(&mut response, CONTENT_RANGE, &format!("bytes */{}", file.length));
            if !feed {
                validators(&mut response);
                set(&mut response, CONTENT_TYPE, file.content_type);
                set(&mut response, ACCEPT_RANGES, "bytes");
                if let Some(name) = file.download_name {
                    set(&mut response, CONTENT_DISPOSITION, &disposition(name));
                }
            }
            return Ok(response);
        }
    };
    let mut response = empty(status);
    validators(&mut response);
    set(&mut response, CONTENT_TYPE, file.content_type);
    set(&mut response, ACCEPT_RANGES, "bytes");
    if let Some(name) = file.download_name {
        set(&mut response, CONTENT_DISPOSITION, &disposition(name));
    }
    if status == StatusCode::PARTIAL_CONTENT {
        set(
            &mut response,
            CONTENT_RANGE,
            &format!("bytes {from}-{}/{}", from + count - 1, file.length),
        );
    }
    response.headers_mut().insert(CONTENT_LENGTH, count.into());
    if !head && count > 0 {
        let content = open(file.source, from).await?.take(count);
        *response.body_mut() = Body::from_stream(ReaderStream::with_capacity(content, BLOCK));
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(value: &str, length: u64) -> Wanted {
        let mut headers = HeaderMap::new();
        headers.insert(RANGE, value.parse().unwrap());
        wanted(&headers, length)
    }

    #[test]
    fn a_single_byte_range_is_normalised() {
        assert_eq!(range("bytes=0-99", 1000), Wanted::Part(0, 100));
        assert_eq!(range("bytes=900-", 1000), Wanted::Part(900, 100));
        assert_eq!(range("bytes=900-5000", 1000), Wanted::Part(900, 100));
        assert_eq!(range("bytes=-10", 1000), Wanted::Part(990, 10));
        assert_eq!(range("bytes=-5000", 1000), Wanted::Part(0, 1000));
        assert_eq!(range("bytes=1000-", 1000), Wanted::Unsatisfiable);
        assert_eq!(range("lignes=0-99", 1000), Wanted::Part(0, 100));
        assert_eq!(range("bytes=-0", 1000), Wanted::Unsatisfiable);
        assert_eq!(range("bytes=0-", 0), Wanted::Unsatisfiable);
        for whole in [
            "bytes=0-1,5-6",
            "bytes=-",
            "bytes=9-3",
            "bytes=x-3",
            "=0-3",
            "bytes",
            "bytes=0-18446744073709551616",
        ] {
            assert_eq!(range(whole, 1000), Wanted::Whole, "{whole}");
        }
    }

    #[test]
    fn a_download_name_is_ascii_then_exact() {
        assert_eq!(
            disposition("STS_2026-12-25_08h.mp3"),
            "attachment; filename=STS_2026-12-25_08h.mp3; filename*=UTF-8''STS_2026-12-25_08h.mp3"
        );
        assert_eq!(
            disposition("été \"1\".mp3"),
            "attachment; filename=\"_t_ \\\"1\\\".mp3\"; filename*=UTF-8''%C3%A9t%C3%A9%20%221%22.mp3"
        );
    }
}
