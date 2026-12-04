//! [DarnerMNK] Isolated key-bindings submenu backend (`bindings.ini` editor,
//! 6 category tabs, 10-language catalog from `binds_lang.toml` + user override,
//! 2nd-key append, `Del` clear, mouse-wheel capture, and M&K live F1 settings helpers).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::OnceLock;

use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

pub(super) const SENSITIVITY: &str = "Sensitivity";
pub(super) const AIM_SENSITIVITY: &str = "AimSensitivity";
const SHIPPED_BINDINGS: &str = include_str!("../../../../bindings.ini");
const SHIPPED_LANG: &str = include_str!("binds_lang.toml");

pub(super) struct LangPack {
    code: String,
    name: String,
    map: HashMap<String, String>,
}

pub(super) struct Catalog {
    langs: Vec<LangPack>,
}

fn unquote(raw: &str) -> String {
    let s = raw.trim();
    let Some(inner) = s.strip_prefix('"') else {
        return s.split('#').next().unwrap_or("").trim().to_owned();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => break,
            },
            _ => out.push(c),
        }
    }
    out
}

pub(super) fn parse_lang_into(text: &str, langs: &mut Vec<LangPack>) {
    let mut current: Option<usize> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(code) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let code = code.trim().to_ascii_lowercase();
            if code.is_empty() {
                continue;
            }
            let idx = match langs.iter().position(|p| p.code == code) {
                Some(i) => i,
                None => {
                    let name = code.to_ascii_uppercase();
                    langs.push(LangPack { code, name, map: HashMap::new() });
                    langs.len() - 1
                }
            };
            current = Some(idx);
            continue;
        }
        let Some(idx) = current else { continue };
        let Some((k, v)) = trimmed.split_once('=') else { continue };
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        let v = unquote(v);
        if k == "name" {
            if !v.is_empty() {
                langs[idx].name = v;
            }
        } else {
            langs[idx].map.insert(k.to_owned(), v);
        }
    }
}

fn load_catalog() -> Catalog {
    let mut langs = Vec::new();
    parse_lang_into(SHIPPED_LANG, &mut langs);
    if !cfg!(test) {
        let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let extra = set("DARNER_HOME")
            .map(|home| home.join("binds-lang.toml"))
            .or_else(|| set("LOCALAPPDATA").map(|base| base.join("darner").join("binds-lang.toml")));
        if let Some(path) = extra
            && let Ok(text) = std::fs::read_to_string(path)
        {
            parse_lang_into(&text, &mut langs);
        }
    }
    Catalog { langs }
}

pub(super) fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(load_catalog)
}

impl Catalog {
    #[cfg(test)]
    pub(super) fn from_packs(langs: Vec<LangPack>) -> Self {
        Self { langs }
    }

    pub(super) fn len(&self) -> usize {
        self.langs.len().max(1)
    }

    pub(super) fn index_from_env(&self) -> usize {
        let wanted = std::env::var("DARNER_MENU_LANG").unwrap_or_default();
        let wanted = wanted.trim();
        if wanted.is_empty() {
            return 0;
        }
        self.langs
            .iter()
            .position(|p| p.code.eq_ignore_ascii_case(wanted))
            .unwrap_or(0)
    }

    pub(super) fn lang_name(&self, lang: usize) -> &str {
        self.langs.get(lang).or_else(|| self.langs.first()).map_or("ENGLISH", |p| p.name.as_str())
    }

    pub(super) fn lang_code(&self, lang: usize) -> &str {
        self.langs.get(lang).or_else(|| self.langs.first()).map_or("en", |p| p.code.as_str())
    }

    pub(super) fn tr(&self, lang: usize, key: &str) -> &str {
        if let Some(val) = self.langs.get(lang).and_then(|p| p.map.get(key)) {
            return val.as_str();
        }
        if let Some(val) = self.langs.first().and_then(|p| p.map.get(key)) {
            return val.as_str();
        }
        ""
    }
}

pub(super) fn is_none_value(s: &str) -> bool {
    catalog()
        .langs
        .iter()
        .any(|p| p.map.get("none").is_some_and(|v| v == s))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    OnFoot,
    Combat,
    Vehicles,
    Aircraft,
    Ui,
    Camera,
}

