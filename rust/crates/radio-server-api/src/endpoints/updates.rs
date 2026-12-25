//! Flux de mise a jour du poste (Velopack, ADR-0037) : le dossier servi tel quel sous `/updates/`.
//!
//! Manifestes (releases.*.json, assets.*.json, RELEASES) revalides a chaque demande : le poste voit une version des qu'elle est deposee. Paquets, Setup.exe et zip en
//! octets bruts, gardes une heure ; aucun listage de dossier.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use axum::http::header::CACHE_CONTROL;
use axum::http::{Method, StatusCode};
use radio_contracts::DateTime;

use crate::http::files::{FileReply, Source, serve};
use crate::http::url::starts_with_segments;
use crate::http::{Ctx, Failure, Response, empty, error_response, set_static};

const PATH: &str = "/updates";
/// Secondes entre 1601 (dates de fichier de Windows, dont le C# tire le validateur) et 1970.
const WINDOWS_EPOCH: u64 = 11_644_473_600;

pub(crate) struct UpdatesFeed {
    root: PathBuf,
}

impl UpdatesFeed {
    /// Le dossier est cree s'il manque ; inaccessible, l'API demarre sans flux plutot que de priver l'antenne de son API.
    pub fn open(root: &Path) -> Option<Self> {
        if root.as_os_str().is_empty() {
            return None;
        }
        let opened = std::path::absolute(root).and_then(|full| std::fs::create_dir_all(&full).map(|()| full));
        match opened {
            Ok(full) => {
                tracing::info!("Flux de mise a jour du client servi depuis {} sous /updates/", full.display());
                Some(Self { root: full })
            }
            Err(error) => {
                tracing::warn!(
                    "Flux de mise a jour : dossier {} inaccessible ({error}) ; /updates/ non servi",
                    root.display()
                );
                None
            }
        }
    }

    /// `None` : la demande n'est pas pour le flux, elle suit son cours.
    pub async fn serve(&self, ctx: &Ctx) -> Option<Response> {
        if !starts_with_segments(&ctx.path, PATH) {
            return None;
        }
        let tail = ctx.path.get(PATH.len()..)?;
        // Dossier de travail de la reprise des versions (.incoming, ADR-0055) : un fichier pas encore verifie n'est jamais servi.
        if tail.split(['/', '\\']).any(|part| part.starts_with('.')) {
            return Some(empty(StatusCode::NOT_FOUND));
        }
        if !matches!(*ctx.method(), Method::GET | Method::HEAD) || tail.contains(['\\', ':', '\0']) {
            return None;
        }
        let path = self.root.join(tail.trim_start_matches('/'));
        let found = tokio::fs::metadata(&path)
            .await
            .ok()
            .filter(|m| m.is_file() && !tail.ends_with('/'))?;
        let name = path.file_name()?.to_str()?;
        Some(send(ctx, &path, name, &found).await.unwrap_or_else(|failure| match failure {
            Failure::Reply(reply) => *reply,
            Failure::Error(error) => error_response(&error),
        }))
    }
}

async fn send(ctx: &Ctx, path: &Path, name: &str, found: &std::fs::Metadata) -> Result<Response, Failure> {
    let written = found.modified().unwrap_or(UNIX_EPOCH);
    let seconds = written.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let file = FileReply {
        source: Source::Disk(path.to_path_buf()),
        length: found.len(),
        content_type: content_type(name),
        download_name: None,
        last_modified: Some(DateTime::from(chrono::DateTime::<chrono::Utc>::from(written))),
        etag: Some(format!("\"{:x}\"", ((seconds + WINDOWS_EPOCH) * 10_000_000) ^ found.len())),
    };
    let mut response = serve(ctx, file, true).await?;
    let manifest = name.eq_ignore_ascii_case("RELEASES") || extension(name) == "json";
    set_static(
        &mut response,
        CACHE_CONTROL,
        if manifest { "no-cache" } else { "public, max-age=3600" },
    );
    Ok(response)
}

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn content_type(name: &str) -> &'static str {
    match extension(name).as_str() {
        "json" => "application/json",
        "zip" => "application/x-zip-compressed",
        "txt" => "text/plain",
        "htm" | "html" => "text/html",
        "xml" => "text/xml",
        "css" => "text/css",
        "js" => "text/javascript",
        "png" => "image/png",
        "gz" => "application/x-gzip",
        "tar" => "application/x-tar",
        _ => "application/octet-stream",
    }
}
