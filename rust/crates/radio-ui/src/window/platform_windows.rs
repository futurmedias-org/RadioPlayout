//! Les appels a Windows. Ils ne sont verifies que par le compilateur sur les autres systemes.

use windows::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO},
    UI::{
        Input::KeyboardAndMouse::{MAPVK_VSC_TO_VK_EX, MapVirtualKeyW},
        WindowsAndMessaging::GetCursorPos,
    },
};
use winit::{
    event::KeyEvent,
    monitor::MonitorHandle,
    platform::{scancode::PhysicalKeyExtScancode, windows::MonitorHandleExtWindows},
    window::Window,
};

use super::{PixelRect, whole};
use crate::input::Key;

pub fn work_area(monitor: &MonitorHandle) -> PixelRect {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    let handle = HMONITOR(monitor.hmonitor() as _);
    // SAFETY: `info` est une `MONITORINFO` valide dont `cbSize` donne la taille ; un ecran debranche entre-temps fait echouer l'appel, sans plus.
    let is_known = unsafe { GetMonitorInfoW(handle, &raw mut info) }.as_bool();
    if !is_known {
        return whole(monitor);
    }
    let area = info.rcWork;
    PixelRect {
        x: area.left,
        y: area.top,
        width: area.right - area.left,
        height: area.bottom - area.top,
    }
}

/// Les codes `VK_OEM_*` : seules touches dont ni le nom ni la place ne donnent le nom d'Avalonia.
pub fn key(event: &KeyEvent) -> Option<Key> {
    let scancode = event.physical_key.to_scancode()?;
    // SAFETY: l'appel ne lit que ses deux nombres ; un code inconnu rend 0.
    let code = unsafe { MapVirtualKeyW(scancode, MAPVK_VSC_TO_VK_EX) };
    Some(match code {
        0xBA => Key::OemSemicolon,
        0xBB => Key::OemPlus,
        0xBC => Key::OemComma,
        0xBD => Key::OemMinus,
        0xBE => Key::OemPeriod,
        0xBF => Key::OemQuestion,
        0xC0 => Key::OemTilde,
        0xDB => Key::OemOpenBrackets,
        0xDC => Key::OemPipe,
        0xDD => Key::OemCloseBrackets,
        0xDE => Key::OemQuotes,
        0xDF => Key::Oem8,
        0xE2 => Key::OemBackslash,
        _ => return None,
    })
}

pub fn pointer_in(window: &Window) -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: `point` est un `POINT` valide, que l'appel remplit.
    unsafe { GetCursorPos(&raw mut point) }.ok()?;
    let corner = window.inner_position().ok()?;
    Some((point.x - corner.x, point.y - corner.y))
}
