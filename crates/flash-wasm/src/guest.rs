//! Reading and writing a plugin's linear memory.

use wasmi::Caller;

use crate::{PluginStoreData, WasmError, WasmPlugin};

/// Writes `bytes` into guest linear memory using `flash_alloc`.
pub(crate) fn write_guest(plugin: &mut WasmPlugin, bytes: &[u8]) -> Result<(i32, i32), WasmError> {
    let len =
        i32::try_from(bytes.len()).map_err(|_| WasmError::Runtime("buffer too large".into()))?;
    if len == 0 {
        return Ok((0, 0));
    }
    let ptr = plugin
        .alloc
        .call(&mut plugin.store, len)
        .map_err(|e| WasmError::Runtime(format!("flash_alloc failed: {e}")))?;
    plugin
        .memory
        .write(&mut plugin.store, ptr as usize, bytes)
        .map_err(|e| WasmError::Runtime(format!("guest memory write failed: {e}")))?;
    Ok((ptr, len))
}

/// Frees a guest buffer if `flash_dealloc` is exported.
pub(crate) fn free_guest(plugin: &mut WasmPlugin, ptr: i32, len: i32) {
    if len > 0
        && let Some(dealloc) = plugin.dealloc
    {
        let _ = dealloc.call(&mut plugin.store, (ptr, len));
    }
}

/// Reads bytes from guest linear memory inside a host function.
pub(crate) fn read_bytes(
    caller: &Caller<'_, PluginStoreData>,
    ptr: i32,
    len: i32,
) -> Option<Vec<u8>> {
    let mem = caller.get_export("memory")?.into_memory()?;
    let start = ptr as u32 as usize;
    let end = start.checked_add(usize::try_from(len).ok()?)?;
    mem.data(caller).get(start..end).map(<[u8]>::to_vec)
}

/// Reads a UTF-8 string from guest linear memory inside a host function.
pub(crate) fn read_str(caller: &Caller<'_, PluginStoreData>, ptr: i32, len: i32) -> Option<String> {
    if len <= 0 {
        return Some(String::new());
    }
    let mem = caller.get_export("memory")?.into_memory()?;
    guest_str(mem.data(caller), ptr, len)
}

/// The UTF-8 string at `ptr..ptr + len` of guest memory `data`. A pointer
/// is a wasm32 address (unsigned). Bounds are checked before anything is
/// copied, so a bad length cannot make the host allocate more than the
/// guest's memory holds.
pub(crate) fn guest_str(data: &[u8], ptr: i32, len: i32) -> Option<String> {
    let start = ptr as u32 as usize;
    let end = start.checked_add(usize::try_from(len).ok()?)?;
    std::str::from_utf8(data.get(start..end)?)
        .ok()
        .map(str::to_owned)
}

/// Writes bytes into a caller-provided `(out_ptr, out_cap)` buffer, returning
/// the number of bytes written (or negative required length if too small).
pub(crate) fn write_out(
    caller: &mut Caller<'_, PluginStoreData>,
    out_ptr: i32,
    out_cap: i32,
    bytes: &[u8],
) -> i32 {
    if bytes.len() > out_cap.max(0) as usize {
        return -(bytes.len() as i32);
    }
    let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
        return -1;
    };
    if mem.write(caller, out_ptr as usize, bytes).is_err() {
        return -1;
    }
    bytes.len() as i32
}

/// Reads and frees the `(ptr << 32) | len` buffer a render callback
/// returned (`0`: none). A buffer over `max` bytes is freed unread, so a
/// misbehaving provider does not leak guest memory every frame.
pub(crate) fn take_returned(plugin: &mut WasmPlugin, packed: i64, max: usize) -> Option<Vec<u8>> {
    if packed == 0 {
        return None;
    }
    let out_ptr = ((packed as u64) >> 32) as u32;
    let out_len = (packed as u64 & 0xFFFF_FFFF) as u32;
    if out_len == 0 {
        return None;
    }
    let mut buf = vec![0u8; (out_len as usize).min(max)];
    let read = out_len as usize <= max
        && plugin
            .memory
            .read(&plugin.store, out_ptr as usize, &mut buf)
            .is_ok();
    free_guest(plugin, out_ptr as i32, out_len as i32);
    read.then_some(buf)
}

#[cfg(test)]
mod guest_memory_tests {
    use super::guest_str;

    #[test]
    fn strings_are_read_inside_guest_memory_only() {
        let mem = b"hello\xffworld";
        assert_eq!(guest_str(mem, 0, 5).as_deref(), Some("hello"));
        assert_eq!(guest_str(mem, 6, 5).as_deref(), Some("world"));
        assert_eq!(guest_str(mem, 11, 0).as_deref(), Some(""));
        // Past the end, a huge length, a negative one: refused, nothing
        // allocated for them.
        assert_eq!(guest_str(mem, 6, 6), None);
        assert_eq!(guest_str(mem, 0, i32::MAX), None);
        assert_eq!(guest_str(mem, 0, -1), None);
        // A negative pointer is an address over 2 GiB, not before 0.
        assert_eq!(guest_str(mem, -1, 1), None);
        // Not UTF-8.
        assert_eq!(guest_str(mem, 4, 3), None);
    }
}
