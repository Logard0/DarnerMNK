//! [DarnerMNK] Isolated PC keyboard/mouse layer: combos, hold pulses, seat context
//! keys, smooth car steering ramp, wheel toggle, driver RMB hold-to-aim pulses,
//! LMB hip melee, `bindings.ini` auto-migration, and zero-alloc `KeyBits`.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use darner_core::pad::{PadControl, fallback_key};

use super::{
    Controls, FALLBACK_BUTTONS, KeyState, LEFT, LEFT_SHOULDER, LEFT_STICK, PadState, RIGHT,
    RIGHT_SHOULDER, RIGHT_STICK, SWALLOW_LMB, SWALLOW_MMB, SWALLOW_RMB, UP, DOWN, VehicleSeat, X,
    A, B, bindings_only, controls, lock, mouse_captured, pad_key, scale_key_sticks_with_menu,
};
#[cfg(windows)]
use super::{mnk, native_mouse_enabled, scale_key_sticks_live};

/// Single-key shortcuts that assert multiple gamepad buttons and/or triggers at once:
/// `(name, buttons_mask, left_trigger, right_trigger)`.
#[cfg(windows)]
pub(super) const COMBOS: &[(&str, u32, bool, bool)] = &[
    ("Focus", LEFT_STICK | RIGHT_STICK, false, false),
    ("AimZoom", RIGHT_STICK, true, false),
    ("ScopeZoomIn", UP, true, false),
    ("ScopeZoomOut", DOWN, true, false),
    ("SwitchShoulder", LEFT, true, false),
    ("FlipVehicle", LEFT_STICK | X, false, false),
];

/// Single-tap shortcuts that hold a gamepad button for [`HOLD_PULSE_MS`].
#[cfg(windows)]
pub(super) const HOLDS: &[(&str, u32)] = &[
    ("QuickApp", UP),
    ("QuickThrow", RIGHT_SHOULDER),
    ("PartnerMenu", RIGHT),
    ("VehicleMenu", LEFT),
    ("QuickNav", DOWN),
];

const HOLD_PULSE_MS: u64 = 550;

#[cfg(windows)]
const SHIPPED_BINDINGS: &str = include_str!("../../../../bindings.ini");
#[cfg(windows)]
const SHIPPED_BINDINGS_MARKER: &str = "# DarnerMNK-Layout = 1";

#[cfg(windows)]
pub(super) fn mark_rebound(mask: &mut [bool; 256], vk: u8) {
    mask[usize::from(vk)] = true;
    match vk {
        0x10 => {
            mask[0xA0] = true;
            mask[0xA1] = true;
        }
        0x11 => {
            mask[0xA2] = true;
            mask[0xA3] = true;
        }
        0x12 => {
            mask[0xA4] = true;
            mask[0xA5] = true;
        }
        _ => {}
    }
}

#[cfg(windows)]
pub(super) fn ensure_bindings_file(file: &std::path::Path) {
    if !file.exists() {
        if let Some(dir) = file.parent()
            && !dir.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, SHIPPED_BINDINGS);
        return;
    }
    if let Ok(existing) = std::fs::read_to_string(file)
        && !existing.lines().any(|l| l.trim() == SHIPPED_BINDINGS_MARKER)
    {
        if !existing.trim().is_empty() {
            let _ = std::fs::write(file.with_extension("ini.bak"), existing.as_bytes());
        }
        let _ = std::fs::write(file, SHIPPED_BINDINGS);
    }
}

#[cfg(windows)]
pub(super) fn default_bindings_path() -> Option<std::path::PathBuf> {
    if cfg!(test) || std::env::var_os("DARNER_MNK").is_some_and(|v| v == "0") {
        return None;
    }
    let dir = std::env::var_os("DARNER_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(|local| std::path::PathBuf::from(local).join("darner"))
        })?;
    let file = dir.join("bindings.ini");
    ensure_bindings_file(&file);
    Some(file)
}

#[cfg(windows)]
pub(super) fn load_bindings_text() -> Option<Result<String, String>> {
    if let Some(file) = std::env::var_os("DARNER_MNK_BINDINGS") {
        Some(std::fs::read_to_string(file).map_err(|e| e.to_string()))
    } else if let Some(file) = default_bindings_path() {
        Some(std::fs::read_to_string(file).or_else(|_| Ok(SHIPPED_BINDINGS.to_owned())))
    } else if !cfg!(test) && std::env::var_os("DARNER_MNK").is_none_or(|v| v != "0") {
        Some(Ok(SHIPPED_BINDINGS.to_owned()))
    } else {
        None
    }
}

struct HoldPulses {
    was_down: [bool; 256],
    until: [(u32, u64); 5],
}

impl Default for HoldPulses {
    fn default() -> Self {
        Self {
            was_down: [false; 256],
            until: [
                (RIGHT_SHOULDER, 0),
                (RIGHT, 0),
                (LEFT, 0),
                (DOWN, 0),
                (UP, 0),
            ],
        }
    }
}

