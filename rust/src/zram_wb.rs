// Android kernel CONFIG_ZRAM_WRITEBACK support for OPlus Performance HAL.
//
// Bridges OSwap / HybridSwap AIDL calls to /sys/block/zram0/{backing_dev,
// mm_stat,disksize,bd_stat,idle,writeback,writeback_limit,writeback_limit_enable}
// and runs a low-overhead periodic writeback thread when a backing_dev is
// attached. When no backing_dev is present, every operation degrades cleanly
// to the stock no-op / -1 behaviour.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

const ZRAM_BACKING_DEV: &str = "/sys/block/zram0/backing_dev";
const ZRAM_MM_STAT: &str = "/sys/block/zram0/mm_stat";
const ZRAM_DISKSIZE: &str = "/sys/block/zram0/disksize";
const ZRAM_BD_STAT: &str = "/sys/block/zram0/bd_stat";
const ZRAM_IDLE: &str = "/sys/block/zram0/idle";
const ZRAM_WRITEBACK: &str = "/sys/block/zram0/writeback";
const ZRAM_WB_LIMIT: &str = "/sys/block/zram0/writeback_limit";
const ZRAM_WB_LIMIT_ENABLE: &str = "/sys/block/zram0/writeback_limit_enable";

const WRITEBACK_INTERVAL_SECS: u64 = 120;

static WB_THREAD_STARTED: AtomicBool = AtomicBool::new(false);
static WB_ENABLED: AtomicBool = AtomicBool::new(true);

