# ADR-0004 — Lock-free SPSC rings, RT events republished to `Channel<T>`

**English** · [Français](0004-rings-spsc-et-pump-evenements.fr.md)

**Status**: accepted (2026-09-20)

**Decision**: every boundary to or from the audio thread is a `SpscRingBuffer<T>` (one producer, one consumer, monotonic indexes, no lock): samples
decoder→RT, commands control→RT, events RT→pump. A "pump" thread drains the event rings and writes to an unbounded `Channel<AudioEvent>`, consumed by
the UI or the server.

**Why not `Channel<T>` directly from the RT thread**: `UnboundedChannel<T>.TryWrite` allocates a segment every 32 elements and `BoundedChannel<T>`
takes a lock. Neither is acceptable in the callback. `Channel<T>` remains the public interface, exactly as requested, but it is fed outside RT.

**Segue on the audio thread**: the start of the next player is triggered in the current player's `RenderAdd`, with the exact offset within the block,
and the bus makes a second pass for the players already rendered in that block. Alternative rejected: a `SegueReached` event → automation → `Play()`
(driver-block precision plus command latency, no guaranteed gapless playback).
