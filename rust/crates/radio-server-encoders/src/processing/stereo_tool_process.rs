use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ChildStdin;
use std::process::ChildStdout;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::stopwatch;
use radio_contracts::DateTime;
use radio_contracts::text::is_blank;
use sha2::{Digest, Sha256};

use super::processor_link::ProcessorLink;
use crate::support::{ManagedProcess, Worker, io_message, lock, prepare, read_lines};

/// Lancement de stereo_tool_cmd (Thimeo, 11.05) en tube : `stereo_tool_cmd - - -b 32f -r 48000 [-s preset.sts] [-k "<cle>"] [-w port] [-l trames] -q`.
/// Le binaire ne garde jamais la licence : elle est passee a chaque demarrage.
#[derive(Clone, PartialEq, Eq)]
pub struct StereoToolLaunch {
    pub executable: String,
    pub sts_path: Option<String>,
    pub licence_key: Option<String>,
    pub web_port: i32,
    /// 0 par defaut, -l n'est pas passe (complement ADR-0041 du 2026-10-03 : en faible latence, Stereo Tool est soupconne de completer par du
    /// silence quand son entree arrive en retard, ce qui decale les index).
    pub low_latency_samples: i32,
    pub sample_rate: u32,
    /// Priorite absolue visee sous Linux (5 par defaut cote serveur) : Stereo Tool passe derriere le moteur d'antenne (complement ADR-0040 du
    /// 2026-09-29), lance par /usr/bin/nice -n (increment calcule depuis la priorite du serveur).
    pub nice_target: Option<i32>,
    pub home_directory: Option<String>,
    /// Arguments places avant les siens : sert aux tests.
    pub prefix_arguments: Vec<String>,
    /// Empreinte du preset (SHA-256) : un meme chemin avec un autre contenu relance quand meme.
    pub sts_sha256: Option<String>,
    /// Variables d'environnement ajoutees au processus (tests : pilotage du faux binaire).
    pub environment: BTreeMap<String, String>,
}

impl StereoToolLaunch {
    pub fn new(executable: impl Into<String>, sts_path: Option<String>, licence_key: Option<String>, web_port: i32) -> Self {
        StereoToolLaunch {
            executable: executable.into(),
            sts_path,
            licence_key,
            web_port,
            low_latency_samples: 0,
            sample_rate: 48_000,
            nice_target: None,
            home_directory: None,
            prefix_arguments: Vec::new(),
            sts_sha256: None,
            environment: BTreeMap::new(),
        }
    }

    /// Arguments de stereo_tool_cmd, dans l'ordre de son aide.
    pub fn arguments(&self) -> Vec<String> {
        let mut a: Vec<String> = ["-", "-", "-b", "32f", "-r"].map(String::from).to_vec();
        a.push(self.sample_rate.to_string());
        if let Some(sts) = self.sts_path.as_ref().filter(|s| !is_blank(Some(s))) {
            a.extend(["-s".to_owned(), sts.clone()]);
        }
        if let Some(key) = self.licence_key.as_ref().filter(|k| !is_blank(Some(k))) {
            a.extend(["-k".to_owned(), key.trim().to_owned()]);
        }
        if self.web_port > 0 {
            a.extend(["-w".to_owned(), self.web_port.to_string()]);
        }
        if self.low_latency_samples > 0 {
            a.extend(["-l".to_owned(), self.low_latency_samples.clamp(32, 32_768).to_string()]);
        }
        a.push("-q".to_owned());
        a
    }

    /// Ligne de commande lisible pour le journal : la licence n'y figure jamais (« -k <…1234> »).
    pub fn describe(&self) -> String {
        let key = self.licence_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
        let mut line = self.executable.clone();
        for argument in self.arguments() {
            line.push(' ');
            if Some(argument.as_str()) == key {
                line.push_str(&Self::masked_key(&argument));
            } else if argument.contains(' ') {
                line.push_str(&format!("\"{argument}\""));
            } else {
                line.push_str(&argument);
            }
        }
        line
    }