impl Tab {
    pub(super) const ALL: [Self; 6] = [
        Self::OnFoot,
        Self::Combat,
        Self::Vehicles,
        Self::Aircraft,
        Self::Ui,
        Self::Camera,
    ];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::OnFoot => "tab.on_foot",
            Self::Combat => "tab.combat",
            Self::Vehicles => "tab.vehicles",
            Self::Aircraft => "tab.aircraft",
            Self::Ui => "tab.ui",
            Self::Camera => "tab.camera",
        }
    }

    pub(super) fn index(self) -> usize {
        Self::ALL.iter().position(|&t| t == self).unwrap_or(0)
    }
}

pub(super) struct RowSpec {
    pub(super) name: &'static str,
    pub(super) tab: Tab,
    pub(super) row_key: &'static str,
    pub(super) pad_key: &'static str,
}

const fn spec(name: &'static str, tab: Tab, row_key: &'static str, pad_key: &'static str) -> RowSpec {
    RowSpec { name, tab, row_key, pad_key }
}

/// Every configurable row across the 6 category tabs (labels/hints live in `binds_lang.toml`).
pub(super) const ROWS: [RowSpec; 43] = [
    // 1. On Foot (13)
    spec("MoveUp", Tab::OnFoot, "row.MoveUp", "pad.MoveUp"),
    spec("MoveDown", Tab::OnFoot, "row.MoveDown", "pad.MoveDown"),
    spec("MoveLeft", Tab::OnFoot, "row.MoveLeft", "pad.MoveLeft"),
    spec("MoveRight", Tab::OnFoot, "row.MoveRight", "pad.MoveRight"),
    spec("LS", Tab::OnFoot, "row.LS", "pad.LS"),
    spec("A", Tab::OnFoot, "row.A", "pad.A"),
    spec("B", Tab::OnFoot, "row.B", "pad.B"),
    spec("Y", Tab::OnFoot, "row.Y", "pad.Y"),
    spec("RB", Tab::OnFoot, "row.RB", "pad.RB"),
    spec("LB", Tab::OnFoot, "row.LB", "pad.LB"),
    spec("RS", Tab::OnFoot, "row.RS", "pad.RS"),
    spec("Focus", Tab::OnFoot, "row.Focus", "pad.Focus"),
    spec("SwitchChar", Tab::OnFoot, "row.SwitchChar", "pad.SwitchChar"),
    // 2. Combat & Aim (8)
    spec("RT", Tab::Combat, "row.RT", "pad.RT"),
    spec("LT", Tab::Combat, "row.LT", "pad.LT"),
    spec("X", Tab::Combat, "row.X", "pad.X"),
    spec("AimZoom", Tab::Combat, "row.AimZoom", "pad.AimZoom"),
    spec("ScopeZoomIn", Tab::Combat, "row.ScopeZoomIn", "pad.ScopeZoomIn"),
    spec("ScopeZoomOut", Tab::Combat, "row.ScopeZoomOut", "pad.ScopeZoomOut"),
    spec("SwitchShoulder", Tab::Combat, "row.SwitchShoulder", "pad.SwitchShoulder"),
    spec("QuickThrow", Tab::Combat, "row.QuickThrow", "pad.QuickThrow"),
    // 3. Vehicles (6)
    spec("CarHorn", Tab::Vehicles, "row.CarHorn", "pad.CarHorn"),
    spec("CarHeadlights", Tab::Vehicles, "row.CarHeadlights", "pad.CarHeadlights"),
    spec("FlipVehicle", Tab::Vehicles, "row.FlipVehicle", "pad.FlipVehicle"),
    spec("VehicleMenu", Tab::Vehicles, "row.VehicleMenu", "pad.VehicleMenu"),
    spec("DpadLeft", Tab::Vehicles, "row.DpadLeft", "pad.DpadLeft"),
    spec("DpadRight", Tab::Vehicles, "row.DpadRight", "pad.DpadRight"),
    // 4. Aircraft (3)
    spec("AirRudderLeft", Tab::Aircraft, "row.AirRudderLeft", "pad.AirRudderLeft"),
    spec("AirRudderRight", Tab::Aircraft, "row.AirRudderRight", "pad.AirRudderRight"),
    spec("AirLandingGear", Tab::Aircraft, "row.AirLandingGear", "pad.AirLandingGear"),
    // 5. UI & Menus (7)
    spec("Menu", Tab::Ui, "row.Menu", "pad.Menu"),
    spec("View", Tab::Ui, "row.View", "pad.View"),
    spec("DpadUp", Tab::Ui, "row.DpadUp", "pad.DpadUp"),
    spec("DpadDown", Tab::Ui, "row.DpadDown", "pad.DpadDown"),
    spec("QuickApp", Tab::Ui, "row.QuickApp", "pad.QuickApp"),
    spec("PartnerMenu", Tab::Ui, "row.PartnerMenu", "pad.PartnerMenu"),
    spec("QuickNav", Tab::Ui, "row.QuickNav", "pad.QuickNav"),
    // 6. Camera & Sensitivity (6)
    spec(SENSITIVITY, Tab::Camera, "row.Sensitivity", "pad.Sensitivity"),
    spec(AIM_SENSITIVITY, Tab::Camera, "row.AimSensitivity", "pad.AimSensitivity"),
    spec("LookUp", Tab::Camera, "row.LookUp", "pad.LookUp"),
    spec("LookDown", Tab::Camera, "row.LookDown", "pad.LookDown"),
    spec("LookLeft", Tab::Camera, "row.LookLeft", "pad.LookLeft"),
    spec("LookRight", Tab::Camera, "row.LookRight", "pad.LookRight"),
];

