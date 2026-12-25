use std::io;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::text::{find_program, io_message};
use super::threads::{Worker, lock};

/// Les trois tubes d'un processus.
pub(crate) struct ProcessPipes {
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
}

/// Processus lance avec ses trois tubes, partage entre celui qui l'arrete et le fil qui attend sa fin. Un numero de processus n'est signale que
/// sous le verrou qui garde l'enfant non recolte : il ne peut pas avoir ete donne a un autre entre-temps.
pub(crate) struct ManagedProcess {
    pid: u32,
    child: Mutex<Option<Child>>,
    exited: AtomicBool,
    exit: Mutex<Option<i32>>,
    changed: Condvar,
}

impl ManagedProcess {
    /// Lance la commande ; `on_exit` recoit le code de sortie, sur le fil qui attend la fin.
    pub fn spawn(program: &str, mut command: Command, on_exit: impl FnOnce(i32) + Send + 'static) -> io::Result<(Arc<Self>, ProcessPipes)> {
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| start_error(program, &command, &e))?;
        let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            return Err(io::Error::other("tubes du processus absents"));
        };
        let process = Arc::new(ManagedProcess {
            pid: child.id(),
            child: Mutex::new(Some(child)),
            exited: AtomicBool::new(false),
            exit: Mutex::new(None),
            changed: Condvar::new(),
        });
        let waited = Arc::clone(&process);
        let waiter = Worker::spawn("process-wait", move || {
            let code = waited.reap();
            on_exit(code);
        });
        if let Err(error) = waiter {
            process.kill();
            return Err(error);
        }
        Ok((process, ProcessPipes { stdin, stdout, stderr }))
    }

    pub fn id(&self) -> u32 {
        self.pid
    }

    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    /// Code de sortie, `None` tant que le processus tourne.
    pub fn exit_code(&self) -> Option<i32> {
        *lock(&self.exit)
    }

    /// Attend la fin au plus `timeout` ; faux si le processus tourne encore.
    pub fn wait_for_exit(&self, timeout: Duration) -> bool {
        let limit = Instant::now() + timeout;
        let mut exit = lock(&self.exit);
        while exit.is_none() {
            let left = limit.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            exit = self.changed.wait_timeout(exit, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }

    /// `Kill(entireProcessTree: true)`.
    pub fn kill(&self) {
        let mut child = lock(&self.child);
        if let Some(child) = child.as_mut() {
            kill_tree(self.pid);
            // Deja mort, ou plus a nous : rien d'autre a faire, comme le catch de la version C#.
            drop(child.kill());
        }
    }

    /// Attend la fin sans recolter l'enfant, puis le recolte sous le verrou.
    fn reap(&self) -> i32 {
        wait_without_reaping(self.pid, || {
            lock(&self.child).as_mut().is_none_or(|c| !matches!(c.try_wait(), Ok(None)))
        });
        let status = lock(&self.child).take().and_then(|mut child| child.wait().ok());
        let code = status.map_or(-1, exit_code);
        *lock(&self.exit) = Some(code);
        self.exited.store(true, Ordering::Release);
        self.changed.notify_all();
        code
    }
}

/// Code de sortie comme .NET : 128 + le signal pour un processus tue.
pub(crate) fn exit_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(-1)
}

/// Commande dont le programme est cherche comme .NET ; introuvable, elle echouera au lancement avec le meme message.
pub(crate) fn prepare(program: &str) -> Command {
    Command::new(find_program(program).unwrap_or_else(|| program.into()))
}

/// Message de la `Win32Exception` d'un programme qui ne se lance pas.
pub(crate) fn start_error(program: &str, command: &Command, error: &io::Error) -> io::Error {
    let directory = command
        .get_current_dir()
        .map(|d| d.display().to_string())
        .or_else(|| std::env::current_dir().ok().map(|d| d.display().to_string()))
        .unwrap_or_default();
    io::Error::new(
        error.kind(),
        format!(
            "An error occurred trying to start process '{program}' with working directory '{directory}'. {}",
            io_message(error)
        ),
    )
}

#[cfg(unix)]
fn wait_without_reaping(pid: u32, _exited: impl Fn() -> bool) {
    loop {
        // SAFETY: `info` est une zone de sortie valide pour l'appel ; WNOWAIT laisse l'enfant a recolter par `Child::wait`, son numero reste donc
        // a nous jusque-la.
        let done = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT)
        };
        if done == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return;
        }
    }
}

#[cfg(not(unix))]
fn wait_without_reaping(_pid: u32, exited: impl Fn() -> bool) {
    while !exited() {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Tue un processus et sa descendance. Comme .NET : le pere est gele avant de lister ses enfants, pour qu'il n'en lance pas d'autres.
#[cfg(target_os = "linux")]
pub(crate) fn kill_tree(pid: u32) {
    signal(pid, libc::SIGSTOP);
    let children = children_of(pid);
    signal(pid, libc::SIGKILL);
    for child in children {
        kill_tree(child);
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn kill_tree(pid: u32) {
    signal(pid, libc::SIGKILL);
}

#[cfg(not(unix))]
pub(crate) fn kill_tree(_pid: u32) {}

#[cfg(unix)]
fn signal(pid: u32, signal: libc::c_int) {
    // SAFETY: simple appel systeme sans pointeur. Un echec (processus deja fini) n'appelle rien.
    unsafe {
        libc::kill(pid as libc::pid_t, signal);
    }
}

/// Enfants directs, lus dans /proc.
#[cfg(target_os = "linux")]
fn children_of(pid: u32) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&candidate| parent_of(candidate) == Some(pid))
        .collect()
}

#[cfg(target_os = "linux")]
fn parent_of(pid: u32) -> Option<u32> {
    // « 123 (nom avec ) et espaces) S 1 … » : le nom se termine a la derniere parenthese.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat[stat.rfind(')')? + 1..].split_whitespace().nth(1)?.parse().ok()
}
