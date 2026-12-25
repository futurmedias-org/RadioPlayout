//! Session gardée par « Rester connecté » (contrat 1.23, ADR-0016) et le fichier « session.dat » qui la contient. Porte de `SessionVault.cs`.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use radio_contracts::{DateTime, json, record, text};

use crate::client_config::ClientConfig;
use crate::client_folders;
use crate::files;

record! {
    /// Le serveur et le compte qu'une session gardée ouvre, et de quoi la reprendre sans mot de passe : le jeton de renouvellement (serveur 1.23) ou, face à un serveur plus ancien, le
    /// jeton porteur jusqu'à sa fin. Jamais le mot de passe. Ne pas l'écrire au journal : elle contient un secret.
    pub struct RememberedSession {
        pub server_url: String,
        pub username: String,
        pub renewal_token: Option<String>,
        pub bearer_token: Option<String>,
        pub saved_utc: DateTime,
    }
}

impl RememberedSession {
    /// Cette session est-elle celle de ce serveur (adresse identique, à la barre finale près) ?
    pub fn is_for(&self, server_url: &str) -> bool {
        let trim = |url: &str| url.trim().trim_end_matches('/').to_owned();
        text::eq_ignore_case(&trim(&self.server_url), &trim(server_url))
    }
}

/// Protection d'un secret par le système : chiffré pour l'utilisateur courant (Windows), ou fichier lisible de lui seul (macOS, Linux).
pub trait SecretProtector: Send + Sync {
    /// Ce que la protection garantit, pour l'écran et le journal.
    fn description(&self) -> &str;
    /// `None` si le système a refusé.
    fn protect(&self, clear: &[u8]) -> Option<Vec<u8>>;
    /// `None` si les octets ne se déchiffrent pas (autre utilisateur, autre poste, fichier altéré).
    fn unprotect(&self, protected: &[u8]) -> Option<Vec<u8>>;
}

/// Le fichier « session.dat », à côté de client.json (donc redirigé avec lui : --settings-dir, RADIO_SETTINGS_DIR, tests). Écrit d'un coup (fichier temporaire puis remplacement), lisible du
/// seul utilisateur. Illisible, corrompu ou d'un autre utilisateur : aucune session, le poste redemande le mot de passe ; jamais d'erreur.
#[derive(Clone)]
pub struct SessionVault {
    path: PathBuf,
    protector: Arc<dyn SecretProtector>,
}

impl fmt::Debug for SessionVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionVault").field("path", &self.path).finish_non_exhaustive()
    }
}

impl SessionVault {
    pub const FILE_NAME: &str = "session.dat";

    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::with_protector(path, secret_protection::for_this_system())
    }

    pub fn with_protector(path: impl Into<PathBuf>, protector: Arc<dyn SecretProtector>) -> Self {
        SessionVault {
            path: path.into(),
            protector,
        }
    }

    /// Le coffre de ce poste : à côté de son fichier de configuration.
    pub fn for_config(config: &ClientConfig) -> Self {
        let config_path = config.storage_path.clone().unwrap_or_else(ClientConfig::default_path);
        let dir = config_path.parent().map_or_else(client_folders::settings_dir, Path::to_path_buf);
        Self::new(dir.join(Self::FILE_NAME))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// « chiffrée pour votre compte Windows », « lisible de votre seul compte ».
    pub fn protection(&self) -> &str {
        self.protector.description()
    }

    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// La session gardée ; `None` s'il n'y en a pas ou qu'elle ne se lit pas.
    pub fn load(&self) -> Option<RememberedSession> {
        let mut clear = self.protector.unprotect(&fs::read(&self.path).ok()?)?;
        let session = json::from_slice::<Option<RememberedSession>>(&clear).ok().flatten();
        clear.fill(0);
        session
    }

    /// Garde la session ; un échec d'écriture n'arrête rien (la session en mémoire reste ouverte), il est rendu pour être dit.
    #[must_use]
    pub fn save(&self, session: &RememberedSession) -> bool {
        let Ok(text) = json::FILE.to_string(session) else {
            return false;
        };
        let mut clear = files::native_newlines(text).into_bytes();
        let sealed = self.protector.protect(&clear);
        clear.fill(0);
        sealed.is_some_and(|sealed| self.write(&sealed).is_ok())
    }

    fn write(&self, sealed: &[u8]) -> io::Result<()> {
        files::create_parent(&self.path)?;
        let tmp = files::with_suffix(&self.path, ".tmp");
        // Un fichier temporaire laissé par une coupure garderait ses droits, peut-être plus larges : on repart d'un fichier neuf.
        match fs::remove_file(&tmp) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&tmp)?.write_all(sealed)?;
        fs::rename(&tmp, &self.path)
    }

    /// Oublie la session gardée (« Se déconnecter », case décochée, session terminée par le serveur). Un fichier absent, ou retenu par un autre programme, est laissé.
    pub fn clear(&self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(files::with_suffix(&self.path, ".tmp"));
    }
}

