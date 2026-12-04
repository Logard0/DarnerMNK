//! DarnerMNK default `bindings.ini` auto-migration and prompt selection helpers.

use std::io::Write;
use std::path::Path;

/// The default mouse and keyboard bindings shipped by DarnerMNK.
pub(crate) const MNK_BINDINGS: &str = include_str!("../../../bindings.ini");

/// Marker line identifying DarnerMNK default layouts; unmarked upstream files
/// are upgraded once with a `.bak` backup on next launch.
pub(crate) const MNK_BINDINGS_MARKER: &str = "# DarnerMNK-Layout = 1";

/// Writes [`MNK_BINDINGS`] to `file` when missing, or upgrades an unmarked
/// legacy file once (saving non-empty contents to `bindings.ini.bak`).
/// Returns `Ok(true)` when an existing legacy file was replaced.
pub(crate) fn default_bindings(file: &Path) -> std::io::Result<bool> {
    match std::fs::OpenOptions::new().write(true).create_new(true).open(file) {
        Ok(mut new) => {
            new.write_all(MNK_BINDINGS.as_bytes())?;
            Ok(false)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let Ok(existing) = std::fs::read_to_string(file) else {
                return Ok(false);
            };
            if existing.lines().any(|l| l.trim() == MNK_BINDINGS_MARKER) {
                return Ok(false);
            }
            if !existing.trim().is_empty() {
                let _ = std::fs::write(file.with_extension("ini.bak"), existing.as_bytes());
            }
            std::fs::write(file, MNK_BINDINGS.as_bytes())?;
            Ok(true)
        }
        Err(e) => Err(e),
    }
}

/// Extra DarnerMNK `CONTROLS` env vars preserved by `darner play`.
pub(crate) fn is_mnk_player_setting(key: &str) -> bool {
    matches!(key, "DARNER_LMB_MELEE" | "DARNER_STEER_RAMP" | "DARNER_WHEEL_TOGGLE")
}

/// Keyboard prompts are active by default unless explicitly opted out via
/// `DARNER_MNK=0` or a controller-only `DARNER_CONTROLS` selection.
#[cfg(any(windows, test))]
pub(crate) fn keyboard_selected_by(controls: Option<&str>, mnk: Option<&str>) -> bool {
    if controls.is_some_and(|c| c.eq_ignore_ascii_case("gamepad") || c.eq_ignore_ascii_case("dualsense")) {
        return false;
    }
    controls.is_some_and(|c| c.eq_ignore_ascii_case("keyboard")) || mnk != Some("0")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_bindings_upgrades_legacy_once_and_preserves_marked() {
        let home = std::env::temp_dir().join(format!("darner-mnk-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let file = home.join("bindings.ini");
        let bak = home.join("bindings.ini.bak");
        assert!(!default_bindings(&file).unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), MNK_BINDINGS);

        let marked = format!("{MNK_BINDINGS_MARKER}\nY = E\nSensitivity = 0.3\n");
        std::fs::write(&file, &marked).unwrap();
        assert!(!default_bindings(&file).expect("marked file is kept"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), marked);

        let legacy = "Y = E\nSensitivity = 0.3\n";
        std::fs::write(&file, legacy).unwrap();
        assert!(default_bindings(&file).expect("legacy file is upgraded"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), MNK_BINDINGS);
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), legacy);
        assert!(!default_bindings(&file).unwrap());

        let _ = std::fs::remove_file(&bak);
        std::fs::write(&file, "").unwrap();
        assert!(default_bindings(&file).unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), MNK_BINDINGS);
        assert!(!bak.exists());

        let nowhere = home.join("gone").join("bindings.ini");
        assert!(default_bindings(&nowhere).is_err());
        assert!(!nowhere.exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn keyboard_prompts_default_on_unless_opted_out() {
        assert!(keyboard_selected_by(Some("keyboard"), None));
        assert!(keyboard_selected_by(None, Some("1")));
        assert!(keyboard_selected_by(None, None));
        assert!(!keyboard_selected_by(None, Some("0")));
        assert!(!keyboard_selected_by(Some("gamepad"), Some("1")));
        assert!(!keyboard_selected_by(Some("gamepad"), None));
        assert!(!keyboard_selected_by(Some("dualsense"), Some("0")));
    }
}
