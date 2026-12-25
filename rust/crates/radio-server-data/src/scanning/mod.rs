//! Scan et surveillance des dossiers de la mediatheque.

mod media_scanner;
mod media_watcher;
mod tag_formats;
mod tag_reader;

pub use media_scanner::{DEFAULT_EXTENSIONS, MediaScanner, ScanError, ScanOptions, ScanProgress, ScanProgressCallback, is_scannable};
pub use media_watcher::{FileProcessed, MediaWatcher};
pub use tag_reader::{FileTags, read as read_tags};