/// Protections du système. Windows : DPAPI pour l'utilisateur courant (CryptProtectData ; un autre compte Windows ou une copie du fichier sur un autre poste ne le déchiffre pas). macOS et
/// Linux : fichier en 0600 dans le dossier du poste, comme une clé SSH ; le Trousseau est écarté (ADR-0016) : le poste est signé ad hoc, chaque mise à jour aurait redemandé l'autorisation
/// d'y lire.
pub mod secret_protection {
    use super::*;

    #[cfg(windows)]
    pub fn for_this_system() -> Arc<dyn SecretProtector> {
        Arc::new(WindowsDataProtection)
    }

    #[cfg(not(windows))]
    pub fn for_this_system() -> Arc<dyn SecretProtector> {
        Arc::new(FilePermissionsOnly)
    }

    /// Sans coffre du système utilisable : les octets tels quels, dans un fichier créé lisible du seul utilisateur (0600).
    #[derive(Debug, Clone, Copy)]
    pub struct FilePermissionsOnly;

    impl SecretProtector for FilePermissionsOnly {
        fn description(&self) -> &str {
            "dans un fichier lisible de votre seul compte"
        }
        fn protect(&self, clear: &[u8]) -> Option<Vec<u8>> {
            Some(clear.to_vec())
        }
        fn unprotect(&self, protected: &[u8]) -> Option<Vec<u8>> {
            Some(protected.to_vec())
        }
    }

    /// DPAPI, portée utilisateur, avec une entropie propre au poste : un autre programme qui appellerait DPAPI sans elle ne le déchiffre pas par mégarde.
    #[cfg(windows)]
    #[derive(Debug, Clone, Copy)]
    pub struct WindowsDataProtection;

    #[cfg(windows)]
    impl SecretProtector for WindowsDataProtection {
        fn description(&self) -> &str {
            "chiffrée pour votre compte Windows (DPAPI)"
        }
        fn protect(&self, clear: &[u8]) -> Option<Vec<u8>> {
            dpapi(clear, true)
        }
        fn unprotect(&self, protected: &[u8]) -> Option<Vec<u8>> {
            dpapi(protected, false)
        }
    }

    #[cfg(windows)]
    fn dpapi(input: &[u8], protect: bool) -> Option<Vec<u8>> {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};
        use windows::core::PCWSTR;

        const ENTROPY: &[u8] = b"RadioPlayout.session.v1";
        let blob = |bytes: &[u8]| {
            Some(CRYPT_INTEGER_BLOB {
                cbData: u32::try_from(bytes.len()).ok()?,
                pbData: bytes.as_ptr().cast_mut(),
            })
        };
        let (data, entropy) = (blob(input)?, blob(ENTROPY)?);
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: les blocs d'entrée désignent des tranches vivantes que l'appel ne fait que lire ; `output` est rempli par le système.
        let done = unsafe {
            if protect {
                CryptProtectData(
                    &data,
                    PCWSTR::null(),
                    Some(&entropy),
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(&data, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            }
        };
        if output.pbData.is_null() {
            return None;
        }
        // SAFETY: le système rend un bloc de `cbData` octets, à nous jusqu'au LocalFree qui suit la copie ; il est effacé avant d'être rendu.
        let result = unsafe {
            let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            let copy = bytes.to_vec();
            bytes.fill(0);
            LocalFree(Some(HLOCAL(output.pbData.cast())));
            copy
        };
        done.ok().map(|()| result)
    }
}