fn step_hold_pulses(
    state: &mut HoldPulses,
    now_ms: u64,
    holds: &[(u8, u32)],
    mut is_held: impl FnMut(u8) -> bool,
) -> u32 {
    let mut now_down = [false; 256];
    let mut held_bits = 0u32;
    for &(vk, bit) in holds {
        let down = is_held(vk);
        now_down[usize::from(vk)] |= down;
        if down {
            held_bits |= bit;
        }
        if down && !state.was_down[usize::from(vk)] {
            for (slot_bit, until_ms) in &mut state.until {
                if *slot_bit == bit {
                    *until_ms = now_ms.saturating_add(HOLD_PULSE_MS);
                }
            }
        }
    }
    for &(vk, _) in holds {
        state.was_down[usize::from(vk)] = now_down[usize::from(vk)];
    }
    let pulsed_bits = state
        .until
        .iter()
        .filter(|(_, until_ms)| now_ms < *until_ms)
        .fold(0, |acc, &(bit, _)| acc | bit);
    held_bits | pulsed_bits
}

fn hold_pulses() -> &'static Mutex<HoldPulses> {
    static PULSES: OnceLock<Mutex<HoldPulses>> = OnceLock::new();
    PULSES.get_or_init(Default::default)
}

pub(crate) fn clear_hold_pulses() {
    *hold_pulses().lock().unwrap_or_else(|e| e.into_inner()) = HoldPulses::default();
}

pub(crate) fn poll_hold_pulses(holds: &[(u8, u32)], is_held: impl FnMut(u8) -> bool) -> u32 {
    if holds.is_empty() {
        return 0;
    }
    static START: OnceLock<Instant> = OnceLock::new();
    let now_ms = Instant::now()
        .duration_since(*START.get_or_init(Instant::now))
        .as_millis() as u64
        + 1;
    let mut guard = hold_pulses().lock().unwrap_or_else(|e| e.into_inner());
    step_hold_pulses(&mut guard, now_ms, holds, is_held)
}

/// 256-bit virtual-key membership bitset for O(1) lookups on the 8 ms poll path.
#[derive(Default, Clone, Copy)]
pub(super) struct KeyBits([u64; 4]);

impl KeyBits {
    #[inline]
    pub(super) fn set(&mut self, vk: u8) {
        self.0[usize::from(vk >> 6)] |= 1u64 << (vk & 63);
    }

    #[inline]
    pub(super) fn set_with_generic_mod(&mut self, vk: u8) {
        self.set(vk);
        match vk {
            0xA0 | 0xA1 => self.set(0x10),
            0xA2 | 0xA3 => self.set(0x11),
            0xA4 | 0xA5 => self.set(0x12),
            _ => {}
        }
    }

    #[inline]
    pub(super) fn has(&self, vk: u8) -> bool {
        (self.0[usize::from(vk >> 6)] & (1u64 << (vk & 63))) != 0
    }
}

/// Whether a bound virtual key `bound_vk` (including generic modifiers
/// `0x10` Shift, `0x11` Ctrl, `0x12` Alt from `bindings.ini`) matches a
/// device virtual key `vk` (`0xA0`..=`0xA5` as `keys()` reports them).
pub(super) fn modifier_matches(bound_vk: u8, vk: u8) -> bool {
    match bound_vk {
        0x10 => matches!(vk, 0x10 | 0xA0 | 0xA1),
        0x11 => matches!(vk, 0x11 | 0xA2 | 0xA3),
        0x12 => matches!(vk, 0x12 | 0xA4 | 0xA5),
        _ => bound_vk == vk,
    }
}

fn step_steer_ramp(cur: f32, target: f32, dt_s: f32) -> f32 {
    let dt = dt_s.clamp(0.0, 0.25);
    let rate = if target == 0.0 || (cur != 0.0 && target.signum() != cur.signum()) {
        1.0 / 0.07
    } else {
        1.0 / 0.14
    };
    let max_delta = rate * dt;
    let delta = (target - cur).clamp(-max_delta, max_delta);
    (cur + delta).clamp(-1.0, 1.0)
}

#[cfg(windows)]
fn step_wheel_toggle(
    toggled: &mut bool,
    prev_lb: &mut bool,
    prev_lmb: &mut bool,
    lb_now: bool,
    lmb_now: bool,
    esc_now: bool,
    wheel_active: bool,
) -> bool {
    if esc_now {
        *toggled = false;
    }
    if lb_now && !*prev_lb {
        *toggled = !*toggled;
    }
    if *toggled && wheel_active && !lmb_now && *prev_lmb {
        *toggled = false;
    }
    *prev_lb = lb_now;
    *prev_lmb = lmb_now;
    *toggled
}

#[cfg(windows)]
pub(super) fn seat_claims_key(b: &mnk::Bindings, seat: VehicleSeat, vk: u8) -> bool {
    let matches_any = |keys: &[u8]| keys.iter().any(|&k| modifier_matches(k, vk) || modifier_matches(vk, k));
    match seat {
        VehicleSeat::Driver => {
            matches_any(&b.car_horn)
                || matches_any(&b.car_headlights)
                || matches!(vk, 0x10 | 0xA0 | 0xA1)
        }
        VehicleSeat::AircraftPilot => {
            matches_any(&b.air_rudder_left)
                || matches_any(&b.air_rudder_right)
                || matches_any(&b.air_landing_gear)
        }
        VehicleSeat::None | VehicleSeat::Passenger => false,
    }
}

