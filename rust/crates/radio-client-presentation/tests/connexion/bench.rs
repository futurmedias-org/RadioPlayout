//! Une antenne nue pour les tests de la liaison : le ViewModel, son horloge et ses dialogues, sans coquille ni demonstration.

use std::{path::Path, rc::Rc, sync::Arc, time::Duration};

use radio_client_core::{
    api::http_station_link::HttpStationLink,
    cartwall_store::JsonFileCartwallStore,
    client_session::{ClientSession, ClientSessionOptions},
};
use radio_client_presentation::{
    abstractions::off_thread,
    services::{CartwallRemote, ManualUiClock, SingleSkinManager, StubDialogService},
    session::StationAudio,
    view_models::{CartwallViewModel, MainViewModel},
};

use super::harness::{Scratch, TestDecoders, wait};

pub struct Bench {
    pub scratch: Scratch,
    pub clock: Rc<ManualUiClock>,
    pub vm: Rc<MainViewModel>,
    audio: Arc<StationAudio>,
}

impl Bench {
    pub fn new() -> Self {
        let (scratch, clock, dialogs) = (Scratch::new(), ManualUiClock::new(), Rc::new(StubDialogService::default()));
        let audio = StationAudio::create_software(Arc::new(TestDecoders)).unwrap();
        let layouts = Arc::new(JsonFileCartwallStore::new(scratch.dir().join("carts")).unwrap());
        let cartwall = CartwallViewModel::new(
            CartwallRemote::new(audio.cartwall.clone()),
            layouts,
            &*clock,
            dialogs.clone(),
            1,
            true,
        );
        let vm = MainViewModel::new(&*clock, dialogs, Rc::new(SingleSkinManager::default()), cartwall);
        Self { scratch, clock, vm, audio }
    }

    /// La session de cette antenne, heartbeat toutes les 50 ms.
    pub fn session(&self, link: &Arc<HttpStationLink>, station_id: i32) -> Arc<ClientSession> {
        let dir = self.dir();
        let mut options = ClientSessionOptions::new("poste-test", "Poste test", station_id, dir.join("cache"), dir.join("asrun.jsonl"));
        options.heartbeat = Duration::from_millis(50);
        Arc::new(ClientSession::new(link.clone(), options, None).unwrap())
    }

    pub fn dir(&self) -> &Path {
        self.scratch.dir()
    }
}

/// Fin de la session puis de la liaison.
pub fn close(session: &Arc<ClientSession>, link: &Arc<HttpStationLink>) {
    let (session, link) = (session.clone(), link.clone());
    wait(off_thread(async move {
        session.close().await;
        link.close().await;
    }));
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.audio.dispose();
    }
}
