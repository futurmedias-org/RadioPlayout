//! Ce que le systeme donne au poste : horloge, presse-papiers, navigateur, dossiers, selecteurs de fichiers, dialogues.

use std::{
    cell::{Cell, RefCell},
    fmt,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use radio_audio::TimeSpan;
use radio_client_presentation::{
    abstractions::{Answer, BrowserLauncher, ClipboardService, FilePickerService, FolderLauncher, LocalEvent},
    services::{ConfirmRequest, DialogService, Tick, UiClock, answered, local_now},
    shell::DialogHostViewModel,
};
use radio_ui::{
    files::FilePicker,
    input::Clipboard,
    model::{Dispatcher, Timer},
    window::{SystemClipboard, SystemFilePicker},
};
use url::Url;

/// Horloge unique de l'interface (25 Hz) : tous les compteurs d'antenne la suivent.
#[derive(Default)]
pub struct SystemUiClock {
    tick: LocalEvent<Tick>,
    timer: RefCell<Option<Timer>>,
    last: Cell<Option<Instant>>,
}

impl SystemUiClock {
    const PERIOD: Duration = Duration::from_millis(40);

    pub fn start(self: &Rc<Self>) {
        let clock = Rc::downgrade(self);
        let timer = Dispatcher::every(Self::PERIOD, move || {
            let Some(clock) = clock.upgrade() else { return };
            let now = Instant::now();
            let delta = clock.last.replace(Some(now)).map_or(Duration::ZERO, |last| now - last);
            let delta = TimeSpan::from_ticks((delta.as_nanos() / 100) as i64);
            clock.tick.raise(&Tick { delta, now: local_now() });
        });
        self.timer.replace(Some(timer));
    }

    pub fn stop(&self) {
        self.timer.take();
    }
}

impl fmt::Debug for SystemUiClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SystemUiClock")
    }
}

impl UiClock for SystemUiClock {
    fn tick(&self) -> &LocalEvent<Tick> {
        &self.tick
    }
}

#[derive(Default)]
pub struct PostClipboard(SystemClipboard);

impl ClipboardService for PostClipboard {
    fn set_text(&self, text: &str) -> Answer<()> {
        self.0.set_text(text);
        answered(())
    }
}

/// Navigateur et gestionnaire de fichiers du systeme.
#[derive(Debug, Clone, Copy)]
pub struct SystemLauncher;

impl BrowserLauncher for SystemLauncher {
    fn open(&self, url: &Url) -> bool {
        matches!(url.scheme(), "http" | "https") && open(url.as_str())
    }
}

impl FolderLauncher for SystemLauncher {
    fn open_folder(&self, path: &str) -> bool {
        Path::new(path).is_dir() && open(path)
    }
}

/// Ouvre une adresse ou un dossier comme un double clic.
#[cfg(windows)]
fn open(target: &str) -> bool {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::{HSTRING, w},
    };
    let target = HSTRING::from(target);
    // SAFETY: les textes vivent pendant l'appel, qui n'en garde rien.
    let result = unsafe { ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL) };
    // Au-dela de 32 : ouvert (documentation de ShellExecute).
    result.0 as usize > 32
}

#[cfg(not(windows))]
fn open(target: &str) -> bool {
    use std::process::{Command, Stdio};

    let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let quiet = Stdio::null;
    let child = Command::new(program)
        .arg(target)
        .stdin(quiet())
        .stdout(quiet())
        .stderr(quiet())
        .spawn();
    let Ok(mut child) = child else { return false };
    // Attendu a part : sans cela, un processus fini resterait dans la table du systeme.
    std::thread::spawn(move || child.wait());
    true
}

/// Selecteurs de fichiers du systeme.
#[derive(Clone)]
pub struct PostFilePicker(Rc<dyn FilePicker>);

impl Default for PostFilePicker {
    fn default() -> Self {
        Self(Rc::new(SystemFilePicker))
    }
}

