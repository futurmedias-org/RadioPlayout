//! Ce que le poste demande a la machine et au fil de l'interface.

mod events;
mod platform_services;
mod threads;

pub use events::{Keep, LocalEvent, Subscription, listen};
pub use platform_services::{Answer, BrowserLauncher, ClipboardService, FilePickerService, FolderLauncher};
pub use threads::{Inbox, Worker, background, blocking, flush_disk, off_thread, start, write_to_disk};
