//! Hachage des mots de passe : PBKDF2-SHA256, 210 000 iterations, « pbkdf2$sha256$210000$sel$cle » en base64. Le format et le cout sont ceux du serveur C#.

use std::num::NonZeroU32;
use std::sync::{Arc, LazyLock};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::pbkdf2;
use tokio::sync::Semaphore;

use crate::support::random;

const ITERATIONS: u32 = 210_000;
const ALGORITHM: pbkdf2::Algorithm = pbkdf2::PBKDF2_HMAC_SHA256;

/// Empreinte d'aucun mot de passe : verifiee quand le compte n'existe pas, pour que la reponse prenne le meme temps.
const NOBODY: &str = "pbkdf2$sha256$210000$AAAAAAAAAAAAAAAAAAAAAA==$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

pub(super) fn hash(password: &str) -> String {
    let salt = random::<16>();
    let mut key = [0; 32];
    let iterations = NonZeroU32::new(ITERATIONS).expect("constante");
    pbkdf2::derive(ALGORITHM, iterations, &salt, password.as_bytes(), &mut key);
    format!("pbkdf2$sha256${ITERATIONS}${}${}", STANDARD.encode(salt), STANDARD.encode(key))
}

/// Compare a temps constant. Faux pour une empreinte illisible.
pub(super) fn verify(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    let ["pbkdf2", _, iterations, salt, key] = parts[..] else {
        return false;
    };
    let (Some(iterations), Ok(salt), Ok(key)) = (
        iterations.trim().parse().ok().and_then(NonZeroU32::new),
        STANDARD.decode(salt),
        STANDARD.decode(key),
    ) else {
        return false;
    };
    !key.is_empty() && pbkdf2::verify(ALGORITHM, iterations, &salt, password.as_bytes(), &key).is_ok()
}

/// Un hachage coute une cinquantaine de millisecondes de calcul : hors des fils du serveur, et sur la moitie des coeurs au plus. Des essais en rafale
/// attendent leur tour au lieu de prendre le processeur a l'antenne.
static WORKERS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(2, usize::from);
    Arc::new(Semaphore::new((cores / 2).max(1)))
});

async fn compute<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let permit = Arc::clone(&WORKERS).acquire_owned().await.expect("semaphore jamais ferme");
    let task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    });
    task.await.expect("le hachage ne panique pas")
}

pub(super) async fn hash_async(password: &str) -> String {
    let password = password.to_owned();
    compute(move || hash(&password)).await
}

/// `stored` absent : le calcul est fait quand meme, et la reponse est fausse.
pub(super) async fn verify_async(password: &str, stored: Option<&str>) -> bool {
    let password = password.to_owned();
    let known = stored.is_some();
    let stored = stored.unwrap_or(NOBODY).to_owned();
    #[cfg(feature = "testing")]
    VERIFICATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    compute(move || verify(&password, &stored)).await && known
}

/// Verifications faites, pour les tests.
#[cfg(feature = "testing")]
pub(super) static VERIFICATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
