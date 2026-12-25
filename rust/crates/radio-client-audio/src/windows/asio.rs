//! Pilotes ASIO : liste dans le registre, ouverture par COM.

use std::ffi::c_void;
use std::ptr::null_mut;

use radio_audio::AudioError;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Com::{CLSCTX, CLSCTX_INPROC_SERVER, CLSIDFromString};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::core::{Error, GUID, HRESULT, HSTRING, PWSTR, w};

use crate::naudio::asio::AsioDriver;
use crate::naudio::core_audio::DeviceError;

const ROOT: &str = r"SOFTWARE\ASIO";

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: cle ouverte par `open`, fermee ici seulement. Rien a faire d'un echec.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn registry_error(code: WIN32_ERROR) -> AudioError {
    DeviceError::from(Error::from_hresult(code.to_hresult())).into()
}

impl Key {
    /// `None` : la cle n'existe pas.
    fn open(path: &str) -> Result<Option<Key>, AudioError> {
        let mut key = HKEY::default();
        // SAFETY: le texte vit pendant l'appel ; `key` est locale.
        match unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(path), None, KEY_READ, &mut key) } {
            ERROR_SUCCESS => Ok(Some(Key(key))),
            ERROR_FILE_NOT_FOUND => Ok(None),
            code => Err(registry_error(code)),
        }
    }

    /// Nom de la sous-cle `index` ; `None` apres la derniere.
    fn child(&self, index: u32) -> Result<Option<String>, AudioError> {
        // 255 caracteres au plus, et le zero final.
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        // SAFETY: `length` donne la place de `name`, puis recoit la longueur ecrite.
        let code = unsafe { RegEnumKeyExW(self.0, index, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None) };
        match code {
            ERROR_SUCCESS => Ok(Some(String::from_utf16_lossy(&name[..length as usize]))),
            windows::Win32::Foundation::ERROR_NO_MORE_ITEMS => Ok(None),
            code => Err(registry_error(code)),
        }
    }

    fn class_id(&self) -> Result<String, AudioError> {
        let mut text = [0u16; 128];
        let mut bytes = size_of_val(&text) as u32;
        // SAFETY: `bytes` donne la place de `text` ; Windows y met un texte termine par un zero.
        let code = unsafe {
            RegGetValueW(
                self.0,
                None,
                w!("CLSID"),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        match code {
            ERROR_SUCCESS => {
                let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
                Ok(String::from_utf16_lossy(&text[..end]))
            }
            ERROR_MORE_DATA => Err(bad_class_id()),
            code => Err(registry_error(code)),
        }
    }
}

fn bad_class_id() -> AudioError {
    AudioError::InvalidOperation("Identifiant de pilote ASIO illisible dans le registre.".to_owned())
}

pub(crate) fn asio_driver_names() -> Result<Vec<String>, AudioError> {
    let Some(root) = Key::open(ROOT)? else { return Ok(Vec::new()) };
    let mut names = Vec::new();
    while let Some(name) = root.child(names.len() as u32)? {
        names.push(name);
    }
    Ok(names)
}

/// Le thread appelant doit etre en STA.
pub(crate) fn open_asio_driver(name: &str) -> Result<AsioDriver, AudioError> {
    let key =
        Key::open(&format!(r"{ROOT}\{name}"))?.ok_or_else(|| AudioError::InvalidArgument(format!("Driver Name {name} doesn't exist")))?;
    let text = key.class_id()?;
    let braced = format!("{{{}}}", text.trim().trim_start_matches('{').trim_end_matches('}'));
    // SAFETY: le texte vit pendant l'appel.
    let class = unsafe { CLSIDFromString(&HSTRING::from(braced)) }.map_err(|_| bad_class_id())?;

    // La fonction de la crate `windows` impose l'interface d'un type connu ; ici, c'est l'identifiant de classe qui sert d'interface.
    windows::core::link!("ole32.dll" "system" fn CoCreateInstance(class: *const GUID, outer: *mut c_void, context: CLSCTX, interface: *const GUID, object: *mut *mut c_void) -> HRESULT);
    let mut object = null_mut();
    // SAFETY: adresses locales, valables pendant l'appel.
    let code = unsafe { CoCreateInstance(&class, null_mut(), CLSCTX_INPROC_SERVER, &class, &mut object) };
    if code.0 != 0 || object.is_null() {
        return Err(AudioError::InvalidOperation(
            "Unable to instantiate ASIO. Check if STAThread is set".to_owned(),
        ));
    }
    // SAFETY: COM vient de rendre l'interface ASIO de ce pilote, avec une reference pour nous.
    Ok(unsafe { AsioDriver::from_raw(object) })
}
