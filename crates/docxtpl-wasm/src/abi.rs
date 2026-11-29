//! The raw WebAssembly ABI shared by every export: the host allocates input
//! buffers with `docxtpl_alloc`, calls an export, then reads the output (the
//! result, or a UTF-8 error message) through `docxtpl_output_ptr` and
//! `docxtpl_output_len` before releasing what it allocated with
//! `docxtpl_free`.
//!
//! The output stays valid until the next export call, which releases it as
//! it starts, so a call never holds the previous result while it works. An
//! input range that points into the previous output (a host passing a result
//! straight back) keeps it alive until that call returns. A host that has
//! copied the output can release it at once with `docxtpl_output_clear`.
//!
//! A crate that embeds this one adds its own exports with
//! [`export_bytes!`](crate::export_bytes), which writes the unsafe pointer
//! handling and reports the result with [`finish`]. An export that returns
//! more than bytes frames them with [`envelope`].

use std::cell::RefCell;

thread_local! {
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// The previous output, kept while the current call reads it as an input.
#[must_use = "an output held for an input must live until the call returns"]
pub struct Held(#[allow(dead_code)] Vec<u8>);

/// Start an export call: release the previous output, unless one of
/// `inputs` (pointer and length pairs) points into it, in which case it is
/// returned to be kept until the call returns. [`export_bytes!`] calls this.
pub fn begin(inputs: &[(*const u8, usize)]) -> Held {
    OUTPUT.with(|slot| {
        let output = std::mem::take(&mut *slot.borrow_mut());
        let start = output.as_ptr() as usize;
        let end = start + output.capacity();
        let borrowed = output.capacity() > 0 && inputs.iter().any(|&(pointer, len)| {
            let pointer = pointer as usize;
            len > 0 && pointer < end && pointer.saturating_add(len) > start
        });
        Held(if borrowed { output } else { Vec::new() })
    })
}

/// Release the output now, once the host has copied it.
#[unsafe(no_mangle)]
pub extern "C" fn docxtpl_output_clear() {
    OUTPUT.with(|slot| *slot.borrow_mut() = Vec::new());
}

/// Store an export's result as the output: 0 with the bytes, or 1 with the
/// error message.
pub fn finish(result: Result<Vec<u8>, String>) -> u32 {
    let (status, output) = match result { Ok(bytes) => (0, bytes), Err(message) => (1, message.into_bytes()) };
    OUTPUT.with(|slot| *slot.borrow_mut() = output);
    status
}

/// Borrow an input range passed by the host.
///
/// # Safety
/// The range must be readable for `len` bytes for the duration of the call.
pub unsafe fn input<'a>(pointer: *const u8, len: usize) -> &'a [u8] {
    unsafe { std::slice::from_raw_parts(pointer, len) }
}

/// Allocate `len` bytes owned by the caller; release with `docxtpl_free`.
#[unsafe(no_mangle)]
pub extern "C" fn docxtpl_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u8>::with_capacity(len.max(1));
    let pointer = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    pointer
}

/// Release a buffer obtained from `docxtpl_alloc` with the same length.
///
/// # Safety
/// `pointer` must come from `docxtpl_alloc(len)` and not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn docxtpl_free(pointer: *mut u8, len: usize) {
    drop(unsafe { Vec::from_raw_parts(pointer, 0, len.max(1)) });
}

