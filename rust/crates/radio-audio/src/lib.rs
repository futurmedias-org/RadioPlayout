//! Moteur audio : lecture, mixage, fondus, analyse et prise de son. Portage de `src/Shared/Radio.Audio` (C#), echantillon pour echantillon.
//!
//! # Trois contextes d'execution
//!
//! - **Thread audio** : celui du pilote, appelle [`AudioRenderCallback::render`] ; c'est le [`MixBus`] qui rend. Contrat strict : aucune
//!   allocation, aucun verrou, aucune entree-sortie, temps borne.
//! - **Threads decodeurs** : un par [`Player`]. Ils ouvrent les fichiers, decodent et remplissent un anneau [`SpscRingBuffer`].
//! - **Controle** : tout le reste (automation, interface, serveur, pompe d'evenements). Il parle au thread audio par des commandes deposees dans
//!   un anneau et par des valeurs atomiques, jamais par un verrou que le thread audio prendrait.
//!
//! Que des threads, pas d'async : une horloge audio ne partage pas un ordonnanceur. Les evenements se lisent en revanche des deux mondes, voir
//! plus bas.
//!
//! # Propriete et partage
//!
//! Un player appartient a la fois a l'automation, qui le commande, au bus, qui le rend, et au player precedent, qui l'arme pour le segue. En C#
//! ce sont des references et le ramasse-miettes ; ici, des [`Arc`](std::sync::Arc) :
//!
//! - [`Player`], [`MixBus`], [`BusTap`], [`LiveInputSource`] et les etages [`DspStage`] se partagent en `Arc`, toutes leurs methodes prennent
//!   `&self`. Aucun `Mutex` a poser autour.
//! - L'etat partage est dans des atomiques. L'etat du seul thread audio (enveloppes, position fine, tampons de travail) est dans une cellule a
//!   entree exclusive : une operation atomique pour entrer, jamais d'attente, un second thread audio est refuse (`RenderFault::Busy`) au lieu de
//!   corrompre.
//! - Ce que le controle publie vers le rendu (player arme, repere d'overlay, chaine DSP, liste des entrees) passe par une cellule qui garde
//!   l'ancien objet tant qu'un rendu peut le lire. **Le thread audio ne libere donc jamais rien** : ni `Arc` decremente, ni memoire rendue. C'est
//!   ce que le ramasse-miettes garantissait dans la version C#.
//! - Le bus garde ses players autant que lui (la liste est lue sans verrou) ; [`AudioEngine::release_player`] en rend un pour le suivant au
//!   lieu de le detacher. Fermer le moteur ([`AudioEngine::dispose`], ou son `drop`) arrete les threads et desarme les players, ce qui defait les
//!   cycles d'`Arc` entre players armes l'un vers l'autre.
//!
//! # Pannes sur le thread audio
//!
//! Un player ou un etage en panne rend une [`RenderFault`] : une valeur, sans allocation. Le bus met l'element fautif de cote (player en
//! [`PlayerState::Error`] avec un evenement [`AudioEventKind::DecodeError`], chaine DSP contournee avec [`AudioEventKind::DspFault`], entree en
//! direct remise au silence) et continue. Une panique est arretee au meme endroit par `catch_unwind` : c'est la derniere defense, elle alloue et
//! ecrit sur la sortie d'erreur. Elle suppose `panic = "unwind"`, la valeur par defaut.
//!
//! # Evenements
//!
//! Le rendu depose ses evenements dans un anneau par bus ; la pompe du moteur les republie dans la file de chaque abonne. Un
//! [`AudioEventReader`] se lit d'un thread ([`read`](AudioEventReader::read), [`read_timeout`](AudioEventReader::read_timeout),
//! [`try_read`](AudioEventReader::try_read)) comme de n'importe quel executeur async ([`next`](AudioEventReader::next)), tokio compris.
//! Plusieurs consommateurs prennent chacun leur abonnement ([`AudioEngine::subscribe_events`]).
//!
//! # Nombres
//!
//! Memes largeurs (`f32` / `f64`) et meme ordre des operations qu'en C#. Les durees sont des [`TimeSpan`] de 100 ns, comme en .NET : un point de
//! montage tombe sur la meme frame. `tests/golden.rs` compare les deux versions sur des valeurs produites par le C#.

pub mod analysis;
mod audio_engine;
mod audio_format;
pub mod backends;
pub mod buffers;
mod cancellation;
pub mod decoding;
mod error;
pub mod events;
pub mod fades;
pub mod mixing;
mod monotonic_clock;
pub mod players;
pub mod recording;
pub mod rendering;
mod sync;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod time_span;

pub use audio_engine::{AudioEngine, AudioEngineOptions, AudioEventSubscription};
pub use audio_format::{AudioApi, AudioDeviceInfo, AudioFormat, AudioOutputSettings};
pub use cancellation::CancellationToken;
pub use error::{AudioError, RenderFault};
pub use monotonic_clock::{MonotonicClock, stopwatch};
pub use time_span::TimeSpan;

#[doc(no_inline)]
pub use backends::{AudioBackend, AudioOutput, AudioRenderCallback, NullAudioBackend};
#[doc(no_inline)]
pub use buffers::SpscRingBuffer;
#[doc(no_inline)]
pub use decoding::{AudioDecoder, AudioDecoderFactory, FfmpegDecoderFactory, PlayerItem};
#[doc(no_inline)]
pub use events::{AudioEvent, AudioEventKind, AudioEventReader};
#[doc(no_inline)]
pub use fades::{FadeCurve, FadeShapes};
#[doc(no_inline)]
pub use mixing::{BusTap, DspChain, DspStage, LiveInputSource, MixBus};
#[doc(no_inline)]
pub use players::{OverlayCue, Player, PlayerState};
