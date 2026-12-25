use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use tokio::sync::Notify;

use super::threads::lock;

/// File bornee d'octets encodes : `Channel` borne en `DropOldest` de la version C#. L'ecrivain (thread de lecture de FFmpeg) n'attend jamais :
/// pleine, elle perd le bloc le plus ancien et le compte. Un seul lecteur, async.
pub(crate) struct ByteQueue {
    state: Mutex<State>,
    ready: Notify,
    capacity: usize,
    dropped: AtomicI64,
}

struct State {
    chunks: VecDeque<Vec<u8>>,
    completed: bool,
}

impl ByteQueue {
    pub fn new(capacity: usize) -> Self {
        ByteQueue {
            state: Mutex::new(State {
                chunks: VecDeque::new(),
                completed: false,
            }),
            ready: Notify::new(),
            capacity,
            dropped: AtomicI64::new(0),
        }
    }

    /// Blocs perdus parce que le reseau ne suivait plus.
    pub fn dropped(&self) -> i64 {
        self.dropped.load(Ordering::Acquire)
    }

    /// Ajoute un bloc ; sans effet une fois la file fermee.
    pub fn write(&self, chunk: Vec<u8>) {
        {
            let mut state = lock(&self.state);
            if state.completed {
                return;
            }
            if state.chunks.len() >= self.capacity {
                state.chunks.pop_front();
                self.dropped.fetch_add(1, Ordering::AcqRel);
            }
            state.chunks.push_back(chunk);
        }
        self.ready.notify_one();
    }

    pub fn try_read(&self) -> Option<Vec<u8>> {
        lock(&self.state).chunks.pop_front()
    }

    /// Attend qu'il y ait a lire ; faux si la file est fermee et vide.
    pub async fn wait_to_read(&self) -> bool {
        loop {
            {
                let state = lock(&self.state);
                if !state.chunks.is_empty() {
                    return true;
                }
                if state.completed {
                    return false;
                }
            }
            self.ready.notified().await;
        }
    }

    /// Prochain bloc ; `None` quand la file est fermee et vide.
    pub async fn read(&self) -> Option<Vec<u8>> {
        while self.wait_to_read().await {
            if let Some(chunk) = self.try_read() {
                return Some(chunk);
            }
        }
        None
    }

    pub fn complete(&self) {
        lock(&self.state).completed = true;
        self.ready.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::ByteQueue;

    #[tokio::test]
    async fn a_full_queue_drops_its_oldest_block_and_a_closed_one_empties_first() {
        let queue = ByteQueue::new(2);
        for i in 0..3u8 {
            queue.write(vec![i]);
        }
        assert_eq!(queue.dropped(), 1);
        queue.complete();
        queue.write(vec![9]);
        assert_eq!(queue.read().await, Some(vec![1]));
        assert_eq!(queue.read().await, Some(vec![2]));
        assert_eq!(queue.read().await, None);
        assert_eq!(queue.dropped(), 1);
    }
}
