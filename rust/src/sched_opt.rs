// OPlus sched_assist lowend_plat_opt initialization handler.
//
// Reads `persist.vendor.oplus.sched.lowend_plat_opt` (default enabled = true)
// and writes "1" or "0" to `/proc/oplus_scheduler/sched_assist/lowend_plat_opt`
// if the proc node exists.

use std::fs;
use std::path::Path;

pub const LOWEND_PLAT_OPT_NODE: &str = "/proc/oplus_scheduler/sched_assist/lowend_plat_opt";
pub const LOWEND_PLAT_OPT_PROP: &str = "persist.vendor.oplus.sched.lowend_plat_opt";

pub fn parse_toggle(raw: Option<&str>, default: bool) -> bool {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return default;
    };
    if s.eq_ignore_ascii_case("0")
        || s.eq_ignore_ascii_case("false")
        || s.eq_ignore_ascii_case("off")
        || s.eq_ignore_ascii_case("no")
    {
        return false;
    }
    if s.eq_ignore_ascii_case("1")
        || s.eq_ignore_ascii_case("true")
        || s.eq_ignore_ascii_case("on")
        || s.eq_ignore_ascii_case("yes")
    {
        return true;
    }
    default
}

pub fn apply_lowend_plat_opt_at(node: &str, prop_val: Option<&str>) -> Option<bool> {
    if !Path::new(node).exists() {
        return None;
    }
    let enabled = parse_toggle(prop_val, true);
    let val = if enabled { "1" } else { "0" };
    fs::write(node, val).ok()?;
    Some(enabled)
}

#[cfg(target_os = "android")]
mod sys_prop {
    use std::ffi::{c_void, CString};
    use std::os::raw::{c_char, c_int};

    extern "C" {
        fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int;
        fn __system_property_find(name: *const c_char) -> *const c_void;
        fn __system_property_wait(
            pi: *const c_void,
            old_serial: u32,
            new_serial: *mut u32,
            relative_timeout: *const c_void,
        ) -> bool;
    }

    pub fn read(name: &str) -> Option<String> {
        let c_name = CString::new(name).ok()?;
        let mut buf = [0u8; 92];
        let len =
            unsafe { __system_property_get(c_name.as_ptr(), buf.as_mut_ptr() as *mut c_char) };
        if len <= 0 {
            return None;
        }
        let n = (len as usize).min(buf.len() - 1);
        Some(String::from_utf8_lossy(&buf[..n]).into_owned())
    }

    pub fn watch_loop(name: &str, mut on_change: impl FnMut()) {
        let Ok(c_name) = CString::new(name) else {
            return;
        };
        let mut global_serial: u32 = 0;
        loop {
            let pi = unsafe { __system_property_find(c_name.as_ptr()) };
            if pi.is_null() {
                let mut new_serial: u32 = 0;
                unsafe {
                    __system_property_wait(
                        std::ptr::null(),
                        global_serial,
                        &mut new_serial,
                        std::ptr::null(),
                    );
                }
                global_serial = new_serial;
                continue;
            }
            on_change();
            let mut prop_serial: u32 = 0;
            loop {
                let mut new_serial: u32 = 0;
                let ok = unsafe {
                    __system_property_wait(pi, prop_serial, &mut new_serial, std::ptr::null())
                };
                if !ok {
                    break;
                }
                prop_serial = new_serial;
                on_change();
            }
        }
    }
}

#[cfg(not(target_os = "android"))]
mod sys_prop {
    pub fn read(_name: &str) -> Option<String> {
        None
    }
}

pub fn init_lowend_plat_opt() -> Option<bool> {
    let prop_val = sys_prop::read(LOWEND_PLAT_OPT_PROP);
    apply_lowend_plat_opt_at(LOWEND_PLAT_OPT_NODE, prop_val.as_deref())
}

#[cfg(target_os = "android")]
pub fn spawn_lowend_plat_opt_watcher() {
    if !Path::new(LOWEND_PLAT_OPT_NODE).exists() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("lowend_opt".into())
        .spawn(|| {
            sys_prop::watch_loop(LOWEND_PLAT_OPT_PROP, || {
                let _ = init_lowend_plat_opt();
            });
        });
}

#[cfg(not(target_os = "android"))]
pub fn spawn_lowend_plat_opt_watcher() {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parse_toggle_handles_defaults_and_aliases() {
        assert!(parse_toggle(None, true));
        assert!(parse_toggle(Some("  "), true));
        assert!(!parse_toggle(Some("0"), true));
        assert!(!parse_toggle(Some("FALSE"), true));
        assert!(!parse_toggle(Some("off"), true));
        assert!(!parse_toggle(Some("no"), true));
        assert!(parse_toggle(Some("1"), false));
        assert!(parse_toggle(Some("true"), false));
        assert!(parse_toggle(Some("ON"), false));
        assert!(parse_toggle(Some("invalid"), true));
    }

    #[test]
    fn apply_writes_one_or_zero_to_existing_node() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("lowend_plat_opt_test_{nanos}"));
        let path_str = path.to_str().unwrap();
        fs::write(&path, "0").unwrap();

        assert_eq!(apply_lowend_plat_opt_at(path_str, None), Some(true));
        assert_eq!(fs::read_to_string(&path).unwrap(), "1");

        assert_eq!(apply_lowend_plat_opt_at(path_str, Some("0")), Some(false));
        assert_eq!(fs::read_to_string(&path).unwrap(), "0");

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn apply_returns_none_when_node_missing() {
        assert_eq!(
            apply_lowend_plat_opt_at("/tmp/nonexistent_lowend_plat_opt_node_xyz", None),
            None
        );
    }
}
