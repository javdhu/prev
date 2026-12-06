use std::ffi::c_void;
use std::ptr;

const Z_OK: i32 = 0;
const Z_STREAM_END: i32 = 1;
const Z_NO_FLUSH: i32 = 0;

#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: u32,
    total_in: usize,
    next_out: *mut u8,
    avail_out: u32,
    total_out: usize,
    msg: *const u8,
    state: *mut c_void,
    zalloc: *const c_void,
    zfree: *const c_void,
    opaque: *mut c_void,
    data_type: i32,
    adler: usize,
    reserved: usize,
}

unsafe extern "C" {
    fn zlibVersion() -> *const u8;
    fn compressBound(source_len: usize) -> usize;
    fn compress2(
        dest: *mut u8,
        dest_len: *mut usize,
        source: *const u8,
        source_len: usize,
        level: i32,
    ) -> i32;
    fn inflateInit2_(
        strm: *mut ZStream,
        window_bits: i32,
        version: *const u8,
        stream_size: i32,
    ) -> i32;
    fn inflate(strm: *mut ZStream, flush: i32) -> i32;
    fn inflateEnd(strm: *mut ZStream) -> i32;
}

/// Fast zlib compression (default level 1 for KGP f=32,o=z speed).
pub fn compress_zlib(src: &[u8], level: i32) -> Result<Vec<u8>, String> {
    let bound = unsafe { compressBound(src.len()) };
    let mut dst = vec![0u8; bound.max(64)];
    let mut dst_len = dst.len();
    let rc = unsafe {
        compress2(
            dst.as_mut_ptr(),
            &mut dst_len,
            src.as_ptr(),
            src.len(),
            level.clamp(0, 9),
        )
    };
    if rc != Z_OK {
        return Err(format!("zlib compress2 failed: {rc}"));
    }
    dst.truncate(dst_len);
    Ok(dst)
}

fn inflate_with_wbits(src: &[u8], window_bits: i32, max_output: usize) -> Result<Vec<u8>, String> {
    let mut strm = ZStream {
        next_in: src.as_ptr(),
        avail_in: src.len().min(u32::MAX as usize) as u32,
        total_in: 0,
        next_out: ptr::null_mut(),
        avail_out: 0,
        total_out: 0,
        msg: ptr::null(),
        state: ptr::null_mut(),
        zalloc: ptr::null(),
        zfree: ptr::null(),
        opaque: ptr::null_mut(),
        data_type: 0,
        adler: 0,
        reserved: 0,
    };

    let rc = unsafe {
        inflateInit2_(
            &mut strm,
            window_bits,
            zlibVersion(),
            std::mem::size_of::<ZStream>() as i32,
        )
    };
    if rc != Z_OK {
        return Err(format!("zlib inflateInit2 failed: {rc}"));
    }

    let mut out = Vec::with_capacity((src.len() * 3).clamp(1024, 1 << 20));
    let mut chunk = vec![0u8; 32768];
    let mut result = Ok(());

    loop {
        strm.next_out = chunk.as_mut_ptr();
        strm.avail_out = chunk.len() as u32;
        let ret = unsafe { inflate(&mut strm, Z_NO_FLUSH) };
        let produced = chunk.len() - strm.avail_out as usize;
        if out.len() + produced > max_output {
            result = Err(format!("zlib inflate exceeded cap ({max_output} bytes)"));
            break;
        }
        out.extend_from_slice(&chunk[..produced]);
        if ret == Z_STREAM_END {
            break;
        }
        if ret != Z_OK {
            result = Err(format!("zlib inflate error: {ret}"));
            break;
        }
        if produced == 0 && strm.avail_in == 0 {
            result = Err("zlib inflate truncated input".into());
            break;
        }
    }

    unsafe {
        let _ = inflateEnd(&mut strm);
    }
    result?;
    Ok(out)
}

/// Decompress zlib-wrapped stream (e.g. PNG IDAT, KGP o=z).
pub fn inflate_zlib(src: &[u8], max_output: usize) -> Result<Vec<u8>, String> {
    inflate_with_wbits(src, 15, max_output)
}

/// Decompress raw deflate stream (e.g. ZIP entries).
pub fn inflate_raw(src: &[u8], max_output: usize) -> Result<Vec<u8>, String> {
    inflate_with_wbits(src, -15, max_output)
}

/// Decompress gzip or zlib auto-detected stream.
pub fn inflate_gzip(src: &[u8], max_output: usize) -> Result<Vec<u8>, String> {
    inflate_with_wbits(src, 15 + 32, max_output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zlib_roundtrip_works() {
        let input = b"hello kitty graphics zlib compression ".repeat(50);
        let compressed = compress_zlib(&input, 1).unwrap();
        assert!(compressed.len() < input.len() / 5);
        let decompressed = inflate_zlib(&compressed, 1 << 20).unwrap();
        assert_eq!(decompressed, input);
    }
}
