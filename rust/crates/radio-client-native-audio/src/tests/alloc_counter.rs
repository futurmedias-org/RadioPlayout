//! Allocateur qui compte, thread par thread : la preuve que le chemin temps reel n'alloue pas (`GC.GetAllocatedBytesForCurrentThread` de la
//! version C#). Il compte aussi les liberations, que le ramasse-miettes cachait et que Rust ferait sur place.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static HEAP_CALLS: Cell<HeapCalls> = const { Cell::new(HeapCalls { allocations: 0, frees: 0 }) };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HeapCalls {
    pub(crate) allocations: u64,
    pub(crate) frees: u64,
}

struct Counting;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn count(allocations: u64, frees: u64) {
    // `try_with` : un thread qui se termine peut encore liberer apres la destruction de ses variables.
    let _ = HEAP_CALLS.try_with(|calls| {
        let c = calls.get();
        calls.set(HeapCalls {
            allocations: c.allocations + allocations,
            frees: c.frees + frees,
        });
    });
}

// SAFETY: tout est delegue a `System` avec les memes arguments ; le comptage passe par une variable de thread initialisee a la compilation,
// donc sans allocation.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(1, 0);
        // SAFETY: contrat de `alloc` transmis tel quel.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(1, 0);
        // SAFETY: contrat de `alloc_zeroed` transmis tel quel.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(1, 1);
        // SAFETY: contrat de `realloc` transmis tel quel.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(0, 1);
        // SAFETY: contrat de `dealloc` transmis tel quel.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// Appels au tas faits par ce thread depuis sa naissance.
pub(crate) fn heap_total() -> HeapCalls {
    HEAP_CALLS.get()
}

/// Appels au tas faits par ce thread pendant `body`.
pub(crate) fn heap_calls(body: impl FnOnce()) -> HeapCalls {
    let before = HEAP_CALLS.get();
    body();
    let after = HEAP_CALLS.get();
    HeapCalls {
        allocations: after.allocations - before.allocations,
        frees: after.frees - before.frees,
    }
}

#[test]
fn the_counter_sees_allocations_and_frees_of_this_thread_only() {
    let calls = heap_calls(|| {
        drop(std::hint::black_box(Box::new(1u64)));
    });
    assert_eq!(calls, HeapCalls { allocations: 1, frees: 1 });
    let thread = std::thread::spawn(|| std::hint::black_box(vec![0u8; 4096]).len());
    let calls = heap_calls(|| while !thread.is_finished() {});
    assert_eq!(calls, HeapCalls::default(), "les autres threads ne comptent pas");
}