pub(super) struct Binds {
    file: PathBuf,
    text: String,
    pub(super) at: usize,
    pub(super) tab: Tab,
    pub(super) lang: usize,
    pub(super) append: bool,
    /// Waiting for a key: what was held when the wait began (it must be let go first).
    pub(super) waiting: Option<[bool; 256]>,
}

impl Binds {
    /// The file the game was started with (`DARNER_MNK_BINDINGS`), else `DARNER_HOME\bindings.ini`
    /// or `%LOCALAPPDATA%\darner\bindings.ini`.
    pub(super) fn open() -> Option<Binds> {
        let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let path = set("DARNER_MNK_BINDINGS")
            .or_else(|| set("DARNER_HOME").map(|home| home.join("bindings.ini")))
            .or_else(|| set("LOCALAPPDATA").map(|base| base.join("darner").join("bindings.ini")))?;
        if !path.exists() && std::env::var_os("DARNER_MNK").is_none_or(|v| v != "0") {
            if let Some(dir) = path.parent()
                && !dir.as_os_str().is_empty()
            {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = super::write_whole(&path, SHIPPED_BINDINGS.as_bytes());
        }
        Self::read(path)
    }

    /// The bindings in `file`, if it reads.
    pub(super) fn read(file: PathBuf) -> Option<Binds> {
        let text = std::fs::read_to_string(&file).ok()?;
        Some(Binds {
            file,
            text,
            at: 0,
            tab: Tab::OnFoot,
            lang: catalog().index_from_env(),
            append: false,
            waiting: None,
        })
    }

    #[cfg(test)]
    pub(super) fn of(text: &str) -> Binds {
        Binds {
            file: PathBuf::new(),
            text: text.to_owned(),
            at: 0,
            tab: Tab::OnFoot,
            lang: 0,
            append: false,
            waiting: None,
        }
    }

    pub(super) fn tr(&self, key: &str) -> &'static str {
        catalog().tr(self.lang, key)
    }

    pub(super) fn tab_rows(&self) -> Vec<usize> {
        ROWS.iter()
            .enumerate()
            .filter_map(|(i, spec)| (spec.tab == self.tab).then_some(i))
            .collect()
    }

    pub(super) fn total_rows(&self) -> usize {
        2 + self.tab_rows().len() + 2
    }