#[cfg(windows)]
pub(super) fn seat_context_buttons(
    b: Option<&mnk::Bindings>,
    seat: VehicleSeat,
    switch_char_held: bool,
    held: impl Fn(u8) -> bool,
) -> u32 {
    let mut buttons = 0u32;
    if switch_char_held {
        buttons |= if seat == VehicleSeat::None { RIGHT | RIGHT_SHOULDER } else { RIGHT | A };
    }
    let any = |keys: &[u8]| keys.iter().copied().any(&held);
    match seat {
        VehicleSeat::Driver => {
            let horn = b.map_or(&b"E"[..], |b| &b.car_horn);
            let lights = b.map_or(&b"H"[..], |b| &b.car_headlights);
            if any(horn) {
                buttons |= LEFT_STICK;
            }
            if any(lights) {
                buttons |= B;
            }
        }
        VehicleSeat::AircraftPilot => {
            let rudder_l = b.map_or(&b"Q"[..], |b| &b.air_rudder_left);
            let rudder_r = b.map_or(&b"E"[..], |b| &b.air_rudder_right);
            let gear = b.map_or(&b"G"[..], |b| &b.air_landing_gear);
            if any(rudder_l) {
                buttons |= X;
            }
            if any(rudder_r) {
                buttons |= B;
            }
            if any(gear) {
                buttons |= LEFT_STICK;
            }
        }
        VehicleSeat::None | VehicleSeat::Passenger => {}
    }
    buttons
}

#[cfg(windows)]
pub(super) fn trigger_axis(keys: &[u8], driving: bool, held: impl Fn(u8) -> bool) -> f32 {
    if keys
        .iter()
        .copied()
        .any(|vk| !(driving && matches!(vk, 1 | 2)) && held(vk))
    {
        1.0
    } else {
        0.0
    }
}

#[cfg(windows)]
pub(super) fn eval_combos(
    b: &mnk::Bindings,
    seat: VehicleSeat,
    lt_axis: f32,
    held: impl Fn(u8) -> bool + Copy,
) -> (u32, f32, f32) {
    let aim_held = held(2) || lt_axis > 0.0;
    let mut buttons = 0u32;
    let mut combo_lt = 0.0_f32;
    let mut combo_rt = 0.0_f32;
    for &(vk, bit, lt, rt) in &b.combos {
        if seat == VehicleSeat::Driver && lt {
            continue;
        }
        if seat_claims_key(b, seat, vk) {
            continue;
        }
        if matches!(vk, mnk::WHEEL_UP | mnk::WHEEL_DOWN) && lt && !aim_held {
            continue;
        }
        if held(vk) {
            if lt {
                combo_lt = 1.0;
            }
            if rt {
                combo_rt = 1.0;
            }
            buttons |= bit;
        }
    }
    let switch_char_held = b.switch_char.iter().copied().any(held);
    buttons |= seat_context_buttons(Some(b), seat, switch_char_held, held);
    (buttons, combo_lt, combo_rt)
}

#[cfg(windows)]
fn mouse_mask_allowed(
    f1_open: bool,
    captured: bool,
    in_menu: bool,
    map_active: bool,
    wheel_active: bool,
    gamepad_only: bool,
) -> bool {
    !f1_open && captured && !in_menu && !map_active && !wheel_active && !gamepad_only
}

#[cfg(windows)]
fn apply_wheel_toggle(
    driving: bool,
    f1_open: bool,
    in_menu: bool,
    map_active: bool,
    wheel_active: bool,
    lb_now: bool,
    esc_now: bool,
) -> bool {
    static WHEEL_TOGGLE_STATE: Mutex<(bool, bool, bool)> = Mutex::new((false, false, false));
    let mut wt = lock(&WHEEL_TOGGLE_STATE);
    if !driving && darner_gpu::wheel_toggle() && !f1_open && !in_menu && !map_active {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
        // Read physical LMB directly while captured: `mouse_mask` is zeroed during `wheel_active`.
        let lmb_now = mouse_captured()
            && !SWALLOW_LMB.load(Ordering::Relaxed)
            // SAFETY: queries async LMB state for click-to-close wheel toggle.
            && unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON)) } < 0;
        let (ref mut toggled, ref mut prev_lb, ref mut prev_lmb) = *wt;
        step_wheel_toggle(toggled, prev_lb, prev_lmb, lb_now, lmb_now, esc_now, wheel_active)
    } else {
        *wt = (false, false, false);
        false
    }
}

fn apply_steer_ramp(driving: bool, raw_left_x: f32) -> f32 {
    static STEER_RAMP_STATE: Mutex<(f32, Option<Instant>)> = Mutex::new((0.0, None));
    let mut st = lock(&STEER_RAMP_STATE);
    if !cfg!(test) && driving && darner_gpu::steer_ramp() {
        let now = Instant::now();
        let dt_s = st.1.map_or(0.008, |last| now.duration_since(last).as_secs_f32());
        let next = step_steer_ramp(st.0, raw_left_x, dt_s);
        *st = (next, Some(now));
        next
    } else {
        *st = (0.0, None);
        raw_left_x
    }
}

