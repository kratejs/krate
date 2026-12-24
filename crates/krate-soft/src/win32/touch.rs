//! What Windows tells of a finger or a pen.
#![allow(unsafe_code)]

use krate_doc::{Contact, ContactPhase};
use windows::Win32::UI::Input::Pointer::{
    GetPointerPenInfo, GetPointerTouchInfo, GetPointerType, POINTER_FLAG_CANCELED,
    POINTER_FLAG_PRIMARY, POINTER_INFO, POINTER_PEN_INFO, POINTER_TOUCH_INFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    PEN_MASK_PRESSURE, PT_PEN, PT_TOUCH, POINTER_INPUT_TYPE, TOUCH_MASK_PRESSURE,
    WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERUP,
};

use super::math;

/// The contact of a pointer message and where it is on the screen. Nothing for a
/// mouse or a touchpad, and nothing for a pen that only hovers.
pub fn read(id: u32, message: u32) -> Option<(Contact, (i32, i32))> {
    let mut kind = POINTER_INPUT_TYPE::default();
    // SAFETY: each structure is written by the call that fills it.
    unsafe { GetPointerType(id, &raw mut kind) }.ok()?;
    let (info, pen, pressure, tilt): (POINTER_INFO, bool, _, _) = if kind == PT_TOUCH {
        let mut touch = POINTER_TOUCH_INFO::default();
        // SAFETY: as above.
        unsafe { GetPointerTouchInfo(id, &raw mut touch) }.ok()?;
        let has = touch.touchMask & TOUCH_MASK_PRESSURE != 0;
        let pressure = math::pressure(touch.pressure, has);
        (touch.pointerInfo, false, pressure, (0, 0))
    } else if kind == PT_PEN {
        let mut pen = POINTER_PEN_INFO::default();
        // SAFETY: as above.
        unsafe { GetPointerPenInfo(id, &raw mut pen) }.ok()?;
        let has = pen.penMask & PEN_MASK_PRESSURE != 0;
        let lean = |v: i32| v.clamp(-90, 90) as i8;
        let tilt = (lean(pen.tiltX), lean(pen.tiltY));
        let pressure = math::pressure(pen.pressure, has);
        (pen.pointerInfo, true, pressure, tilt)
    } else {
        return None;
    };
    let phase = match message {
        WM_POINTERCAPTURECHANGED => ContactPhase::Cancel,
        _ if info.pointerFlags.contains(POINTER_FLAG_CANCELED) => ContactPhase::Cancel,
        WM_POINTERDOWN => ContactPhase::Down,
        WM_POINTERUP => ContactPhase::Up,
        // Updates of a pen that is not on the screen are for the mouse.
        _ if pressure > 0.0 => ContactPhase::Move,
        _ => return None,
    };
    let contact = Contact {
        id,
        pen,
        phase,
        pressure,
        tilt,
        primary: info.pointerFlags.contains(POINTER_FLAG_PRIMARY),
    };
    let at = info.ptPixelLocation;
    Some((contact, (at.x, at.y)))
}