    pub(super) fn spec_at(&self, row: usize) -> Option<&'static RowSpec> {
        let idx = row.checked_sub(2)?;
        let rows = self.tab_rows();
        rows.get(idx).map(|&i| &ROWS[i])
    }

    pub(super) fn step_tab(&mut self, dir: isize) {
        let n = Tab::ALL.len() as isize;
        let cur = self.tab.index() as isize;
        self.tab = Tab::ALL[(cur + dir).rem_euclid(n) as usize];
        self.at = 0;
    }

    pub(super) fn step_lang(&mut self, dir: isize) {
        let n = catalog().len() as isize;
        self.lang = (self.lang as isize + dir).rem_euclid(n) as usize;
        let code = catalog().lang_code(self.lang);
        // SAFETY: single UI thread writes a process env setting read by `Catalog::index_from_env`.
        unsafe { std::env::set_var("DARNER_MENU_LANG", code) };
        if !self.file.as_os_str().is_empty()
            && let Some(path) = super::settings_file()
            && let Ok(target) = super::followed(&path)
        {
            let old = std::fs::read_to_string(&target).unwrap_or_default();
            let next = with(&old, "DARNER_MENU_LANG", code);
            let _ = super::write_whole(&target, next.as_bytes());
        }
    }

    /// What the file sets `name` to, upper case (`""` if nothing).
    pub(super) fn value(&self, name: &str) -> String {
        self.text
            .lines()
            .find_map(|l| setting(l, name))
            .map(|v| v.trim().to_ascii_uppercase())
            .unwrap_or_default()
    }

    /// `name` set to `value` (its first line replaced, others of it dropped), written.
    pub(super) fn set(&mut self, name: &str, value: &str) -> bool {
        let text = with(&self.text, name, value);
        let written = super::followed(&self.file)
            .and_then(|file| super::write_whole(&file, text.as_bytes()))
            .is_ok();
        if written {
            self.text = text;
            crate::MNK_BINDINGS_CHANGED.fetch_add(1, Relaxed);
        }
        written
    }

    /// Appends `key` as a comma-separated 2nd binding unless already present.
    pub(super) fn add(&mut self, name: &str, key: &str) -> Option<String> {
        let cur = self
            .text
            .lines()
            .find_map(|l| setting(l, name))
            .map(str::trim)
            .unwrap_or("");
        let next = if cur.is_empty() {
            key.to_owned()
        } else if cur.split(',').any(|p| p.trim().eq_ignore_ascii_case(key)) {
            cur.to_owned()
        } else {
            format!("{cur}, {key}")
        };
        self.set(name, &next).then(|| next.to_ascii_uppercase())
    }

    fn step_float(&mut self, name: &str, default: f32, delta: f32, min: f32, max: f32, decimals: usize) -> Option<String> {
        let now = self
            .value(name)
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(default);
        let next = format!("{:.decimals$}", (now + delta).clamp(min, max));
        self.set(name, &next).then_some(next)
    }

    /// The sensitivity a step up or down (0.015 each), written; the new value.
    pub(super) fn sensitivity(&mut self, step: isize) -> Option<String> {
        self.step_float(SENSITIVITY, 0.135, 0.015 * step as f32, 0.015, 1.5, 3)
    }

    /// The aim sensitivity multiplier a step up or down (0.05 each), written; the new value.
    pub(super) fn aim_sensitivity(&mut self, step: isize) -> Option<String> {
        self.step_float(AIM_SENSITIVITY, 0.60, 0.05 * step as f32, 0.15, 1.50, 2)
    }

    /// Restores the shipped `bindings.ini` defaults and notifies the input module.
    pub(super) fn reset_defaults(&mut self) -> bool {
        let written = super::followed(&self.file)
            .and_then(|file| super::write_whole(&file, SHIPPED_BINDINGS.as_bytes()))
            .is_ok();
        if written {
            SHIPPED_BINDINGS.clone_into(&mut self.text);
            crate::MNK_BINDINGS_CHANGED.fetch_add(1, Relaxed);
        }
        written
    }

    pub(super) fn listen(&mut self, append: bool) {
        self.append = append;
        crate::SETTINGS_MENU_WHEEL.store(0, Relaxed);
        self.waiting = Some(held());
    }

    /// While waiting: a key or mouse button pressed since (not Esc, which cancels, nor F1).
    pub(super) fn heard(&mut self) -> Heard {
        self.heard_from(super::focused(), held)
    }

    pub(super) fn heard_from(&mut self, ours: bool, held: impl FnOnce() -> [bool; 256]) -> Heard {
        let Some(was) = self.waiting.as_mut() else { return Heard::Nothing };
        if !ours {
            self.waiting = None;
            return Heard::Lost;
        }
        let now = held();
        let key = (1..255)
            .find(|&vk| now[vk] && !was[vk] && !matches!(vk, 0x1B | 0x70))
            .map(|vk| vk as u8);
        *was = now;
        match key {
            Some(vk) => {
                self.waiting = None;
                Heard::Key(vk)
            }
            None => Heard::Nothing,
        }
    }
}

/// What a frame of [`Binds::heard`] came to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Heard {
    /// Not waiting, or nothing pressed yet.
    Nothing,
    /// This key or mouse button: the wait is over.
    Key(u8),
    /// Another program is in front: the wait is over and nothing is bound.
    Lost,
}