#[cfg(windows)]
fn bound_only_pad_inner(
    b: &mnk::Bindings,
    seat: VehicleSeat,
    allow_holds: bool,
    held: impl Fn(u8) -> bool + Copy,
) -> PadState {
    let driving = seat == VehicleSeat::Driver;
    let axis = |i: usize| -> f32 { if b.axes[i].iter().copied().any(held) { 1.0 } else { 0.0 } };
    let lt_axis = trigger_axis(&b.axes[0], driving, held);
    let rt_axis = trigger_axis(&b.axes[1], driving, held);
    let mut buttons = b.buttons.iter().fold(0, |all, &(vk, bit)| {
        if !seat_claims_key(b, seat, vk) && held(vk) { all | bit } else { all }
    });
    let (combo_buttons, combo_lt, combo_rt) = eval_combos(b, seat, lt_axis, held);
    buttons |= combo_buttons;
    if allow_holds {
        buttons |= poll_hold_pulses(&b.holds, |vk| !seat_claims_key(b, seat, vk) && held(vk));
    }
    let lt = lt_axis.max(combo_lt);
    let rt = rt_axis.max(combo_rt);
    let (left_x, up, down) = (axis(3) - axis(2), axis(5), axis(4));
    let (left_trigger, right_trigger, left_y) = if driving {
        let pitch_up = if held(0xA0) { 1.0 } else { 0.0 };
        let pitch_down = if held(0xA2) { 1.0 } else { 0.0 };
        (lt.max(down), rt.max(up), pitch_up - pitch_down)
    } else {
        (lt, rt, up - down)
    };
    PadState {
        buttons,
        left_trigger,
        right_trigger,
        left_x,
        left_y,
        right_x: axis(7) - axis(6),
        right_y: axis(9) - axis(8),
    }
}

pub(super) fn fallback_for_seat(keys: &[KeyState], seat: VehicleSeat) -> PadState {
    #[cfg(windows)]
    if !native_mouse_enabled() && let Some(state) = mnk::sample() {
        return scale_key_sticks_live(state, false);
    }
    let driving = seat == VehicleSeat::Driver;
    #[cfg(windows)]
    let bindings = if cfg!(test) { None } else { mnk::snapshot() };
    #[cfg(windows)]
    let (f1_open, in_menu, map_active, wheel_active) = if !cfg!(test) {
        (
            darner_gpu::SETTINGS_MENU_OPEN.load(Ordering::Relaxed),
            crate::mousehook::is_menu_or_paused(),
            crate::mousehook::is_map_active(),
            crate::mousehook::is_radial_wheel_active(),
        )
    } else {
        (false, false, false, false)
    };
    #[cfg(not(windows))]
    let in_menu = false;
    #[cfg(windows)]
    let allow_mouse = !cfg!(test)
        && bindings.is_some()
        && mouse_mask_allowed(
            f1_open,
            mouse_captured(),
            in_menu,
            map_active,
            wheel_active,
            matches!(controls(), Controls::Gamepad | Controls::DualSense),
        );
    #[cfg(windows)]
    let wheel_key = if !cfg!(test) && bindings.is_some() {
        if !allow_mouse {
            mnk::clear_wheel();
            None
        } else {
            mnk::poll_wheel_key()
        }
    } else {
        None
    };
    #[cfg(windows)]
    let mouse_mask: u8 = if allow_mouse {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        let sw_lmb = SWALLOW_LMB.load(Ordering::Relaxed);
        let sw_rmb = SWALLOW_RMB.load(Ordering::Relaxed);
        let sw_mmb = SWALLOW_MMB.load(Ordering::Relaxed);
        let mut mask = 0u8;
        for vk in [1u8, 2, 4, 5, 6] {
            if (vk == 1 && sw_lmb) || (vk == 2 && sw_rmb) || (vk == 4 && sw_mmb) {
                continue;
            }
            // SAFETY: queries async mouse-button state for a bound mouse VK.
            if unsafe { GetAsyncKeyState(i32::from(vk)) } < 0 {
                mask |= 1 << vk;
            }
        }
        mask
    } else {
        0
    };
    let mut pad_bits = KeyBits::default();
    let mut held_bits = KeyBits::default();
    for k in keys {
        let pk = pad_key(k);
        pad_bits.set(pk);
        held_bits.set_with_generic_mod(pk);
        held_bits.set_with_generic_mod(k.virtual_key);
    }
    #[cfg(windows)]
    if let Some(wvk) = wheel_key {
        held_bits.set(wvk);
    }
    #[cfg(windows)]
    if mouse_mask != 0 {
        for vk in [1u8, 2, 4, 5, 6] {
            if (mouse_mask & (1 << vk)) != 0 {
                held_bits.set(vk);
            }
        }
    }
    let on_key = |vk: u8| -> f32 { if pad_bits.has(vk) { 1.0 } else { 0.0 } };
    let on = |control| on_key(fallback_key(control));
    let key_or_mouse_held = |vk: u8| -> bool { held_bits.has(vk) };
    #[cfg(windows)]
    if bindings_only() && let Some(b) = &bindings {
        let suppress_holds = !cfg!(test) && (f1_open || in_menu || map_active);
        let mut pad = bound_only_pad_inner(b, seat, !suppress_holds, key_or_mouse_held);
        if !cfg!(test) {
            if suppress_holds {
                clear_hold_pulses();
            }
            if apply_wheel_toggle(
                driving,
                f1_open,
                in_menu,
                map_active,
                wheel_active,
                (pad.buttons & LEFT_SHOULDER) != 0,
                key_or_mouse_held(0x1B),
            ) {
                pad.buttons |= LEFT_SHOULDER;
            }
            pad.left_x = apply_steer_ramp(driving, pad.left_x);
        }
        return scale_key_sticks_with_menu(pad, in_menu, true);
    }
    let axis = |idx: usize, fallback_control: PadControl| -> f32 {
        #[cfg(windows)]
        if let Some(b) = &bindings {
            return if b.axes[idx].iter().copied().any(key_or_mouse_held) {
                1.0
            } else {
                0.0
            };
        }
        let _ = idx;
        on(fallback_control)
    };
    let rebound = |vk: u8| -> bool {
        #[cfg(windows)]
        if let Some(b) = &bindings {
            return b.is_rebound(vk);
        }
        let _ = vk;
        false
    };
    let seat_claimed = |vk: u8| -> bool {
        #[cfg(windows)]
        if let Some(b) = &bindings {
            return seat_claims_key(b, seat, vk);
        }
        let _ = vk;
        false
    };
    let mut buttons = FALLBACK_BUTTONS
        .iter()
        .filter(|&&(vk, _)| {
            !(driving && matches!(vk, 0xA0..=0xA3))
                && on_key(vk) != 0.0
                && !rebound(vk)
                && !seat_claimed(vk)
        })
        .fold(0, |all, (_, bit)| all | bit);
    #[cfg(windows)]
    let (lt_axis, rt_axis) = if let Some(b) = &bindings {
        (
            trigger_axis(&b.axes[0], driving, key_or_mouse_held),
            trigger_axis(&b.axes[1], driving, key_or_mouse_held),
        )
    } else {
        (on(PadControl::LeftTrigger), on(PadControl::RightTrigger))
    };
    #[cfg(not(windows))]
    let (lt_axis, rt_axis) = (axis(0, PadControl::LeftTrigger), axis(1, PadControl::RightTrigger));
    let mut combo_lt = 0.0_f32;
    let mut combo_rt = 0.0_f32;
    #[cfg(windows)]
    if let Some(b) = &bindings {
        for &(vk, bit) in &b.buttons {
            if !seat_claims_key(b, seat, vk) && key_or_mouse_held(vk) {
                buttons |= bit;
            }
        }
        let (combo_buttons, c_lt, c_rt) = eval_combos(b, seat, lt_axis, key_or_mouse_held);
        buttons |= combo_buttons;
        combo_lt = c_lt;
        combo_rt = c_rt;
        if !cfg!(test) && (f1_open || in_menu || map_active) {
            clear_hold_pulses();
        } else {
            buttons |= poll_hold_pulses(&b.holds, |vk| !seat_claims_key(b, seat, vk) && key_or_mouse_held(vk));
        }
    }
    #[cfg(windows)]
    if !cfg!(test) {
        if bindings.is_none() {
            buttons |= seat_context_buttons(None, seat, false, key_or_mouse_held);
        }
        if apply_wheel_toggle(
            driving,
            f1_open,
            in_menu,
            map_active,
            wheel_active,
            (buttons & LEFT_SHOULDER) != 0,
            key_or_mouse_held(0x1B),
        ) {
            buttons |= LEFT_SHOULDER;
        }
    }
    let lt = lt_axis.max(combo_lt);
    let rt = rt_axis.max(combo_rt);
    let move_left = axis(2, PadControl::LeftStickLeft);
    let move_right = axis(3, PadControl::LeftStickRight);
    let move_down = axis(4, PadControl::LeftStickDown);
    let move_up = axis(5, PadControl::LeftStickUp);
    let look_left = axis(6, PadControl::RightStickLeft);
    let look_right = axis(7, PadControl::RightStickRight);
    let look_down = axis(8, PadControl::RightStickDown);
    let look_up = axis(9, PadControl::RightStickUp);
    let left_x = apply_steer_ramp(driving, move_right - move_left);
    let (left_trigger, right_trigger, left_y) = if driving {
        (
            lt.max(move_down),
            rt.max(move_up),
            on_key(0xA0) - on_key(0xA2),
        )
    } else {
        (lt, rt, move_up - move_down)
    };
    scale_key_sticks_with_menu(
        PadState {
            buttons,
            left_trigger,
            right_trigger,
            left_x,
            left_y,
            right_x: look_right - look_left,
            right_y: look_up - look_down,
        },
        in_menu,
        true,
    )
}