    /// « <…1234> » : les quatre derniers caracteres utiles de la cle.
    pub fn masked_key(key: &str) -> String {
        format!("<…{}>", Self::key_suffix(key))
    }

    /// Quatre derniers caracteres de la cle, sans le chevron fermant.
    pub fn key_suffix(key: &str) -> String {
        let key = key.trim().trim_end_matches('>').trim();
        match key.char_indices().rev().nth(3) {
            Some((at, _)) if at > 0 => key[at..].to_owned(),
            _ => key.trim_start_matches('<').to_owned(),
        }
    }

    /// Signature du lancement : deux lancements de meme signature sont interchangeables (pas de redemarrage).
    pub fn signature(&self) -> String {
        let key = match self.licence_key.as_deref() {
            None | Some("") => String::new(),
            Some(key) => Sha256::digest(key.trim()).iter().fold(String::new(), |mut hex, b| {
                let _ = write!(hex, "{b:02X}");
                hex
            }),
        };
        let environment: Vec<String> = self.environment.iter().map(|(k, v)| format!("{k}={v}")).collect();
        [
            self.executable.clone(),
            self.prefix_arguments.join(" "),
            self.sts_path.clone().unwrap_or_default(),
            self.sts_sha256.clone().unwrap_or_default(),
            key,
            self.web_port.to_string(),
            self.low_latency_samples.to_string(),
            self.sample_rate.to_string(),
            self.nice_target.map(|n| n.to_string()).unwrap_or_default(),
            self.home_directory.clone().unwrap_or_default(),
            environment.join(","),
        ]
        .join("|")
    }

    /// Executable et arguments effectifs : prefixe de test, puis /usr/bin/nice -n sous Linux si une priorite plus basse est demandee.
    pub(crate) fn command_line(&self) -> (String, Vec<String>) {
        let mut args = self.prefix_arguments.clone();
        args.extend(self.arguments());
        let mut exe = self.executable.clone();
        if let Some(target) = self
            .nice_target
            .filter(|_| cfg!(target_os = "linux") && Path::new("/usr/bin/nice").is_file())
        {
            let increment = target - current_nice();
            if increment > 0 {
                args.splice(0..0, ["-n".to_owned(), increment.to_string(), exe]);
                exe = "/usr/bin/nice".to_owned();
            }
            // Pas de priorite temps reel pour Stereo Tool : le service radio-server a LimitRTPRIO=95 (pour son moteur), que l'enfant herite ;
            // stereo_tool_cmd passerait ses threads en SCHED_FIFO et preempterait le moteur d'antenne (mesure du 2026-09-29, ADR-0040).
            // prlimit (util-linux) abaisse la limite pour lui seul ; l'abaisser ne demande aucun privilege.
            if Path::new("/usr/bin/prlimit").is_file() {
                args.splice(0..0, ["--rtprio=0:0".to_owned(), "--".to_owned(), exe]);
                exe = "/usr/bin/prlimit".to_owned();
            }
        }
        (exe, args)
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn command_line_for_tests(&self) -> (String, Vec<String>) {
        self.command_line()
    }
}

/// La licence ne sort jamais en clair.
impl std::fmt::Debug for StereoToolLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("StereoToolLaunch").field(&self.describe()).finish()
    }
}

/// Priorite (nice) du processus courant sous Linux, lue dans /proc/self/stat (champ 19) ; 0 si illisible.
pub(crate) fn current_nice() -> i32 {
    let read = || {
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        // Apres « pid (comm) » : etat = champ 3, nice = champ 19, soit l'index 16 de cette suite.
        stat[stat.rfind(')')? + 1..].split_whitespace().nth(16)?.parse().ok()
    };
    read().unwrap_or(0)
}