fn held() -> [bool; 256] {
    let mut down = [false; 256];
    for (vk, d) in down.iter_mut().enumerate().skip(1).take(254) {
        // SAFETY: a plain query.
        *d = unsafe { GetAsyncKeyState(vk as i32) } < 0;
    }
    down
}

/// The value of a `name = value` line (case aside), comments cut.
fn setting<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (k, v) = line.split('#').next()?.split_once('=')?;
    k.trim().eq_ignore_ascii_case(name).then_some(v)
}

fn with(text: &str, name: &str, value: &str) -> String {
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out: Vec<String> = Vec::new();
    let mut done = false;
    for line in text.lines() {
        if setting(line, name).is_some() {
            if !done {
                out.push(format!("{name} = {value}"));
                done = true;
            }
            continue;
        }
        out.push(line.to_owned());
    }
    if !done {
        out.push(format!("{name} = {value}"));
    }
    out.join(end) + end
}

/// A key as the bindings file names it (what the input module reads).
pub(super) fn name(vk: u8) -> String {
    match vk {
        b'A'..=b'Z' | b'0'..=b'9' => (vk as char).to_string(),
        1 => "Mouse1".into(),
        2 => "Mouse2".into(),
        4 => "Mouse3".into(),
        5 => "Mouse4".into(),
        6 => "Mouse5".into(),
        0x0E => "WheelUp".into(),
        0x0F => "WheelDown".into(),
        8 => "Backspace".into(),
        9 => "Tab".into(),
        13 => "Enter".into(),
        16 => "Shift".into(),
        17 => "Ctrl".into(),
        18 => "Alt".into(),
        0x14 => "CapsLock".into(),
        32 => "Space".into(),
        37 => "Left".into(),
        38 => "Up".into(),
        39 => "Right".into(),
        40 => "Down".into(),
        0xBC => "Comma".into(),
        0xBE => "Period".into(),
        _ => format!("0x{vk:02X}"),
    }
}

pub(super) fn about_mnk_item(var: &str) -> Option<[&'static str; 3]> {
    Some(match var {
        "DARNER_LMB_MELEE" => [
            "ON: ON FOOT WITHOUT RMB, LMB PRESSES RT + X (PUNCH).",
            "HOLDING RMB (AIM) OR DRIVING KEEPS NORMAL LMB.",
            "OFF: LMB SENDS RT ONLY.",
        ],
        "DARNER_STEER_RAMP" => [
            "ON: A/D STEERING RAMPS SMOOTHLY WHILE DRIVING.",
            "ON FOOT AND IN AIRCRAFT STAY INSTANT.",
            "OFF: A/D JUMPS TO FULL STEERING AT ONCE.",
        ],
        "DARNER_WHEEL_TOGGLE" => [
            "ON: PRESS TAB ONCE TO OPEN WEAPON WHEEL; TAB OR LMB",
            "CLOSES IT. OFF: HOLD TAB WHILE THE WHEEL IS OPEN.",
            "",
        ],
        _ => return None,
    })
}

pub(super) fn apply_mnk_live(var: &str, value: &str) -> bool {
    match var {
        "DARNER_LMB_MELEE" => {
            crate::set_lmb_melee_hip(value != "0");
            true
        }
        "DARNER_STEER_RAMP" => {
            crate::set_steer_ramp(value != "0");
            true
        }
        "DARNER_WHEEL_TOGGLE" => {
            crate::set_wheel_toggle(value == "1");
            true
        }
        _ => false,
    }
}

#[cfg(test)]
pub(super) fn edited(text: &str, name: &str, value: &str) -> String {
    with(text, name, value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_catalog_merges_overrides_and_falls_back_to_english() {
        let mut langs = Vec::new();
        parse_lang_into(SHIPPED_LANG, &mut langs);
        let base = langs.len();
        assert!(base >= 10, "expected standard languages in binds_lang.toml");
        parse_lang_into("[xx]\nname = \"TESTLANG\"\ntitle = \"TEST TITLE\"\n", &mut langs);
        let cat = Catalog::from_packs(langs);
        assert_eq!(cat.len(), base + 1);
        assert_eq!(cat.lang_name(base), "TESTLANG");
        assert_eq!(cat.tr(base, "title"), "TEST TITLE");
        assert_eq!(cat.tr(base, "row.MoveUp"), "MOVE FORWARD");
    }
}
