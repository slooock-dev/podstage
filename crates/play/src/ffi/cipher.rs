//! Which ciphers the RTSP handshake switched on.

/// The control stream's, the picture's and the sound's, as the host's
/// `encryptionSupported` counts them.
const ALL: u32 = 1 | 2 | 4;

unsafe extern "C" {
    /// The library's own result of the handshake (`Connection.c`; not in its
    /// public header, which offers nothing in its place).
    static mut EncryptionFeaturesEnabled: u32;
}

/// Whether the three are on. Only for the callback that ends the handshake's
/// stage: the library writes the value before it, on the same thread.
pub(super) fn all_on() -> bool {
    // SAFETY: an aligned integer of the library that nothing writes during
    // the callback (see above).
    let on = unsafe { (&raw const EncryptionFeaturesEnabled).read() };
    on & ALL == ALL
}
