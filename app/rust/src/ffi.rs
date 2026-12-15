use std::ptr;

#[unsafe(no_mangle)]
pub extern "C" fn fmc_alloc(len: u32) -> *mut u8 {
    if len as usize > isize::MAX as usize {
        return ptr::null_mut();
    }
    Box::into_raw(vec![0u8; len as usize].into_boxed_slice()).cast()
}

/// # Safety
/// Pass the original pointer and size of a live allocation from this module,
/// or null. For an invoke result the size includes the four-byte prefix.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fmc_free(ptr: *mut u8, len: u32) {
    if !ptr.is_null() {
        let slice = ptr::slice_from_raw_parts_mut(ptr, len as usize);
        // SAFETY: the caller passes the exact allocation returned by Box::into_raw.
        drop(unsafe { Box::from_raw(slice) });
    }
}

/// # Safety
/// For non-empty input, bytes must point to a readable slice of len bytes
/// that is not modified or freed until this function returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fmc_invoke(op: i32, bytes: *const u8, len: u32) -> *mut u8 {
    let input = if len == 0 {
        &[]
    } else if bytes.is_null() || len as usize > isize::MAX as usize {
        return ptr::null_mut();
    } else {
        // SAFETY: the caller keeps the input readable throughout this call.
        unsafe { std::slice::from_raw_parts(bytes, len as usize) }
    };
    let Ok(data) = super::invoke(op, input) else {
        return ptr::null_mut();
    };
    if data.len() > (u32::MAX as usize).min(isize::MAX as usize) - 4 {
        return ptr::null_mut();
    }
    let mut output = Vec::with_capacity(data.len() + 4);
    output.extend((data.len() as u32).to_le_bytes());
    output.extend(data);
    Box::into_raw(output.into_boxed_slice()).cast()
}
