//! HDR: whether a window takes it, and what the host says of its picture.

use std::ffi::{c_char, c_void};
use std::ptr::null_mut;

use super::vk::{Surface, load};
use super::{slot, sys};

/// Whether `surface` takes linear extended-range pictures as half floats,
/// the one HDR output of SDL's Vulkan renderer. Without the pair SDL takes
/// the first format there is and still writes linear values into it: wrong
/// colours, silently.
pub(super) fn takes(
    get: unsafe extern "C" fn(*mut c_void, *const c_char) -> sys::PFN_vkVoidFunction,
    ctx: &sys::AVVulkanDeviceContext,
    surface: &Surface,
) -> Result<bool, String> {
    // SAFETY: the function of its name on FFmpeg's physical device; the
    // array has the length the first call named.
    unsafe {
        let list: sys::PFN_vkGetPhysicalDeviceSurfaceFormatsKHR = load(
            get,
            surface.instance,
            c"vkGetPhysicalDeviceSurfaceFormatsKHR",
        )?;
        let list = list.ok_or("no vkGetPhysicalDeviceSurfaceFormatsKHR")?;
        let mut n = 0;
        list(ctx.phys_dev, surface.raw as _, &mut n, null_mut());
        let mut formats = vec![sys::VkSurfaceFormatKHR::default(); n as usize];
        let rc = list(ctx.phys_dev, surface.raw as _, &mut n, formats.as_mut_ptr());
        if rc != sys::VK_SUCCESS {
            return Err(format!("vkGetPhysicalDeviceSurfaceFormatsKHR {rc}"));
        }
        Ok(formats.iter().take(n as usize).any(|f| {
            f.format == sys::VK_FORMAT_R16G16B16A16_SFLOAT
                && f.colorSpace == sys::VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT
        }))
    }
}

/// The host's HDR mode or the values of its picture changed.
pub(super) extern "C" fn cl_hdr(_on: bool) {
    // SAFETY: a plain struct of integers, filled by the library.
    let said = unsafe {
        let mut m: sys::SS_HDR_METADATA = std::mem::zeroed();
        sys::LiGetHdrMetadata(&mut m).then_some(m)
    };
    if let (Some(m), Some(c)) = (said, slot()) {
        c.peak(crate::hdr::peak(
            m.maxContentLightLevel,
            m.maxDisplayLuminance,
        ));
    }
}
