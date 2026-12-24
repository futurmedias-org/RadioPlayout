use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum AudioEventKind {
    #[default]
    None = 0,
    /// `data` = latence commande -> rendu en ticks ([`crate::stopwatch`]).
    PlayerStarted = 1,
    PlayerStopped = 2,
    /// Fin naturelle (cue-out ou EOF).
    PlayerEnded = 3,
    /// Point de mix atteint, le suivant (si arme, son numero est dans `data`) a demarre.
    SegueReached = 4,
    FadeCompleted = 5,
    /// Le ring du player etait vide alors que le decodeur n'a pas fini.
    Underrun = 6,
    /// Fichier corrompu / introuvable : le player passe en Error.
    DecodeError = 7,
    /// Le rendu a depasse la duree du tampon.
    CallbackOverrun = 8,
    OutputStarted = 9,
    OutputStopped = 10,
    OutputFailed = 11,
    /// Un etage DSP a echoue : la chaine est contournee, le son passe brut.
    DspFault = 12,
}

/// Evenement emis depuis le thread audio. Valeur de taille fixe, sans pointeur : elle transite par un ring buffer pre-alloue, puis est
/// republiee par la pompe du moteur vers les files des abonnes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioEvent {
    pub kind: AudioEventKind,
    /// Numero du player ; -1 = le bus ou la sortie.
    pub player_id: i32,
    pub frame_position: i64,
    /// Horodatage [`crate::stopwatch::timestamp`].
    pub timestamp_ticks: i64,
    pub data: i64,
}

impl AudioEvent {
    pub const fn new(kind: AudioEventKind, player_id: i32, frame_position: i64, timestamp_ticks: i64, data: i64) -> Self {
        AudioEvent {
            kind,
            player_id,
            frame_position,
            timestamp_ticks,
            data,
        }
    }
}

impl fmt::Display for AudioEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} player={} frame={} data={}",
            self.kind, self.player_id, self.frame_position, self.data
        )
    }
}