#[cfg(windows)]
pub(super) fn native_mouse_sensitivity_scale() -> f32 {
    if cfg!(test) {
        return 1.0;
    }
    let Some(b) = mnk::snapshot() else {
        return 1.0;
    };
    let mut s = b.native_sensitivity_scale();
    if mouse_captured() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        // SAFETY: queries async RMB state for ADS sensitivity scaling.
        if unsafe { GetAsyncKeyState(2) } < 0 {
            s *= b.aim_sensitivity_scale();
        }
    }
    s
}

const DRIVER_RMB_PULSE_US: u64 = 80_000;
const DRIVER_RMB_HOLD_US: u64 = 200_000;

/// Emulates hold-to-aim in `VehicleSeat::Driver` using short `LB` pulses so holding RMB
/// never reaches the game's weapon-wheel hold threshold (~250 ms).
#[derive(Default)]
struct DriverRmbAim {
    prev_rmb: bool,
    press_us: Option<u64>,
    pulse_until_us: u64,
}

impl DriverRmbAim {
    fn step(&mut self, seat: VehicleSeat, wheel_active: bool, rmb: bool, now_us: u64) -> bool {
        if seat != VehicleSeat::Driver {
            *self = Self::default();
            return false;
        }
        if wheel_active {
            self.press_us = None;
            self.pulse_until_us = 0;
            self.prev_rmb = rmb;
            return false;
        }
        if rmb && !self.prev_rmb {
            self.press_us = Some(now_us);
            self.pulse_until_us = now_us.saturating_add(DRIVER_RMB_PULSE_US);
        } else if !rmb && self.prev_rmb {
            let held = self
                .press_us
                .take()
                .is_some_and(|start| now_us.saturating_sub(start) >= DRIVER_RMB_HOLD_US);
            if held {
                self.pulse_until_us = now_us.saturating_add(DRIVER_RMB_PULSE_US);
            }
        }
        self.prev_rmb = rmb;
        now_us < self.pulse_until_us
    }
}

