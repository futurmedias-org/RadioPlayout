use std::time::{Duration, Instant};

use radio_audio::{AudioError, SpscRingBuffer};

#[test]
fn capacity_must_be_power_of_two() {
    assert!(matches!(SpscRingBuffer::<f32>::new(1000), Err(AudioError::InvalidArgument(_))));
    assert_eq!(SpscRingBuffer::<f32>::new(1024).unwrap().capacity(), 1024);
}

#[test]
fn write_then_read_preserves_order_across_wraparound() {
    let (mut writer, mut reader) = SpscRingBuffer::<i32>::new(8).unwrap().split();
    let mut read = [0; 5];
    for round in 0..50 {
        let chunk: [i32; 5] = std::array::from_fn(|i| round * 5 + i as i32);
        assert!(writer.try_write(&chunk));
        assert_eq!(reader.read(&mut read), 5);
        assert_eq!(read, chunk);
    }
}

#[test]
fn write_is_all_or_nothing_when_full() {
    let (mut writer, _reader) = SpscRingBuffer::<i32>::new(8).unwrap().split();
    assert!(writer.try_write(&[0; 6]));
    assert!(!writer.try_write(&[0; 3]));
    assert_eq!(writer.count(), 6);
    assert_eq!(writer.free_space(), 2);
    assert!(writer.try_write(&[0; 2]));
    assert_eq!(writer.free_space(), 0);
}

#[test]
fn read_returns_only_what_is_available() {
    let (mut writer, mut reader) = SpscRingBuffer::<i32>::new(16).unwrap().split();
    assert!(writer.try_write(&[1, 2, 3]));
    let mut dst = [0; 10];
    assert_eq!(reader.read(&mut dst), 3);
    assert_eq!(dst[..3], [1, 2, 3]);
    assert_eq!(reader.read(&mut dst), 0);
}

#[test]
fn clear_drops_what_was_published_and_the_ring_goes_on() {
    let (mut writer, mut reader) = SpscRingBuffer::<i32>::new(8).unwrap().split();
    assert!(writer.try_write(&[1; 7]));
    reader.clear();
    assert_eq!(writer.free_space(), 8);
    assert!(writer.try_write(&[2; 8]));
    let mut dst = [0; 8];
    assert_eq!(reader.read(&mut dst), 8);
    assert_eq!(dst, [2; 8]);
}

#[test]
fn concurrent_producer_consumer_never_corrupts_sequence() {
    let (mut writer, mut reader) = SpscRingBuffer::<u64>::new(1 << 12).unwrap().split();
    const TOTAL: u64 = 2_000_000;
    let limit = Instant::now() + Duration::from_secs(20);

    let producer = std::thread::spawn(move || {
        let mut n = 0;
        while n < TOTAL {
            let len = (TOTAL - n).min(97) as usize;
            let chunk: [u64; 97] = std::array::from_fn(|i| n + i as u64);
            if writer.try_write(&chunk[..len]) {
                n += len as u64;
            } else {
                assert!(Instant::now() < limit, "producteur bloque");
                std::thread::yield_now();
            }
        }
    });
    let consumer = std::thread::spawn(move || {
        let mut buf = [0u64; 131];
        let mut consumed = 0;
        while consumed < TOTAL {
            let got = reader.read(&mut buf);
            for (i, v) in buf[..got].iter().enumerate() {
                assert_eq!(*v, consumed + i as u64, "sequence corrompue");
            }
            consumed += got as u64;
            if got == 0 {
                assert!(Instant::now() < limit, "consommateur bloque");
                std::thread::yield_now();
            }
        }
        consumed
    });
    producer.join().unwrap();
    assert_eq!(consumer.join().unwrap(), TOTAL);
}
