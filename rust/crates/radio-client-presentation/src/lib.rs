//! Les écrans du poste sans leur dessin : modèles de vue et services d'écran. Portage de `src/Client/Radio.Client.Presentation` (C#), mêmes dossiers, un module
//! par fichier. `radio-ui` charge les vues `.axaml` du client C# telles quelles et les lie à ces modèles par le nom de leurs membres.
//!
//! # Un seul fil pour l'écran
//!
//! Tout vit sur le fil de l'interface, en `Rc`. Il ne se bloque jamais : ni réseau, ni disque, ni verrou tenu par le son ou l'automation.
//!
//! - Un appel au serveur ou à un magasin : `background(async move { store.page(&query).await }).await`. Lâcher ce futur annule l'appel.
//! - Un fichier à lire : [`blocking`](abstractions::blocking). À écrire sans attendre : [`write_to_disk`](abstractions::write_to_disk), dans l'ordre des demandes.
//!   Des ordres au moteur, qui peut faire attendre : un [`Worker`](abstractions::Worker).
//! - Un événement levé par un autre fil : une [`Inbox`](abstractions::Inbox) et [`listen`](abstractions::listen). L'abonné ne fait que déposer.
//! - Un événement de l'écran : [`LocalEvent`](abstractions::LocalEvent). `source.on(&weak, …)` ne retient pas l'abonné.
//!
//! Un poste reste ouvert des semaines. Une fermeture gardée par un objet ne tient les autres que par `Weak` ; ce qui s'arrête (abonnement, minuterie,
//! surveillance) se range dans un [`Keep`](abstractions::Keep) de l'objet. Une session d'antenne se ferme en entier : ce qui vit autant qu'elle passe par
//! [`StationSession::own`](session::StationSession::own) ou `keep`. `tests/post/lifetime.rs` vérifie que rien n'en reste.
//!
//! # Écrire un modèle de vue
//!
//! Voir d'abord « Écrire un ViewModel » dans `radio-ui/ARCHITECTURE.md`. Une propriété qui change est un `Observable`, une liste une `ObservableList`. Une
//! propriété qui se déduit d'autres est une méthode citée `fn nom` : elle se recalcule seule, il n'y a donc rien à prévenir à la main. Un geste est une
//! `Command`, avec sa condition dans `when` ; un geste grisé ne fait rien, quel que soit le chemin qui l'appelle.
//!
//! ```
//! # #![recursion_limit = "512"]
//! use std::rc::{Rc, Weak};
//!
//! use radio_client_presentation::{
//!     abstractions::background,
//!     services::{ConfirmRequest, DialogService, StubDialogService},
//! };
//! use radio_ui::{bindable, model::{Command, Dispatcher, Observable}, value::Value};
//!
//! pub struct NoteViewModel {
//!     dialogs: Rc<dyn DialogService>,
//!     pub text: Observable<String>,
//!     pub delete_command: Command,
//! }
//!
//! bindable!(NoteViewModel { text, fn is_empty, delete_command });
//!
//! impl NoteViewModel {
//!     pub fn new(dialogs: Rc<dyn DialogService>) -> Rc<Self> {
//!         Rc::new_cyclic(|this: &Weak<Self>| Self {
//!             dialogs,
//!             text: Observable::new("Lancement à 8 h".to_owned()),
//!             delete_command: Command::future(this, |note: Rc<Self>| async move { note.delete().await }).when(this, |note| !note.is_empty()),
//!         })
//!     }
//!
//!     pub fn is_empty(&self) -> bool {
//!         self.text.with(|text| text.trim().is_empty())
//!     }
//!
//!     /// Une action qui attend : la question, puis l'appel. Elle est grisée pendant ce temps.
//!     async fn delete(&self) {
//!         let question = ConfirmRequest::destructive("Supprimer la note ?", "Elle ne pourra pas être retrouvée.", "Supprimer");
//!         if self.dialogs.confirm(question).await && background(async { Ok(()) }).await.is_ok() {
//!             self.text.set("");
//!         }
//!     }
//! }
//!
//! let dialogs = Rc::new(StubDialogService::default());
//! let note = NoteViewModel::new(dialogs.clone());
//! note.delete_command.execute(&Value::Null);
//! while !note.is_empty() {
//!     Dispatcher::advance(std::time::Duration::ZERO);
//! }
//! assert_eq!(*dialogs.asked.borrow(), ["Supprimer la note ?"]);
//! assert!(!note.delete_command.can_execute(&Value::Null));
//! ```
//!
//! Entre deux `await`, tout a pu changer : relire l'état au lieu de garder une copie, et vérifier que la réponse est encore attendue. Aucun emprunt de `RefCell`
//! ne traverse un appel à un autre objet ni un `await`.
//!
//! # Messages et dialogues
//!
//! - Une question passe par [`DialogService`](services::DialogService), toujours attendue ; le verbe est sur le bouton et le choix sûr est nommé. Rien d'autre
//!   n'ouvre de fenêtre.
//! - Un résultat ou un refus passe par un bandeau : [`ToastShow`](shell::ToastShow) sur `shell.toasts`. Jamais un silence, jamais une erreur technique brute.
//! - Les textes sont ceux du C#, à l'espace insécable près. Durées et heures par [`time_text`](view_models::time_text), mots par [`wording`](services::wording),
//!   nombres par [`numbers`].
//! - Un compteur s'abonne à [`UiClock`](services::UiClock) et prend l'heure de son tour ; pas de minuterie par contrôle, pas d'horloge lue ailleurs.
//!
//! # Ajouter un écran
//!
//! 1. Sa structure porte un `base: ScreenViewModel`, cite `..base` à la fin de `bindable!` et implémente [`Screen`](shell::Screen). Son nom donne celui de sa vue :
//!    `PigesScreenViewModel` ouvre `PigesScreenView`.
//! 2. Le client l'enregistre sous la clé du rail : `ScreenModules::default().with("piges", |site| AircheckScreenViewModel::new(site))`. Le
//!    [`ScreenSite`](shell::ScreenSite) lui donne la session et les services. La coquille ne change pas ; une clé absente montre « à venir ».
//! 3. `attached` s'abonne aux demandes de l'antenne et des autres écrans ; `palette`, `handle_key`, `show_part`, `confirm_close` couvrent le reste.
//! 4. Ses membres statiques cités par les vues vont dans [`static_members`], son dossier de vues et ses états dans `tests/post/bindings.rs`.
//!
//! # Écrire un test
//!
//! `tests/post/harness.rs` ouvre un poste de démonstration entier (`DemoPost`), ou une antenne reliée (`live`). L'heure n'avance que par `post.tick(n)`, 40 ms par
//! tour ; `wait` et `wait_until` attendent les autres fils sans l'avancer. Jamais de pause fixe ni de durée réelle dans une vérification. Un test porté garde le nom du
//! test C#. `tests/post/bindings.rs` relit les `.axaml` et échoue sur une liaison sans membre, que `radio-ui` ne signale pas ; `golden_session.rs` compare données, mise
//! en page et image à celles du client C#.

#![recursion_limit = "512"]

pub mod abstractions;
pub mod airchecks;
pub mod antenne;
pub mod dotnet_random;
pub mod editors;
pub mod help;
pub mod library;
pub mod local_time;
pub mod messaging;
pub mod numbers;
pub mod programming;
pub mod services;
pub mod session;
pub mod settings;
pub mod shell;
pub mod shortcuts;
mod static_members;
mod support;
pub mod text_order;
pub mod view_models;
pub mod waveforms;

pub use static_members::static_members;
