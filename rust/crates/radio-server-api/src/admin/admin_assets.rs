//! Porte de `Admin/AdminAssets.cs`.

use std::sync::LazyLock;

use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG};
use axum::http::{HeaderValue, StatusCode};
use sha2::{Digest, Sha256};

use crate::http::{Ctx, Response, empty, with_type};

struct Asset {
    name: &'static str,
    content: &'static [u8],
    content_type: &'static str,
    version: String,
}

macro_rules! assets {
    ($($name:literal => $kind:literal),* $(,)?) => {
        [$(Asset::new($name, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../src/Server/Radio.Server.Api/Admin/Assets/", $name)), $kind)),*]
    };
}

static ALL: LazyLock<[Asset; 8]> = LazyLock::new(|| {
    assets![
        "admin.css" => "text/css; charset=utf-8",
        "Inter-Regular.ttf" => "font/ttf",
        "Inter-SemiBold.ttf" => "font/ttf",
        "JetBrainsMono-Regular.ttf" => "font/ttf",
        "JetBrainsMono-SemiBold.ttf" => "font/ttf",
        "LICENSE-Lucide.txt" => "text/plain; charset=utf-8",
        "OFL-Inter.txt" => "text/plain; charset=utf-8",
        "OFL-JetBrainsMono.txt" => "text/plain; charset=utf-8",
    ]
});

impl Asset {
    fn new(name: &'static str, content: &'static [u8], content_type: &'static str) -> Self {
        let version = Sha256::digest(content)[..6].iter().map(|b| format!("{b:02x}")).collect();
        Self {
            name,
            content,
            content_type,
            version,
        }
    }
}

/// Feuille de style et polices de l'administration web, incorporees au programme et servies sous `/admin/assets/`. Les pages les appellent avec `?v=` (empreinte
/// du contenu) : mises en cache un an.
pub struct AdminAssets;

impl AdminAssets {
    pub const REQUEST_PATH: &str = "/admin/assets";

    /// Adresse versionnee d'un fichier (« /admin/assets/admin.css?v=… ») ; le nom seul s'il n'existe pas.
    pub fn url(name: &str) -> String {
        match ALL.iter().find(|a| a.name == name) {
            Some(asset) => format!("{}/{name}?v={}", Self::REQUEST_PATH, asset.version),
            None => format!("{}/{name}", Self::REQUEST_PATH),
        }
    }

    pub(crate) fn serve(ctx: &Ctx) -> Response {
        let Some(asset) = ALL.iter().find(|a| a.name == ctx.route_value("name")) else {
            return empty(StatusCode::NOT_FOUND);
        };
        let etag = format!("\"{}\"", asset.version);
        // Adresse versionnee : immuable ; polices (appelees par la feuille de style, nom fixe) : un jour ; le reste revalide.
        let cache = if ctx.query.first("v").is_some() {
            "public, max-age=31536000, immutable"
        } else if asset.content_type.starts_with("font/") {
            "public, max-age=86400"
        } else {
            "no-cache"
        };
        let mut response = if ctx.header("if-none-match") == Some(&etag) {
            empty(StatusCode::NOT_MODIFIED)
        } else {
            let mut full = with_type(StatusCode::OK, asset.content_type, asset.content);
            full.headers_mut().insert(ETAG, HeaderValue::from_str(&etag).expect("hexadecimal"));
            // Une liste d'etiquettes : `Results.Bytes` la lit, et rend la sienne avec le 304.
            let known = ctx
                .header("if-none-match")
                .is_some_and(|all| all.split(',').any(|e| e.trim() == etag || e.trim() == "*"));
            if known {
                *full.status_mut() = StatusCode::NOT_MODIFIED;
                full.headers_mut().remove(CONTENT_TYPE);
                *full.body_mut() = Body::empty();
            }
            full
        };
        response.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static(cache));
        response
    }
}
