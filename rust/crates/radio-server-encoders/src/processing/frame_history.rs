/// Historique circulaire de trames PCM entrelacees indexe par numero de trame absolu (0, 1, 2… depuis le debut) : on y ecrit en sequence, on y
/// relit n'importe quelle plage encore presente. Un seul thread l'utilise (le thread du routeur) : aucun verrou. Taille en puissance de deux, sans
/// allocation apres construction.
pub(crate) struct FrameHistory {
    buffer: Vec<f32>,
    channels: usize,
    capacity: usize,
    written: i64,
}

impl FrameHistory {
    pub fn new(channels: usize, capacity_frames: usize) -> Self {
        let capacity = capacity_frames.max(1).next_power_of_two();
        FrameHistory {
            buffer: vec![0.0; capacity * channels],
            channels,
            capacity,
            written: 0,
        }
    }

    pub fn capacity_frames(&self) -> usize {
        self.capacity
    }

    /// Nombre de trames ecrites depuis le debut (= index absolu de la prochaine trame).
    pub fn written(&self) -> i64 {
        self.written
    }

    /// Premiere trame encore disponible.
    pub fn oldest(&self) -> i64 {
        (self.written - self.capacity as i64).max(0)
    }

    /// Repart de zero (nouvel espace d'index : nouvelle instance de Stereo Tool).
    pub fn reset(&mut self) {
        self.written = 0;
    }

    /// Place d'une trame absolue dans l'anneau.
    fn slot(&self, index: i64) -> usize {
        (index & (self.capacity as i64 - 1)) as usize
    }

    pub fn append(&mut self, interleaved: &[f32]) {
        let mut rest = &interleaved[..interleaved.len() - interleaved.len() % self.channels];
        while !rest.is_empty() {
            let start = self.slot(self.written);
            let chunk = (rest.len() / self.channels).min(self.capacity - start);
            let (now, later) = rest.split_at(chunk * self.channels);
            self.buffer[start * self.channels..][..now.len()].copy_from_slice(now);
            self.written += chunk as i64;
            rest = later;
        }
    }

    /// Vrai si toute la plage [first, first + frames) est encore presente.
    pub fn contains(&self, first: i64, frames: usize) -> bool {
        first >= self.oldest() && first + frames as i64 <= self.written
    }

    /// Copie la plage demandee ; les trames absentes (avant le debut, deja ecrasees ou pas encore ecrites) sont mises a zero.
    pub fn read(&self, first: i64, destination: &mut [f32]) {
        let ch = self.channels;
        let frames = destination.len() / ch;
        let mut done = 0;
        while done < frames {
            let index = first + done as i64;
            if index < self.oldest() || index >= self.written {
                destination[done * ch..][..ch].fill(0.0);
                done += 1;
                continue;
            }
            let start = self.slot(index);
            let chunk = (frames - done).min(self.capacity - start).min((self.written - index) as usize);
            destination[done * ch..][..chunk * ch].copy_from_slice(&self.buffer[start * ch..][..chunk * ch]);
            done += chunk;
        }
    }
}