fn read_text(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn write_text(path: &str, val: &str) -> bool {
    fs::write(path, val).is_ok()
}

/// True when kernel CONFIG_ZRAM_WRITEBACK has an active backing device.
pub fn is_writeback_active() -> bool {
    match read_text(ZRAM_BACKING_DEV) {
        Some(dev) => !dev.is_empty() && dev != "none",
        None => false,
    }
}

/// OSwap version: 2 when zRAM writeback is active, -1 otherwise (stock fallback).
pub fn get_oswap_version() -> i32 {
    if is_writeback_active() { 2 } else { -1 }
}

/// Emulate hybridswap_zram_para_read(action) over standard zRAM sysfs nodes.
pub fn hybridswap_zram_para_read(action: i32) -> String {
    let active = is_writeback_active();
    match action {
        0 | 1 => if active { "1" } else { "0" }.to_string(),
        2 | 5 => "0".to_string(),
        3 => "1".to_string(),
        4 => {
            let pages = read_text(ZRAM_WB_LIMIT)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            (pages.saturating_mul(4096)).to_string()
        }
        6 => {
            let bytes = read_text(ZRAM_DISKSIZE)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            (bytes / (1024 * 1024)).to_string()
        }
        7 | 8 | 9 => format_zram_stats(),
        _ => String::new(),
    }
}

/// Emulate hybridswap_zram_para_write(action, val) over standard zRAM sysfs nodes.
pub fn hybridswap_zram_para_write(action: i32, val: &str) -> i32 {
    if !is_writeback_active() {
        return -1;
    }
    match action {
        4 => {
            if let Ok(bytes) = val.trim().parse::<u64>() {
                let pages = bytes / 4096;
                if pages > 0 {
                    let _ = write_text(ZRAM_WB_LIMIT_ENABLE, "1");
                    if write_text(ZRAM_WB_LIMIT, &pages.to_string()) {
                        return 0;
                    }
                } else {
                    let _ = write_text(ZRAM_WB_LIMIT_ENABLE, "0");
                    return 0;
                }
            }
            -1
        }
        0 | 1 | 2 | 3 | 5 | 6 => 0,
        _ => 0,
    }
}

fn format_zram_stats() -> String {
    let mut orig: u64 = 0;
    let mut compr: u64 = 0;
    if let Some(mm) = read_text(ZRAM_MM_STAT) {
        let mut it = mm.split_whitespace();
        if let Some(v) = it.next().and_then(|x| x.parse::<u64>().ok()) {
            orig = v;
        }
        if let Some(v) = it.next().and_then(|x| x.parse::<u64>().ok()) {
            compr = v;
        }
    }
    let disksize = read_text(ZRAM_DISKSIZE)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let mut bd_count: u64 = 0;
    let mut bd_reads: u64 = 0;
    let mut bd_writes: u64 = 0;
    if let Some(bd) = read_text(ZRAM_BD_STAT) {
        let mut it = bd.split_whitespace();
        if let Some(v) = it.next().and_then(|x| x.parse::<u64>().ok()) {
            bd_count = v;
        }
        if let Some(v) = it.next().and_then(|x| x.parse::<u64>().ok()) {
            bd_reads = v;
        }
        if let Some(v) = it.next().and_then(|x| x.parse::<u64>().ok()) {
            bd_writes = v;
        }
    }
    format!(
        "zram_orig_data_size: {}\nzram_compr_data_size: {}\nzram_disksize: {}\nbd_count: {}\nbd_reads: {}\nbd_writes: {}\n",
        orig, compr, disksize, bd_count, bd_reads, bd_writes
    )
}

/// Read /proc/nandswap/<name> when present, falling back to zRAM writeback state.
pub fn read_nandswap_proc(name: &str) -> String {
    let n = name.trim();
    if !n.is_empty() && !n.contains('/') && !n.contains("..") {
        if let Ok(s) = fs::read_to_string(format!("/proc/nandswap/{}", n)) {
            if !s.is_empty() {
                return s;
            }
        }
    }
    match n {
        "fn_enable" | "swap_ctl" => {
            if is_writeback_active() && WB_ENABLED.load(Ordering::Relaxed) {
                "1\n".to_string()
            } else {
                "0\n".to_string()
            }
        }
        "dev_life" => "0\n".to_string(),
        "stat_info" => format_zram_stats(),
        _ => String::new(),
    }
}

/// Write /proc/nandswap/<name> when present, falling back to zRAM writeback state.
pub fn write_nandswap_proc(name: &str, val: &str) -> i32 {
    let n = name.trim();
    let v = val.trim();
    if !n.is_empty() && !n.contains('/') && !n.contains("..") {
        if fs::write(format!("/proc/nandswap/{}", n), val).is_ok() {
            if n == "fn_enable" {
                WB_ENABLED.store(v != "0" && !v.eq_ignore_ascii_case("false"), Ordering::Relaxed);
            } else if n == "dev_life" && v == "1" {
                WB_ENABLED.store(false, Ordering::Relaxed);
            }
            return 0;
        }
    }
    match n {
        "fn_enable" => {
            WB_ENABLED.store(v != "0" && !v.eq_ignore_ascii_case("false"), Ordering::Relaxed);
            0
        }
        "dev_life" => {
            if v == "1" {
                WB_ENABLED.store(false, Ordering::Relaxed);
            }
            0
        }
        "swap_ctl" => 0,
        _ => if is_writeback_active() { 0 } else { -1 },
    }
}

/// Emulate hybridswap_memcg_para_read(action, memcg) over zRAM stats.
pub fn hybridswap_memcg_para_read(action: i32, _memcg: &str) -> String {
    if !is_writeback_active() {
        return String::new();
    }
    match action {
        0 | 1 | 2 => format_zram_stats(),
        _ => "0".to_string(),
    }
}

/// Emulate hybridswap_memcg_para_write(action, memcg, val).
pub fn hybridswap_memcg_para_write(_action: i32, _memcg: &str, _val: &str) -> i32 {
    if is_writeback_active() { 0 } else { -1 }
}

/// Spawn the periodic zRAM writeback worker once per process.
/// Flushes incompressible ("huge") pages every cycle and marks/flushes cold
/// ("idle") pages across alternating 120s cycles so hot pages stay in RAM.
pub fn spawn_writeback_thread() {
    if WB_THREAD_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = thread::Builder::new()
        .name("zram-wb".to_string())
        .spawn(|| {
            let mut marked_idle = false;
            loop {
                thread::sleep(Duration::from_secs(WRITEBACK_INTERVAL_SECS));
                if !WB_ENABLED.load(Ordering::Relaxed) || !is_writeback_active() {
                    marked_idle = false;
                    continue;
                }
                let _ = write_text(ZRAM_WRITEBACK, "huge");
                if marked_idle {
                    let _ = write_text(ZRAM_WRITEBACK, "idle");
                    marked_idle = false;
                } else {
                    marked_idle = write_text(ZRAM_IDLE, "all");
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_format_always_contains_expected_keys() {
        let s = format_zram_stats();
        assert!(s.contains("zram_orig_data_size:"));
        assert!(s.contains("zram_compr_data_size:"));
        assert!(s.contains("zram_disksize:"));
        assert!(s.contains("bd_count:"));
    }

    #[test]
    fn nandswap_proc_emulation_handles_dev_life_and_fn_enable() {
        assert_eq!(read_nandswap_proc("dev_life"), "0\n");
        assert_eq!(write_nandswap_proc("fn_enable", "0"), 0);
        assert_eq!(read_nandswap_proc("fn_enable"), "0\n");
        assert_eq!(write_nandswap_proc("fn_enable", "1"), 0);
    }
}