static DRIVER_RMB_AIM: Mutex<DriverRmbAim> = Mutex::new(DriverRmbAim {
    prev_rmb: false,
    press_us: None,
    pulse_until_us: 0,
});

pub(super) fn reset_driver_rmb_aim() {
    *lock(&DRIVER_RMB_AIM) = DriverRmbAim::default();
}

pub(super) fn step_driver_rmb_aim(
    seat: VehicleSeat,
    wheel_active: bool,
    rmb: bool,
    now_us: u64,
) -> bool {
    lock(&DRIVER_RMB_AIM).step(seat, wheel_active, rmb, now_us)
}

pub(super) fn overlay_mouse_mapping_with_melee(
    seat: VehicleSeat,
    wheel_active: bool,
    lmb: bool,
    rmb: bool,
    mmb: bool,
    lmb_melee_hip: bool,
) -> (u32, f32, f32) {
    let (mut buttons, lt, rt) = super::overlay_mouse_mapping(seat, wheel_active, lmb, rmb, mmb);
    if lmb_melee_hip && seat == VehicleSeat::None && !wheel_active && lmb && !rmb {
        buttons |= X;
    }
    (buttons, lt, rt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn bound_only_pad(
        b: &mnk::Bindings,
        seat: VehicleSeat,
        held: impl Fn(u8) -> bool + Copy,
    ) -> PadState {
        bound_only_pad_inner(b, seat, true, held)
    }

    #[test]
    fn hold_pulses_trigger_on_rising_edge_and_expire() {
        let mut st = HoldPulses::default();
        let holds = [(b'G', RIGHT_SHOULDER), (b'U', UP)];
        assert_eq!(step_hold_pulses(&mut st, 100, &holds, |_| false), 0);
        assert_eq!(step_hold_pulses(&mut st, 110, &holds, |vk| vk == b'G'), RIGHT_SHOULDER);
        assert_eq!(step_hold_pulses(&mut st, 400, &holds, |_| false), RIGHT_SHOULDER);
        assert_eq!(step_hold_pulses(&mut st, 659, &holds, |_| false), RIGHT_SHOULDER);
        assert_eq!(step_hold_pulses(&mut st, 660, &holds, |_| false), 0);
        assert_eq!(step_hold_pulses(&mut st, 670, &holds, |vk| vk == b'U'), UP);
        assert_eq!(step_hold_pulses(&mut st, 1220, &holds, |vk| vk == b'U'), UP);
        assert_eq!(step_hold_pulses(&mut st, 1230, &holds, |_| false), 0);
        assert_eq!(step_hold_pulses(&mut st, 1240, &holds, |vk| vk == b'G'), RIGHT_SHOULDER);
        st = HoldPulses::default();
        assert_eq!(step_hold_pulses(&mut st, 1250, &holds, |_| false), 0);
    }

    #[test]
    fn clear_hold_pulses_resets_shared_state() {
        let holds = [(b'G', RIGHT_SHOULDER)];
        assert_eq!(poll_hold_pulses(&holds, |vk| vk == b'G'), RIGHT_SHOULDER);
        clear_hold_pulses();
        assert_eq!(poll_hold_pulses(&holds, |_| false), 0);
    }

    #[cfg(windows)]
    #[test]
    fn ensure_bindings_file_migrates_legacy_and_keeps_marked() {
        let dir = std::env::temp_dir().join(format!("darner-mnk-ensure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("bindings.ini");
        ensure_bindings_file(&file);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), SHIPPED_BINDINGS);

        let marked = format!("{SHIPPED_BINDINGS_MARKER}\nY = E\n");
        std::fs::write(&file, &marked).unwrap();
        ensure_bindings_file(&file);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), marked);

        let legacy = "Y = F\n";
        std::fs::write(&file, legacy).unwrap();
        ensure_bindings_file(&file);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), SHIPPED_BINDINGS);
        assert_eq!(std::fs::read_to_string(file.with_extension("ini.bak")).unwrap(), legacy);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generic_modifier_vk_matches_left_and_right_keys() {
        assert!(modifier_matches(0x11, 0xA2));
        assert!(modifier_matches(0x11, 0xA3));
        assert!(!modifier_matches(0x11, 0xA0));
        assert!(modifier_matches(0x10, 0xA0));
        assert!(modifier_matches(0x10, 0xA1));
        assert!(modifier_matches(0x12, 0xA4));
        assert!(modifier_matches(0x12, 0xA5));
        assert!(modifier_matches(b'F', b'F'));
        assert!(!modifier_matches(b'F', b'G'));

        let mut bits = KeyBits::default();
        bits.set_with_generic_mod(0xA0);
        bits.set_with_generic_mod(0xA3);
        bits.set_with_generic_mod(b'F');
        assert!(bits.has(0x10));
        assert!(bits.has(0xA0));
        assert!(!bits.has(0xA1));
        assert!(bits.has(0x11));
        assert!(bits.has(0xA3));
        assert!(!bits.has(0x12));
        assert!(bits.has(b'F'));
        assert!(!bits.has(b'G'));
    }

    #[cfg(windows)]
    #[test]
    fn seat_claims_key_is_symmetric_for_modifiers() {
        let b = mnk::parse_for_test("CarHorn = 0xA0\nCarHeadlights = Ctrl\n");
        assert!(seat_claims_key(&b, VehicleSeat::Driver, 0x10));
        assert!(seat_claims_key(&b, VehicleSeat::Driver, 0xA0));
        assert!(seat_claims_key(&b, VehicleSeat::Driver, 0x11));
        assert!(seat_claims_key(&b, VehicleSeat::Driver, 0xA2));
        assert!(seat_claims_key(&b, VehicleSeat::Driver, 0xA3));
    }

    #[test]
    fn lmb_melee_hip_adds_x_only_on_foot_without_rmb() {
        assert_eq!(
            overlay_mouse_mapping_with_melee(VehicleSeat::None, false, true, false, false, true),
            (X, 0.0, 1.0)
        );
        assert_eq!(
            overlay_mouse_mapping_with_melee(VehicleSeat::None, false, true, true, false, true),
            (0, 1.0, 1.0)
        );
        assert_eq!(
            overlay_mouse_mapping_with_melee(VehicleSeat::None, true, true, false, false, true),
            (0, 0.0, 1.0)
        );
        assert_eq!(
            overlay_mouse_mapping_with_melee(VehicleSeat::Driver, false, true, false, false, true),
            (RIGHT_SHOULDER, 0.0, 0.0)
        );
        assert_eq!(
            overlay_mouse_mapping_with_melee(VehicleSeat::None, false, true, false, false, false),
            (0, 0.0, 1.0)
        );
    }

    #[test]
    fn steer_ramp_eases_in_and_snaps_back() {
        let s1 = step_steer_ramp(0.0, 1.0, 0.07);
        assert!((s1 - 0.5).abs() < 1e-4, "got {s1}");
        let s2 = step_steer_ramp(s1, 1.0, 0.07);
        assert!((s2 - 1.0).abs() < 1e-4, "got {s2}");
        let center = step_steer_ramp(1.0, 0.0, 0.035);
        assert!((center - 0.5).abs() < 1e-4, "got {center}");
        let done = step_steer_ramp(center, 0.0, 0.035);
        assert_eq!(done, 0.0);
    }

    #[cfg(windows)]
    #[test]
    fn wheel_toggle_opens_closes_on_tab_lmb_or_esc() {
        let (mut toggled, mut prev_lb, mut prev_lmb) = (false, false, false);
        assert!(!step_wheel_toggle(&mut toggled, &mut prev_lb, &mut prev_lmb, false, false, false, false));
        assert!(step_wheel_toggle(&mut toggled, &mut prev_lb, &mut prev_lmb, true, false, false, false));
        assert!(step_wheel_toggle(&mut toggled, &mut prev_lb, &mut prev_lmb, false, false, false, true));
        assert!(step_wheel_toggle(&mut toggled, &mut prev_lb, &mut prev_lmb, false, true, false, true));
        assert!(!step_wheel_toggle(&mut toggled, &mut prev_lb, &mut prev_lmb, false, false, false, true));
        assert!(step_wheel_toggle(&mut toggled, &mut prev_lb, &mut prev_lmb, true, false, false, false));
        assert!(!step_wheel_toggle(&mut toggled, &mut prev_lb, &mut prev_lmb, false, false, true, true));
    }

    #[test]
    fn driver_rmb_aim_pulses_on_press_and_hold_release_without_opening_wheel() {
        let mut state = DriverRmbAim::default();
        assert!(state.step(VehicleSeat::Driver, false, true, 1_000_000));
        assert!(state.step(VehicleSeat::Driver, false, true, 1_070_000));
        assert!(!state.step(VehicleSeat::Driver, false, true, 1_085_000));
        assert!(!state.step(VehicleSeat::Driver, false, false, 1_150_000));

        assert!(state.step(VehicleSeat::Driver, false, true, 2_000_000));
        assert!(!state.step(VehicleSeat::Driver, false, true, 2_090_000));
        assert!(!state.step(VehicleSeat::Driver, false, true, 2_250_000));
        assert!(state.step(VehicleSeat::Driver, false, false, 2_300_000));
        assert!(state.step(VehicleSeat::Driver, false, false, 2_370_000));
        assert!(!state.step(VehicleSeat::Driver, false, false, 2_385_000));

        assert!(state.step(VehicleSeat::Driver, false, true, 3_000_000));
        assert!(!state.step(VehicleSeat::Driver, true, true, 3_010_000));
        assert!(!state.step(VehicleSeat::Driver, false, false, 3_250_000));
        assert!(state.step(VehicleSeat::Driver, false, true, 4_000_000));
        assert!(!state.step(VehicleSeat::None, false, true, 4_010_000));
    }

    #[cfg(windows)]
    #[test]
    fn driver_suppresses_mouse_triggers_for_gas_and_brake() {
        let b = mnk::parse_for_test("RT = Mouse1\nLT = Mouse2\nMoveUp = W\nMoveDown = S\nAimZoom = Z\n");
        let mouse_only = bound_only_pad(&b, VehicleSeat::Driver, |vk| vk == 1 || vk == 2 || vk == b'Z');
        assert_eq!(mouse_only.right_trigger, 0.0);
        assert_eq!(mouse_only.left_trigger, 0.0);

        let keys_drive = bound_only_pad(&b, VehicleSeat::Driver, |vk| vk == b'W');
        assert_eq!(keys_drive.right_trigger, 1.0);
        assert_eq!(keys_drive.left_trigger, 0.0);

        let on_foot = bound_only_pad(&b, VehicleSeat::None, |vk| vk == 1 || vk == 2);
        assert_eq!(on_foot.right_trigger, 1.0);
        assert_eq!(on_foot.left_trigger, 1.0);
    }

    #[cfg(windows)]
    #[test]
    fn seat_context_maps_driver_aircraft_and_switch_char() {
        let def = mnk::parse_for_test("");
        assert!(seat_claims_key(&def, VehicleSeat::Driver, b'E'));
        assert!(seat_claims_key(&def, VehicleSeat::Driver, b'H'));
        assert!(seat_claims_key(&def, VehicleSeat::Driver, 0x10));
        assert!(seat_claims_key(&def, VehicleSeat::Driver, 0xA0));
        assert!(!seat_claims_key(&def, VehicleSeat::Driver, 0xA2));
        assert!(!seat_claims_key(&def, VehicleSeat::Driver, 0x11));
        assert!(!seat_claims_key(&def, VehicleSeat::None, b'E'));
        assert!(seat_claims_key(&def, VehicleSeat::AircraftPilot, b'Q'));
        assert!(seat_claims_key(&def, VehicleSeat::AircraftPilot, b'E'));
        assert!(seat_claims_key(&def, VehicleSeat::AircraftPilot, b'G'));

        assert_eq!(
            seat_context_buttons(Some(&def), VehicleSeat::None, true, |_| false),
            RIGHT | RIGHT_SHOULDER
        );
        assert_eq!(
            seat_context_buttons(Some(&def), VehicleSeat::Driver, true, |_| false),
            RIGHT | A
        );
        assert_eq!(
            seat_context_buttons(Some(&def), VehicleSeat::Passenger, true, |_| false),
            RIGHT | A
        );
        assert_eq!(
            seat_context_buttons(Some(&def), VehicleSeat::AircraftPilot, true, |_| false),
            RIGHT | A
        );

        assert_eq!(
            seat_context_buttons(Some(&def), VehicleSeat::Driver, false, |vk| vk == b'E' || vk == b'H'),
            LEFT_STICK | B
        );
        assert_eq!(
            seat_context_buttons(Some(&def), VehicleSeat::AircraftPilot, false, |vk| vk == b'Q' || vk == b'E' || vk == b'G'),
            X | B | LEFT_STICK
        );

        let custom = mnk::parse_for_test(
            "LS = Shift\nB = Ctrl\nCarHorn = K\nCarHeadlights = J\nAirRudderLeft = Z\nAirRudderRight = C\nAirLandingGear = L\n",
        );
        assert!(seat_claims_key(&custom, VehicleSeat::Driver, b'K'));
        assert!(!seat_claims_key(&custom, VehicleSeat::Driver, b'E'));
        assert!(seat_claims_key(&custom, VehicleSeat::Driver, b'J'));
        assert_eq!(
            seat_context_buttons(Some(&custom), VehicleSeat::Driver, false, |vk| vk == b'K' || vk == b'J'),
            LEFT_STICK | B
        );
        assert_eq!(
            seat_context_buttons(Some(&custom), VehicleSeat::AircraftPilot, false, |vk| vk == b'Z' || vk == b'C' || vk == b'L'),
            X | B | LEFT_STICK
        );
        let bike_pitch = bound_only_pad(&custom, VehicleSeat::Driver, |vk| {
            modifier_matches(vk, 0xA0) || modifier_matches(vk, 0xA2)
        });
        assert_eq!(bike_pitch.left_y, 0.0);
        assert_eq!(bike_pitch.buttons, B);
        let pitch_up = bound_only_pad(&custom, VehicleSeat::Driver, |vk| vk == 0xA0);
        assert_eq!(pitch_up.left_y, 1.0);
        assert_eq!(pitch_up.buttons, 0);
    }

    #[cfg(windows)]
    #[test]
    fn mouse_mask_is_only_allowed_in_captured_gameplay() {
        assert!(mouse_mask_allowed(false, true, false, false, false, false));
        assert!(!mouse_mask_allowed(true, true, false, false, false, false));
        assert!(!mouse_mask_allowed(false, false, false, false, false, false));
        assert!(!mouse_mask_allowed(false, true, true, false, false, false));
        assert!(!mouse_mask_allowed(false, true, false, true, false, false));
        assert!(!mouse_mask_allowed(false, true, false, false, true, false));
        assert!(!mouse_mask_allowed(false, true, false, false, false, true));
    }

    #[cfg(windows)]
    #[test]
    fn wheel_scope_zoom_requires_aim_held() {
        let b = mnk::parse_for_test("ScopeZoomIn = WheelUp\nScopeZoomOut = WheelDown\nSwitchChar = Alt\n");
        assert_eq!(
            eval_combos(&b, VehicleSeat::None, 0.0, |vk| vk == mnk::WHEEL_UP),
            (0, 0.0, 0.0)
        );
        assert_eq!(
            eval_combos(&b, VehicleSeat::None, 0.0, |vk| vk == mnk::WHEEL_UP || vk == 2),
            (UP, 1.0, 0.0)
        );
        assert_eq!(
            eval_combos(&b, VehicleSeat::None, 1.0, |vk| vk == mnk::WHEEL_DOWN),
            (DOWN, 1.0, 0.0)
        );
    }
}