/// Ce que le superviseur voit d'une instance de processeur : le vrai processus ([`StereoToolProcess`]) ou, dans les tests en temps simule, un
/// faux qui traite dans le meme processus. Ses horodatages ([`started_ticks`](Self::started_ticks), ceux du lien) suivent l'horloge du
/// superviseur.
pub trait StereoToolInstance: Send + Sync {
    fn launch(&self) -> &StereoToolLaunch;
    fn link(&self) -> &Arc<ProcessorLink>;
    fn process_id(&self) -> Option<u32>;
    fn started_ticks(&self) -> i64;
    fn has_exited(&self) -> bool;
    fn exit_code(&self) -> Option<i32>;
    fn last_stderr(&self) -> Option<String>;
    fn start(&self) -> io::Result<()>;
    /// Arrete l'instance et attend sa fin.
    fn stop(&self);
}

/// Une instance de stereo_tool_cmd : le processus, un thread qui ecrit l'entree (PCM float 32 bits entrelace) sur stdin, un thread qui lit la
/// sortie sur stdout, le journal de stderr. Les deux threads passent par [`link`](StereoToolInstance::link) (anneaux SPSC) : rien ne bloque le
/// routeur, et rien ne touche au thread audio. Aucune relance ici : c'est le superviseur ([`super::StereoToolEngine`]) qui decide.
pub struct StereoToolProcess {
    launch: StereoToolLaunch,
    link: Arc<ProcessorLink>,
    shared: Arc<Shared>,
    started_ticks: AtomicI64,
    running: Mutex<Running>,
}

#[derive(Default)]
struct Running {
    process: Option<Arc<ManagedProcess>>,
    started_utc: Option<DateTime>,
    writer: Option<Worker>,
    reader: Option<Worker>,
}

#[derive(Default)]
struct Shared {
    stopping: AtomicBool,
    io_error: Mutex<Option<String>>,
    stderr: Mutex<VecDeque<String>>,
    stderr_lines: AtomicU32,
}

impl StereoToolProcess {
    pub fn new(launch: StereoToolLaunch, channels: usize) -> Self {
        let link = Arc::new(ProcessorLink::new(channels, launch.sample_rate));
        StereoToolProcess {
            launch,
            link,
            shared: Arc::default(),
            started_ticks: AtomicI64::new(0),
            running: Mutex::default(),
        }
    }

    pub fn started_utc(&self) -> Option<DateTime> {
        lock(&self.running).started_utc
    }

    /// Dernieres lignes de stderr (diagnostic : version, avertissements, refus du preset ou de la licence).
    pub fn recent_stderr(&self) -> Vec<String> {
        lock(&self.shared.stderr).iter().cloned().collect()
    }

    /// Erreur d'entree / sortie (tube ferme) vue par un des threads.
    pub fn io_error(&self) -> Option<String> {
        lock(&self.shared.io_error).clone()
    }

    fn process(&self) -> Option<Arc<ManagedProcess>> {
        lock(&self.running).process.clone()
    }
}

impl Shared {
    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    fn failed(&self, what: &str, error: &io::Error) {
        if !self.stopping() {
            *lock(&self.io_error) = Some(format!("{what} de Stereo Tool fermée : {}", io_message(error)));
        }
    }

    fn stderr_line(&self, line: &str) {
        if is_blank(Some(line)) {
            return;
        }
        {
            let mut recent = lock(&self.stderr);
            recent.push_back(line.to_owned());
            while recent.len() > 30 {
                recent.pop_front();
            }
        }
        if self.stderr_lines.fetch_add(1, Ordering::AcqRel) < 20 {
            tracing::info!("stereo_tool_cmd : {line}");
        } else {
            tracing::debug!("stereo_tool_cmd : {line}");
        }
    }

    fn write_loop(&self, link: &ProcessorLink, mut stdin: ChildStdin) {
        let mut buffer = vec![0f32; 4096 * link.channels()];
        let mut bytes = Vec::with_capacity(buffer.len() * 4);
        while !self.stopping() {
            let n = link.read_feed(&mut buffer, 20);
            if n == 0 {
                continue;
            }
            bytes.clear();
            bytes.extend(buffer[..n].iter().flat_map(|v| v.to_le_bytes()));
            if let Err(error) = stdin.write_all(&bytes).and_then(|()| stdin.flush()) {
                self.failed("entrée", &error);
                return;
            }
            link.mark_fed(n);
        }
    }