#[unsafe(no_mangle)]
pub extern "C" fn docxtpl_output_ptr() -> *const u8 {
    OUTPUT.with(|slot| slot.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn docxtpl_output_len() -> usize {
    OUTPUT.with(|slot| slot.borrow().len())
}

/// Frame a result that is more than bytes: a 4-byte little-endian length,
/// that many bytes of UTF-8 JSON (`header`), then `body`. A host reads the
/// length, parses the JSON and takes the rest as the body, so one export can
/// return a document together with what the caller must know about it.
pub fn envelope(header: &serde_json::Value, body: &[u8]) -> Vec<u8> {
    let header = header.to_string().into_bytes();
    let mut out = Vec::with_capacity(4 + header.len() + body.len());
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(body);
    out
}

/// [`envelope`] taking the body by value: the header is written in front of
/// it inside the body's own buffer (grown in place when the allocator can),
/// instead of copying the body into a second buffer of the same size.
pub fn envelope_owned(header: &serde_json::Value, mut body: Vec<u8>) -> Vec<u8> {
    let header = header.to_string().into_bytes();
    let prefix = 4 + header.len();
    let len = body.len();
    body.reserve_exact(prefix);
    body.resize(len + prefix, 0);
    body.copy_within(..len, prefix);
    body[..4].copy_from_slice(&(header.len() as u32).to_le_bytes());
    body[4..prefix].copy_from_slice(&header);
    body
}

/// Export a function over byte slices to the host.
///
/// The export takes one `(pointer, length)` pair per input and returns 0 with
/// the result, or 1 with the error message, in the output buffer (see
/// [`finish`]). The body receives the inputs as `&[u8]` and returns
/// `Result<Vec<u8>, String>`.
///
/// ```ignore
/// docxtpl_wasm::export_bytes!(
///     /// Render a template with a payload.
///     my_render, |template, payload| render(template, payload)
/// );
/// docxtpl_wasm::export_bytes!(my_convert, |docx| convert(docx));
/// docxtpl_wasm::export_bytes!(my_status, || Ok(status().into_bytes()));
/// ```
#[macro_export]
macro_rules! export_bytes {
    ($(#[$meta:meta])* $name:ident, |$first:ident, $second:ident| $body:expr) => {
        $(#[$meta])*
        ///
        /// Returns 0 with the result, or 1 with the error message.
        ///
        /// # Safety
        /// Both input ranges must be readable for their lengths.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name($first: *const u8, first_len: usize,
            $second: *const u8, second_len: usize) -> u32 {
            let _held = $crate::abi::begin(&[($first, first_len), ($second, second_len)]);
            let ($first, $second) = unsafe {
                ($crate::abi::input($first, first_len), $crate::abi::input($second, second_len))
            };
            $crate::abi::finish($body)
        }
    };
    ($(#[$meta:meta])* $name:ident, |$only:ident| $body:expr) => {
        $(#[$meta])*
        ///
        /// Returns 0 with the result, or 1 with the error message.
        ///
        /// # Safety
        /// The input range must be readable for its length.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name($only: *const u8, only_len: usize) -> u32 {
            let _held = $crate::abi::begin(&[($only, only_len)]);
            let $only = unsafe { $crate::abi::input($only, only_len) };
            $crate::abi::finish($body)
        }
    };
    ($(#[$meta:meta])* $name:ident, || $body:expr) => {
        $(#[$meta])*
        ///
        /// Returns 0 with the result, or 1 with the error message.
        #[unsafe(no_mangle)]
        pub extern "C" fn $name() -> u32 {
            let _held = $crate::abi::begin(&[]);
            $crate::abi::finish($body)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output() -> Vec<u8> {
        unsafe { std::slice::from_raw_parts(docxtpl_output_ptr(), docxtpl_output_len()) }.to_vec()
    }

    #[test]
    fn a_call_releases_the_previous_output_unless_it_reads_it() {
        finish(Ok(b"first result".to_vec()));
        let held = begin(&[(b"other".as_ptr(), 5)]);
        assert!(held.0.is_empty());
        assert_eq!(docxtpl_output_len(), 0);

        finish(Ok(b"second result".to_vec()));
        let pointer = docxtpl_output_ptr();
        let held = begin(&[(std::ptr::null(), 0), (unsafe { pointer.add(7) }, 3)]);
        // the input still reads the previous output
        assert_eq!(unsafe { input(pointer, 13) }, b"second result");
        assert_eq!(held.0, b"second result");
        finish(Ok(b"third".to_vec()));
        drop(held);
        assert_eq!(output(), b"third");
        docxtpl_output_clear();
        assert_eq!(docxtpl_output_len(), 0);
    }

    #[test]
    fn owned_envelope_frames_like_the_copying_one() {
        let header = serde_json::json!({"sections": [1, 2], "name": "x"});
        for body in [Vec::new(), b"%PDF-1.7 body".to_vec(), vec![7u8; 100_000]] {
            assert_eq!(envelope_owned(&header, body.clone()), envelope(&header, &body));
        }
    }
}