impl FilePickerService for PostFilePicker {
    fn pick_file(&self, title: &str, patterns: &[&str], initial_directory: Option<&str>) -> Answer<Option<PathBuf>> {
        self.0.pick_file(title, patterns, initial_directory.map(Path::new))
    }

    fn pick_files(&self, title: &str, patterns: &[&str]) -> Answer<Option<Vec<PathBuf>>> {
        self.0.pick_files(title, patterns, None)
    }

    fn save_file(&self, title: &str, suggested_name: &str, patterns: &[&str]) -> Answer<Option<PathBuf>> {
        self.0.save_file(title, suggested_name, patterns)
    }

    fn pick_folder(&self, title: &str, initial_directory: Option<&str>) -> Answer<Option<PathBuf>> {
        self.0.pick_folder(title, initial_directory.map(Path::new))
    }
}

/// Dialogues du poste : questions dans la fenetre, fichiers par les selecteurs du systeme.
pub struct PostDialogs {
    host: Rc<DialogHostViewModel>,
    files: Rc<dyn FilePickerService>,
}

impl PostDialogs {
    pub fn new(host: Rc<DialogHostViewModel>, files: Rc<dyn FilePickerService>) -> Self {
        Self { host, files }
    }
}

impl DialogService for PostDialogs {
    fn confirm(&self, request: ConfirmRequest) -> Answer<bool> {
        self.host.confirm(request)
    }

    fn info(&self, title: &str, message: &str) -> Answer<()> {
        self.host.info(title, message)
    }

    fn pick_file(&self, filter: &str, initial_directory: Option<&str>) -> Answer<Option<String>> {
        text(self.files.pick_file("Choisir un fichier", &patterns(filter), initial_directory))
    }

    fn save_file(&self, filter: &str, suggested_name: &str) -> Answer<Option<String>> {
        text(self.files.save_file("Enregistrer", suggested_name, &patterns(filter)))
    }

    fn pick_folder(&self, title: &str, initial_directory: Option<&str>) -> Answer<Option<String>> {
        text(self.files.pick_folder(title, initial_directory))
    }
}

fn text(path: Answer<Option<PathBuf>>) -> Answer<Option<String>> {
    Box::pin(async move { path.await.map(|path| path.to_string_lossy().into_owned()) })
}

/// Filtre « Audio|*.wav;*.mp3|Tous|*.* » ramene a ses motifs ; vide s'il laisse tout passer.
pub fn patterns(filter: &str) -> Vec<&str> {
    let lists = filter.split('|').skip(1).step_by(2);
    let patterns: Vec<_> = lists
        .flat_map(|list| list.split(';'))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if patterns.contains(&"*.*") { Vec::new() } else { patterns }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_becomes_its_patterns() {
        assert_eq!(patterns("Audio|*.wav; *.mp3|Images|*.png"), ["*.wav", "*.mp3", "*.png"]);
        assert!(patterns("Audio|*.wav|Tous|*.*").is_empty());
        assert!(patterns("").is_empty());
    }

    #[test]
    fn only_web_addresses_go_to_the_browser() {
        assert!(!BrowserLauncher::open(&SystemLauncher, &Url::parse("file:///etc/passwd").unwrap()));
        assert!(!SystemLauncher.open_folder("/dossier/absent"));
    }

    #[test]
    fn the_clock_ticks_25_times_a_second() {
        let clock = Rc::new(SystemUiClock::default());
        let ticks = Rc::new(Cell::new(0));
        let count = ticks.clone();
        let _kept = clock.tick().subscribe(move |_| count.set(count.get() + 1));
        clock.start();
        for _ in 0..25 {
            Dispatcher::advance(SystemUiClock::PERIOD);
        }
        assert_eq!(ticks.get(), 25);
        clock.stop();
        Dispatcher::advance(Duration::from_secs(1));
        assert_eq!(ticks.get(), 25);
    }
}
