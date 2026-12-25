//! Ce que la crate demande a Windows : les seuls appels au systeme. Rien ici ne s'execute sur une autre machine ; toute decision est prise
//! ailleurs, dans du code teste partout.

mod acm;
mod asio;
mod core_audio;
mod media_foundation;

use std::sync::Once;

use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::Threading::{AvSetMmThreadCharacteristicsW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::core::{Error, w};

pub(crate) use self::acm::codecs;
pub(crate) use self::asio::{asio_driver_names, open_asio_driver};
pub(crate) use self::core_audio::device_enumerator;
pub(crate) use self::media_foundation::open_media_file;

use crate::naudio::core_audio::DeviceError;

/// En .NET, tout thread a droit a COM d'office. Ici, il faut qu'un espace multithread existe dans le processus, et qu'il y reste.
fn keep_com_alive() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: sans condition. Le jeton n'est jamais rendu : l'espace vit autant que le processus.
        // Echec (Windows 7) : le premier appel COM le dira, avec son code.
        let _ = unsafe { CoIncrementMTAUsage() };
    });
}

impl From<Error> for DeviceError {
    fn from(error: Error) -> Self {
        DeviceError::from_code(error.code().0, &error.message())
    }
}

/// Met le thread audio appelant en priorite haute, classe « Pro Audio » de Windows.
pub(crate) fn boost_audio_thread() {
    // SAFETY: le pseudo-descripteur du thread courant est toujours valable.
    // Refus : on garde la priorite du thread.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    let mut task_index = 0;
    // SAFETY: nom statique et adresse locale. Windows rend la classe a la fin du thread.
    // MMCSS indisponible : on garde la priorite du thread.
    let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) };
}
