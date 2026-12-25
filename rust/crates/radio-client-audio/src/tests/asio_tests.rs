use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

use radio_audio::{AudioApi, AudioBackend, AudioError, AudioOutput, AudioOutputSettings, AudioRenderCallback};

use super::alloc_counter::{HeapCalls, heap_calls};
use super::fakes::{FakeAsio, FakeDevices, Probe, settings};
use crate::NAudioBackend;
use crate::backends::AsioDrivers;
use crate::naudio::asio::MAX_OUTPUTS;

fn asio(device: Option<&str>) -> AudioOutputSettings {
    settings(AudioApi::Asio, device)
}

fn open(drivers: AsioDrivers, settings: &AudioOutputSettings, probe: Arc<Probe>) -> Result<Arc<dyn AudioOutput>, AudioError> {
    NAudioBackend::on(Arc::new(FakeDevices::default()), drivers).open_output(settings, probe)
}

/// Premier echantillon du canal, en entier 32 bits.
fn first(driver: &FakeAsio, channel: usize, half: usize) -> i32 {
    i32::from_le_bytes(*driver.buffer(channel, half).first_chunk().unwrap())
}

const HALF_SCALE: i32 = 1073741823;

#[test]
fn opening_creates_every_channel_buffer_then_disposing_gives_the_driver_back() {
    let (driver, drivers) = FakeAsio::default().install();
    let output = open(drivers, &asio(Some("ASIO:Carte")), Arc::default()).unwrap();
    assert_eq!(output.device_name(), "Carte");
    assert_eq!(output.effective_api(), AudioApi::Asio);
    assert_eq!(output.buffer_frames(), 512, "la latence annoncee par le pilote");
    assert_eq!(output.observed_callback_frames(), None);
    output.start().unwrap();
    output.start().unwrap();
    output.stop();
    output.dispose();
    assert!(matches!(output.start(), Err(AudioError::Disposed(_))));
    drop(output);
    assert_eq!(
        driver.take_log(),
        ["open", "create 10 x 256", "start", "stop", "stop", "dispose", "release"]
    );
}

#[test]
fn the_engine_fills_the_half_the_driver_asks_for_on_the_chosen_channels_only() {
    let (driver, drivers) = FakeAsio::default().install();
    let probe = Arc::new(Probe::default());
    let chosen = AudioOutputSettings {
        channel_offset: 4,
        ..asio(Some("asio:Carte"))
    };
    let output = open(drivers, &chosen, probe.clone()).unwrap();
    output.start().unwrap();
    driver.switch(1);
    assert_eq!(probe.last_frames.load(SeqCst), 256);
    for channel in 0..8 {
        let expected = if (4..6).contains(&channel) { HALF_SCALE } else { 0 };
        assert_eq!(
            (first(&driver, channel, 0), first(&driver, channel, 1)),
            (0, expected),
            "canal {channel}"
        );
    }
    assert_eq!(driver.ready.load(SeqCst), 2, "un essai a l'ouverture, puis un appel par bloc");
}

#[test]
fn a_driver_without_output_ready_is_not_told_about_it_again() {
    let fake = FakeAsio {
        knows_output_ready: false,
        ..FakeAsio::default()
    };
    let (driver, drivers) = fake.install();
    let _output = open(drivers, &asio(Some("asio:Carte")), Arc::default()).unwrap();
    driver.switch(0);
    assert_eq!(driver.ready.load(SeqCst), 1);
}

#[test]
fn the_driver_thread_never_touches_the_heap_and_a_panic_gives_silence() {
    let (driver, drivers) = FakeAsio::default().install();
    let probe = Arc::new(Probe::default());
    let _output = open(drivers, &asio(Some("asio:Carte")), probe.clone()).unwrap();
    driver.switch(0);
    let calls = heap_calls(|| {
        for i in 0..100 {
            driver.switch(i % 2);
        }
    });
    assert_eq!(calls, HeapCalls::default());
    assert_eq!(probe.count(), 101);
    probe.panics.store(true, SeqCst);
    driver.switch(0);
    assert_eq!((first(&driver, 0, 0), first(&driver, 0, 1)), (0, HALF_SCALE));
}

#[test]
fn the_sample_rate_is_set_only_when_it_differs_and_refused_when_unsupported() {
    let (driver, drivers) = FakeAsio::default().install();
    driver.sample_rate.store(44100, SeqCst);
    drop(open(drivers, &asio(Some("asio:Carte")), Arc::default()).unwrap());
    assert_eq!(driver.take_log()[..3], ["open", "rate 48000", "create 10 x 256"]);

    let fake = FakeAsio {
        supports: |rate| rate == 44100.0,
        ..FakeAsio::default()
    };
    let (driver, drivers) = fake.install();
    let error = open(drivers, &asio(Some("asio:Carte")), Arc::default()).err().unwrap();
    assert_eq!(error.to_string(), "SampleRate is not supported");
    assert_eq!(driver.take_log(), ["open", "dispose", "release"], "le pilote est rendu des l'echec");
}

