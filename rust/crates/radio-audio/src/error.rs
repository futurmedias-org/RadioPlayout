use std::fmt;
use std::io;

/// Erreur du moteur, hors thread audio. Chaque variante reprend une famille d'exceptions de la version C# ; les messages sont les memes.
#[derive(Debug)]
pub enum AudioError {
    /// Argument invalide (`ArgumentException`).
    InvalidArgument(String),
    /// Appel impossible dans l'etat courant (`InvalidOperationException`).
    InvalidOperation(String),
    /// Fonction absente de ce pilote (`NotSupportedException`).
    NotSupported(String),
    /// Objet deja libere (`ObjectDisposedException`).
    Disposed(&'static str),
    /// Fichier absent (`FileNotFoundException`).
    FileNotFound { message: String, path: String },
    /// Fichier illisible (`InvalidDataException`).
    InvalidData(String),
    /// Erreur d'entree-sortie, avec ce qu'on tentait de faire.
    Io { context: String, source: io::Error },
    /// Operation annulee par l'appelant (`OperationCanceledException`).
    Canceled,
}

impl AudioError {
    pub(crate) fn io(context: impl Into<String>, source: io::Error) -> Self {
        AudioError::Io {
            context: context.into(),
            source,
        }
    }
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AudioError::InvalidArgument(m) | AudioError::InvalidOperation(m) | AudioError::NotSupported(m) | AudioError::InvalidData(m) => {
                f.write_str(m)
            }
            AudioError::FileNotFound { message, .. } => f.write_str(message),
            AudioError::Disposed(name) => write!(f, "{name} : objet déjà libéré."),
            AudioError::Io { context, source } => write!(f, "{context} : {source}"),
            AudioError::Canceled => f.write_str("Opération annulée."),
        }
    }
}

impl std::error::Error for AudioError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            AudioError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<io::Error> for AudioError {
    fn from(source: io::Error) -> Self {
        AudioError::io("Erreur d'entrée-sortie", source)
    }
}

/// Panne sur un thread audio (rendu d'un player, etage DSP). Sans allocation : elle se construit et se propage sur le chemin temps reel.
/// Le bus isole ce qui l'a rendue et continue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderFault {
    /// Bloc plus grand que les tampons prealloues.
    BlockTooLarge,
    /// Etat temps reel deja pris : deux threads rendent le meme objet.
    Busy,
    /// Autre panne, decrite par un texte statique.
    Failed(&'static str),
}

impl fmt::Display for RenderFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RenderFault::BlockTooLarge => "bloc plus grand que les tampons du moteur",
            RenderFault::Busy => "etat temps reel deja utilise par un autre thread",
            RenderFault::Failed(m) => m,
        })
    }
}

impl std::error::Error for RenderFault {}
