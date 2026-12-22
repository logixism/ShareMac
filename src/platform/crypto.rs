//! SHA-256 and HMAC from CommonCrypto, which is part of libSystem.

use std::ffi::{c_int, c_void};

/// `CC_SHA256_CTX`: 104 bytes.
type Context = [u64; 13];

/// `kCCHmacAlgSHA256`
const HMAC_ALGORITHM_SHA256: u32 = 2;

unsafe extern "C" {
    fn CC_SHA256_Init(context: *mut Context) -> c_int;
    fn CC_SHA256_Update(context: *mut Context, data: *const c_void, length: u32) -> c_int;
    fn CC_SHA256_Final(digest: *mut u8, context: *mut Context) -> c_int;
    fn CCHmac(
        algorithm: u32,
        key: *const c_void,
        key_length: usize,
        data: *const c_void,
        data_length: usize,
        mac: *mut c_void,
    );
}

/// An incremental SHA-256 hash.
pub struct Sha256 {
    context: Context,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        let mut context = [0; 13];
        // SAFETY: `context` has the size and at least the alignment of a CC_SHA256_CTX.
        unsafe { CC_SHA256_Init(&mut context) };
        Self { context }
    }

    pub fn update(&mut self, data: &[u8]) {
        // One call takes at most a u32 of bytes.
        for part in data.chunks(u32::MAX as usize) {
            // SAFETY: the context is initialised, and `part` is readable for the length passed, which fits a u32.
            unsafe { CC_SHA256_Update(&mut self.context, part.as_ptr().cast(), part.len() as u32) };
        }
    }

    pub fn finish(mut self) -> [u8; 32] {
        let mut digest = [0; 32];
        // SAFETY: the context is initialised, and a SHA-256 digest is 32 bytes.
        unsafe { CC_SHA256_Final(digest.as_mut_ptr(), &mut self.context) };
        digest
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(data);
    hash.finish()
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = [0; 32];
    // SAFETY: both inputs are readable for the lengths passed, and an HMAC-SHA-256 is 32 bytes.
    unsafe {
        CCHmac(
            HMAC_ALGORITHM_SHA256,
            key.as_ptr().cast(),
            key.len(),
            data.as_ptr().cast(),
            data.len(),
            mac.as_mut_ptr().cast(),
        );
    }
    mac
}

/// Lower-case hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0F)]));
    }
    text
}