#[test]
fn a_blank_device_takes_the_first_driver_and_errors_name_the_cause() {
    let (_, drivers) = FakeAsio::default().install();
    assert_eq!(open(drivers, &asio(None), Arc::default()).unwrap().device_name(), "Carte");

    let (_, drivers) = FakeAsio::default().install();
    let none = AsioDrivers {
        names: || Ok(Vec::new()),
        ..drivers
    };
    let error = open(none, &asio(Some("asio:")), Arc::default()).err().unwrap();
    assert_eq!(error.to_string(), "Aucun pilote ASIO installe.");

    let (_, drivers) = FakeAsio::default().install();
    let error = open(drivers, &asio(Some("asio:Absente")), Arc::default()).err().unwrap();
    assert_eq!(error.to_string(), "Driver Name Absente doesn't exist");

    let fake = FakeAsio {
        init_fails: true,
        ..FakeAsio::default()
    };
    let (_, drivers) = fake.install();
    let error = open(drivers, &asio(Some("asio:Carte")), Arc::default()).err().unwrap();
    assert_eq!(error.to_string(), "carte absente");

    let (_, drivers) = FakeAsio::default().install();
    let beyond = AudioOutputSettings {
        channel_offset: 7,
        ..asio(Some("asio:Carte"))
    };
    let error = open(drivers, &beyond, Arc::default()).err().unwrap();
    assert_eq!(
        error.to_string(),
        "Le pilote ASIO « Carte » n'a que 8 sorties : impossible de jouer sur les canaux 8-9."
    );

    let fake = FakeAsio {
        sample_type: 2,
        ..FakeAsio::default()
    };
    let (_, drivers) = fake.install();
    let error = open(drivers, &asio(Some("asio:Carte")), Arc::default()).err().unwrap();
    assert_eq!(error.to_string(), "ASIO Buffer Type Int32MSB is not yet supported.");
}

/// En C#, l'objet restait « en lecture » apres un refus : tous les departs suivants ne faisaient rien, sans erreur.
#[test]
fn a_refused_start_can_be_tried_again() {
    let (driver, drivers) = FakeAsio::default().install();
    let output = open(drivers, &asio(Some("asio:Carte")), Arc::default()).unwrap();
    driver.start_code.store(-999, SeqCst);
    let error = output.start().unwrap_err();
    assert_eq!(
        error.to_string(),
        "Error code [ASE_HWMalfunction] while calling ASIO method <start>, carte absente"
    );
    driver.start_code.store(0, SeqCst);
    driver.take_log();
    output.start().unwrap();
    assert_eq!(driver.take_log(), ["start"]);
}

#[test]
fn driver_messages_are_answered_like_naudio_and_a_reset_request_is_kept() {
    let (driver, drivers) = FakeAsio::default().install();
    let output = open(drivers, &asio(Some("asio:Carte")), Arc::default()).unwrap();
    assert!(!output.take_reset_request());
    assert_eq!(driver.message(1, 2), 1, "version du moteur : connue");
    assert_eq!(driver.message(1, 7), 0, "le reste : non");
    assert_eq!(driver.message(2, 0), 2);
    assert_eq!(driver.message(1, 3), 1, "reinitialisation : comprise (NAudio repondait non)");
    assert_eq!(driver.message(3, 0), 1, "reinitialisation acquittee");
    assert_eq!(driver.message(5, 0), 0);
    assert!(output.take_reset_request(), "la demande de reouverture est retenue");
    assert!(!output.take_reset_request(), "une seule fois");
    driver.message(3, 0);
    output.dispose();
    assert!(!output.take_reset_request());
}

#[test]
fn callbacks_of_a_disposed_output_are_harmless_and_its_place_is_reused() {
    let (driver, drivers) = FakeAsio::default().install();
    let probe = Arc::new(Probe::default());
    let output = open(drivers, &asio(Some("asio:Carte")), probe.clone()).unwrap();
    output.dispose();
    driver.switch(0);
    assert_eq!(probe.count(), 0);
    // Deux fois plus d'ouvertures que de places : chacune rend la sienne.
    for _ in 0..2 * MAX_OUTPUTS {
        let (_, drivers) = FakeAsio::default().install();
        drop(open(drivers, &asio(None), probe.clone() as Arc<Probe>).unwrap());
    }
}

#[test]
fn a_disposal_waits_for_the_callback_in_progress() {
    struct Slow(std::sync::atomic::AtomicBool);
    impl AudioRenderCallback for Slow {
        fn render(&self, _: &mut [f32], _: usize) {
            self.0.store(true, SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(50));
            self.0.store(false, SeqCst);
        }
    }
    let slow = Arc::new(Slow(false.into()));
    let (driver, drivers) = FakeAsio::default().install();
    let backend = NAudioBackend::on(Arc::new(FakeDevices::default()), drivers);
    let output = backend.open_output(&asio(None), slow.clone()).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| driver.switch(0));
        super::fakes::wait_until("callback en cours", || slow.0.load(SeqCst));
        output.dispose();
        assert!(!slow.0.load(SeqCst), "le callback est fini");
    });
}
