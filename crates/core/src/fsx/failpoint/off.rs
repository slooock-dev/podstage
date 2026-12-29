use std::io;
use std::path::Path;

/// One write step; never fails without the feature `failpoints`.
#[inline(always)]
pub fn step(_name: &str) -> io::Result<()> {
    Ok(())
}

/// No device is set without the feature `failpoints`.
#[inline(always)]
pub(crate) fn device_of(_path: &Path) -> Option<u64> {
    None
}

/// No device is set without the feature `failpoints`.
#[inline(always)]
pub(crate) fn device_of_folder(_fd: std::os::fd::BorrowedFd<'_>) -> Option<u64> {
    None
}

/// Folders keep their devices without the feature `failpoints`.
#[inline(always)]
pub(crate) fn devices_split() -> bool {
    false
}

/// No mount table is set without the feature `failpoints`.
#[inline(always)]
pub(crate) fn mount_table_of() -> Option<io::Result<Vec<u8>>> {
    None
}

/// A named point between a check and its use; nothing without the
/// feature `failpoints`.
#[inline(always)]
pub fn reached(_name: &str, _path: &Path) {}

/// Runs `f`; steps are never counted without the feature `failpoints`.
#[inline(always)]
pub fn uncounted<T>(f: impl FnOnce() -> T) -> T {
    f()
}