    fn read_loop(&self, link: &ProcessorLink, mut stdout: ChildStdout) {
        let frame_bytes = link.channels() * size_of::<f32>();
        let mut bytes = vec![0u8; 32 * 1024];
        let mut samples = Vec::with_capacity(bytes.len() / 4);
        let mut carry = 0;
        while !self.stopping() {
            let n = match stdout.read(&mut bytes[carry..]) {
                Ok(0) => return,
                Ok(n) => n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    self.failed("sortie", &error);
                    return;
                }
            };
            let total = carry + n;
            let usable = total - total % frame_bytes;
            if usable > 0 {
                samples.clear();
                samples.extend(bytes[..usable].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)));
                link.write_output(&samples);
            }
            carry = total - usable;
            bytes.copy_within(usable..total, 0);
        }
    }
}

impl StereoToolInstance for StereoToolProcess {
    fn launch(&self) -> &StereoToolLaunch {
        &self.launch
    }

    fn link(&self) -> &Arc<ProcessorLink> {
        &self.link
    }

    fn process_id(&self) -> Option<u32> {
        self.process().map(|p| p.id())
    }

    fn started_ticks(&self) -> i64 {
        self.started_ticks.load(Ordering::Acquire)
    }

    fn has_exited(&self) -> bool {
        self.process().is_none_or(|p| p.has_exited())
    }

    fn exit_code(&self) -> Option<i32> {
        self.process()?.exit_code()
    }

    fn last_stderr(&self) -> Option<String> {
        lock(&self.shared.stderr).back().cloned()
    }

    /// Demarre le processus ; en erreur si le binaire est introuvable ou refuse de demarrer.
    fn start(&self) -> io::Result<()> {
        let (exe, args) = self.launch.command_line();
        let mut command = prepare(&exe);
        command.args(args).envs(&self.launch.environment);
        if let Some(home) = self.launch.home_directory.as_ref().filter(|h| !is_blank(Some(h))) {
            // Dossier impossible a creer : le lancement echouera de lui-meme, avec le message du systeme.
            drop(std::fs::create_dir_all(home));
            command.env("HOME", home).current_dir(home);
        }
        let (process, pipes) =
            ManagedProcess::spawn(&exe, command, |_| {}).map_err(|e| io::Error::new(e.kind(), format!("{exe} : {e}")))?;
        let mut running = lock(&self.running);
        running.process = Some(Arc::clone(&process));
        running.started_utc = Some(DateTime::utc_now());
        self.started_ticks.store(stopwatch::timestamp(), Ordering::Release);

        let shared = Arc::clone(&self.shared);
        Worker::spawn("st-stderr", move || read_lines(pipes.stderr, |line| shared.stderr_line(&line)))?;
        let (shared, link) = (Arc::clone(&self.shared), Arc::clone(&self.link));
        running.writer = Some(Worker::spawn("st-stdin", move || shared.write_loop(&link, pipes.stdin))?);
        let (shared, link) = (Arc::clone(&self.shared), Arc::clone(&self.link));
        running.reader = Some(Worker::spawn("st-stdout", move || shared.read_loop(&link, pipes.stdout))?);
        tracing::info!("Stereo Tool demarre (pid {}) : {}", process.id(), self.launch.describe());
        Ok(())
    }

    /// Arrete le processus (tue l'arbre, attend sa fin) et les deux threads.
    fn stop(&self) {
        self.shared.stopping.store(true, Ordering::Release);
        self.link.wake();
        if let Some(process) = self.process() {
            if !process.has_exited() {
                process.kill();
            }
            process.wait_for_exit(Duration::from_secs(3));
        }
        let mut running = lock(&self.running);
        for worker in [running.writer.take(), running.reader.take()].iter_mut().flatten() {
            worker.join(Duration::from_secs(1));
        }
    }
}

impl Drop for StereoToolProcess {
    fn drop(&mut self) {
        self.stop();
    }
}
