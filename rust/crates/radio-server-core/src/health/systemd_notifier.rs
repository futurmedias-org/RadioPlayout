//! Porte de `SystemdNotifier` (`Health/HealthMonitor.cs`).

use std::time::Duration;

/// Notification systemd (sd_notify) : datagrammes sur le socket Unix `NOTIFY_SOCKET`. Sans ce socket (Windows, lancement a la main), rien n'est envoye.
pub struct SystemdNotifier {
    #[cfg(target_os = "linux")]
    target: Option<(std::os::unix::net::UnixDatagram, std::os::unix::net::SocketAddr)>,
    watchdog_interval: Option<Duration>,
}

impl SystemdNotifier {
    /// Celui que systemd a donne au processus.
    pub fn from_environment() -> Self {
        let read = |name| std::env::var(name).ok();
        Self::new(read("NOTIFY_SOCKET").as_deref(), read("WATCHDOG_USEC").as_deref())
    }

    /// `notify_socket` : chemin, ou nom abstrait precede de « @ ». `watchdog_usec` : microsecondes.
    pub fn new(notify_socket: Option<&str>, watchdog_usec: Option<&str>) -> Self {
        let microseconds = watchdog_usec.and_then(|usec| usec.trim().parse::<i64>().ok());
        let microseconds = microseconds.and_then(|usec| u64::try_from(usec).ok()).filter(|usec| *usec > 0);
        SystemdNotifier {
            #[cfg(target_os = "linux")]
            target: notify_socket.filter(|s| !s.is_empty()).and_then(|s| linux::open(s).ok()),
            watchdog_interval: microseconds.map(Duration::from_micros),
        }
    }

    pub fn is_enabled(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.target.is_some();
        #[cfg(not(target_os = "linux"))]
        return false;
    }

    /// Intervalle du watchdog demande par systemd (`WatchdogSec`) ; on nourrit a la moitie.
    pub fn watchdog_interval(&self) -> Option<Duration> {
        self.watchdog_interval
    }

    pub fn feed_interval(&self) -> Duration {
        self.watchdog_interval.map_or(Duration::from_secs(30), |interval| interval / 2)
    }

    pub fn format(fields: &[&str]) -> String {
        fields.join("\n") + "\n"
    }

    /// Vrai si le message est parti.
    pub fn send(&self, fields: &[&str]) -> bool {
        let message = Self::format(fields);
        #[cfg(target_os = "linux")]
        return self
            .target
            .as_ref()
            .is_some_and(|(socket, to)| socket.send_to_addr(message.as_bytes(), to).is_ok());
        #[cfg(not(target_os = "linux"))]
        return {
            _ = message;
            false
        };
    }

    pub fn ready(&self, status: Option<&str>) -> bool {
        match status {
            Some(status) => self.send(&["READY=1", &format!("STATUS={status}")]),
            None => self.send(&["READY=1"]),
        }
    }

    pub fn watchdog(&self) -> bool {
        self.send(&["WATCHDOG=1"])
    }

    pub fn status(&self, status: &str) -> bool {
        self.send(&[&format!("STATUS={status}")])
    }

    pub fn stopping(&self) -> bool {
        self.send(&["STOPPING=1"])
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram};

    pub fn open(name: &str) -> io::Result<(UnixDatagram, SocketAddr)> {
        let address = match name.strip_prefix('@') {
            Some(name) => SocketAddr::from_abstract_name(name)?,
            None => SocketAddr::from_pathname(name)?,
        };
        let socket = UnixDatagram::unbound()?;
        // Un systemd qui ne lit plus ne doit pas arreter la boucle du serveur.
        socket.set_nonblocking(true)?;
        Ok((socket, address))
    }
}
