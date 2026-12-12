//! Direct, non-forcing DVFS requests for JX402 1.0.0.73 only.
//! A forced abort can skip the release of an active request until the next reboot.

use core::{ffi::c_char, mem::transmute, ptr::read_volatile};

use cmf_wp2_app::Api;

use crate::{boost::ScrollBoost, firmware};

const SET: usize = 0x1012_1d91;
const UNSET: usize = 0x1012_1db9;
const TOUCH_LEVEL: u8 = 60;

pub fn scroll_boost(api: &Api) -> ScrollBoost<impl FnMut(bool) -> bool> {
    let supported = firmware::supports_dvfs(api);
    ScrollBoost::new(move |enable| {
        if !supported {
            return false;
        }

        // SAFETY: the NOR signature covers both wrappers, their common
        // implementation and the two possible RAM tables. Only the app
        // thread calls these Thumb functions, outside display leases.
        unsafe {
            // The wrappers also return success when globally locked. Skip
            // that case so we never intentionally subtract another vote.
            if read_volatile(0x3805_30fb as *const u8) != 0 || (enable && !can_request()) {
                return false;
            }

            let address = if enable { SET } else { UNSET };
            let change: unsafe extern "C" fn(u32, *const c_char) -> i32 = transmute(address);
            change(u32::from(TOUCH_LEVEL), c"reader".as_ptr()) == 0
        }
    })
}

// A saturated counter also returns success without taking a reference.
// These reads are advisory. Only the firmware updates the shared counter.
unsafe fn can_request() -> bool {
    const CONTEXT: usize = 0x3802_a24c;
    const STRIDE: usize = 14;

    // SAFETY: caller verified the profile initializer. Check the pointer
    // and entry count before reading either static five-entry table.
    unsafe {
        let table = read_volatile((CONTEXT + 0x20) as *const usize);
        if !matches!(table, 0x3800_2654 | 0x3800_269a)
            || read_volatile((CONTEXT + 0x1a) as *const u8) != 5
        {
            return false;
        }

        for index in 0..5 {
            let entry = table + index * STRIDE;
            if read_volatile(entry as *const u8) == TOUCH_LEVEL {
                return read_volatile((entry + 1) as *const u8) < u8::MAX;
            }
        }
        false
    }
}
