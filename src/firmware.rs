//! JX402 1.0.0.73. Check each group of functions independently, since
//! scrolling can run at normal speed when the DVFS code is unrecognised.

use core::{ops::Range, ptr};

use cmf_wp2_app::Api;

fn byte(address: usize) -> u8 {
    // SAFETY: private callers use only fixed ranges in the WP2's mapped NOR.
    unsafe { ptr::read_volatile(address as *const u8) }
}

fn matches(address: usize, expected: &[u8]) -> bool {
    expected
        .iter()
        .enumerate()
        .all(|(index, &value)| byte(address + index) == value)
}

fn compatible(api: &Api) -> bool {
    cfg!(all(target_arch = "arm", target_os = "none"))
        && (api.abi, api.width, api.height) == (1, 466, 466)
        && matches(0x1020_3a35, b"1.0.0.73\0")
}

// FNV-1a over the relevant functions tolerates loader patches elsewhere.
fn fingerprint(ranges: impl IntoIterator<Item = Range<usize>>) -> u32 {
    let mut hash = 0x811c_9dc5u32;
    for range in ranges {
        for address in range {
            hash = (hash ^ u32::from(byte(address))).wrapping_mul(0x0100_0193);
        }
    }
    hash
}

pub fn supports_font(api: &Api, path: &[u8]) -> bool {
    // FS wrappers, SDFS dispatch table and implementation.
    let ranges = [
        0x1010_6fa0..0x1010_73a4,
        0x101f_5cd8..0x101f_5cf8,
        0x101b_b982..0x101b_ba92,
        0x100f_59a8..0x100f_5c00,
        0x100f_6100..0x100f_63d0,
    ];
    compatible(api) && matches(0x1020_1dee, path) && fingerprint(ranges) == 0x82a7_5dee
}

pub fn supports_dvfs(api: &Api) -> bool {
    // Lookup, level update, set/unset wrappers and profile table setup.
    compatible(api) && fingerprint(core::iter::once(0x1012_1b70..0x1012_1fbc)) == 0x4317_9ffd
}

pub fn supports_storage(api: &Api) -> bool {
    // FAT rename, opendir, readdir and closedir. File reads already use
    // the wrappers verified at font startup.
    compatible(api) && fingerprint(core::iter::once(0x1010_7704..0x1010_7eb0)) == 0xc346_6b18
}
