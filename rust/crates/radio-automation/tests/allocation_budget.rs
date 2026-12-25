//! Garde-fou d'endurance : le serveur a l'antenne avec une grosse playlist ne doit pas allouer des dizaines de Mo par seconde (mesure jalon 8 sur la version C# : ramasse-miettes serveur,
//! memoire qui gonfle). On mesure le debit d'allocation du processus pendant que l'automation joue avec 400 elements en attente.
//!
//! Le compteur est global au processus : ce binaire n'a qu'un test.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use radio_automation::PlayoutMode;

use common::{Studio, options, sleep_ms};

struct Counting;

static ALLOCATED: AtomicU64 = AtomicU64::new(0);

#[global_allocator]
static ALLOCATOR: Counting = Counting;

// SAFETY: tout est delegue a `System` avec les memes arguments ; le comptage est une addition atomique, sans allocation.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size() as u64, Ordering::Relaxed);
        // SAFETY: contrat de `alloc` transmis tel quel.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: contrat de `dealloc` transmis tel quel.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[test]
fn automation_with_400_pending_entries_allocates_less_than_2_mb_per_second() {
    let studio = Studio::new();
    for _ in 0..400 {
        studio.add(4.0);
    }
    let tap = studio.bus.add_tap("enc", 4.0).unwrap();
    let engine = studio.engine(PlayoutMode::Auto, options(3));
    engine.start().unwrap();
    engine.play_next();
    let mut sink = vec![0f32; 9600];
    sleep_ms(1000); // regime etabli
    let before = ALLOCATED.load(Ordering::Relaxed);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(6) {
        tap.read(&mut sink);
        sleep_ms(20);
    }
    let bytes = ALLOCATED.load(Ordering::Relaxed) - before;
    let mb_per_second = bytes as f64 / 1_048_576.0 / start.elapsed().as_secs_f64();
    println!("Allocation : {mb_per_second:.2} Mo/s pendant la lecture");
    assert!(engine.current().is_some(), "l'automation joue pendant la mesure");
    assert!(mb_per_second < 2.0, "{mb_per_second:.2} Mo/s");
}
