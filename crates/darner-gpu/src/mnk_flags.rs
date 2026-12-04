//! DarnerMNK live control feature toggles exposed to the F1 settings menu and HLE input.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

fn read_live_flag(flag: &AtomicU8, env: &str, default_on: bool) -> bool {
    match flag.load(Relaxed) {
        1 => false,
        2 => true,
        _ => {
            let on = if default_on {
                std::env::var_os(env).is_none_or(|v| v != "0")
            } else {
                std::env::var_os(env).is_some_and(|v| v == "1")
            };
            flag.store(if on { 2 } else { 1 }, Relaxed);
            on
        }
    }
}

fn write_live_flag(flag: &AtomicU8, on: bool) {
    flag.store(if on { 2 } else { 1 }, Relaxed);
}

/// `DARNER_LMB_MELEE` live flag (0 = uninitialized, 1 = off, 2 = on).
static LMB_MELEE_HIP: AtomicU8 = AtomicU8::new(0);
/// `DARNER_STEER_RAMP` live flag (0 = uninitialized, 1 = off, 2 = on).
static STEER_RAMP: AtomicU8 = AtomicU8::new(0);
/// `DARNER_WHEEL_TOGGLE` live flag (0 = uninitialized, 1 = off, 2 = on).
static WHEEL_TOGGLE: AtomicU8 = AtomicU8::new(0);

/// Whether on-foot hip-fire LMB also asserts `X` (melee) alongside `RT`.
pub fn lmb_melee_hip() -> bool {
    read_live_flag(&LMB_MELEE_HIP, "DARNER_LMB_MELEE", true)
}

/// Updates [`lmb_melee_hip`] live from the F1 settings menu.
pub fn set_lmb_melee_hip(on: bool) {
    write_live_flag(&LMB_MELEE_HIP, on);
}

/// Whether `A`/`D` steering ramps smoothly while driving (`DARNER_STEER_RAMP`).
pub fn steer_ramp() -> bool {
    read_live_flag(&STEER_RAMP, "DARNER_STEER_RAMP", true)
}

/// Updates [`steer_ramp`] live from the F1 settings menu.
pub fn set_steer_ramp(on: bool) {
    write_live_flag(&STEER_RAMP, on);
}

/// Whether `LB` (`Tab`) toggles the weapon wheel instead of requiring hold (`DARNER_WHEEL_TOGGLE`).
pub fn wheel_toggle() -> bool {
    read_live_flag(&WHEEL_TOGGLE, "DARNER_WHEEL_TOGGLE", false)
}

/// Updates [`wheel_toggle`] live from the F1 settings menu.
pub fn set_wheel_toggle(on: bool) {
    write_live_flag(&WHEEL_TOGGLE, on);
}
