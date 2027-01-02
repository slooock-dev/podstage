//! FFmpeg's Vulkan pictures on SDL's Vulkan renderer (SDL's
//! `test/testffmpeg_vulkan.c`). The renderer draws on FFmpeg's device and
//! graphics queue. For each frame that draws a picture, [`Vk::begin`] locks
//! its image, and one submit on that queue waits for the decoder's timeline
//! semaphore and moves the image to shader-read layout before SDL's own
//! commands; [`Vk::finish`], after SDL's present, signals the semaphore one
//! step further and unlocks, so the decoder reuses the image only after the
//! renderer has read it. SDL samples the image as it finds it: a missing
//! wait shows half-decoded pictures, a missing layout change garbage, both
//! silently.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};

use podstage_sdlui::sdl3;
use sdl3::render::{Canvas, WindowCanvas};
use sdl3::sys as sdl;
use sdl3::video::Window;

use super::{Device, Picture, sys};

/// Command buffers in flight; each waits for its fence before reuse.
const SLOTS: usize = 4;
const FENCE_WAIT_NS: u64 = 1_000_000_000;
const QUEUE_FAMILY_IGNORED: u32 = !0;

/// The device functions the per-frame submits need.
struct Fns {
    destroy_command_pool: sys::PFN_vkDestroyCommandPool,
    begin_command_buffer: sys::PFN_vkBeginCommandBuffer,
    end_command_buffer: sys::PFN_vkEndCommandBuffer,
    cmd_pipeline_barrier: sys::PFN_vkCmdPipelineBarrier,
    queue_submit: sys::PFN_vkQueueSubmit,
    destroy_fence: sys::PFN_vkDestroyFence,
    wait_for_fences: sys::PFN_vkWaitForFences,
    reset_fences: sys::PFN_vkResetFences,
}

struct Slot {
    cmd: sys::VkCommandBuffer,
    fence: sys::VkFence,
    /// Submitted with its fence, not yet waited for.
    busy: bool,
}

/// The image locked between [`Vk::begin`] and [`Vk::finish`].
struct Locked {
    frames: *mut sys::AVHWFramesContext,
    image: *mut sys::AVVkFrame,
    unlock: unsafe extern "C" fn(*mut sys::AVHWFramesContext, *mut sys::AVVkFrame),
}

/// The per-frame side of Vulkan pictures on the renderer.
pub struct Vk {
    /// Keeps the VkDevice alive for the pool and fences below.
    _device: Device,
    dev: sys::VkDevice,
    queue: sys::VkQueue,
    pool: sys::VkCommandPool,
    slots: Vec<Slot>,
    next: usize,
    fns: Fns,
    locked: Option<Locked>,
}

/// Looks up a Vulkan function and casts it to its type.
///
/// # Safety
/// `T` must be the function pointer type of `name`.
pub(super) unsafe fn load<T: Copy>(
    get: unsafe extern "C" fn(*mut c_void, *const c_char) -> sys::PFN_vkVoidFunction,
    handle: *mut c_void,
    name: &CStr,
) -> Result<T, String> {
    // SAFETY: the caller names the type; an Option of a function pointer
    // and a function pointer share their layout.
    unsafe {
        match get(handle, name.as_ptr()) {
            Some(f) => Ok(std::mem::transmute_copy::<unsafe extern "C" fn(), T>(&f)),
            None => Err(format!("no {}", name.to_string_lossy())),
        }
    }
}

/// A window surface on FFmpeg's instance, destroyed on drop. SDL does not
/// destroy a surface it was given: its owner drops this after the renderer,
/// whose swapchain presents to it. The device reference keeps FFmpeg's
/// instance until then; a surface left past its instance breaks Vulkan's
/// rules.
pub struct Surface {
    pub(super) raw: sdl::vulkan::VkSurfaceKHR,
    pub(super) instance: *mut c_void,
    _device: Device,
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: a surface this owns, on the instance `_device` keeps; no
        // renderer presents to it any more (see the type).
        unsafe { sdl::vulkan::SDL_Vulkan_DestroySurface(self.instance as _, self.raw, null()) }
    }
}

/// SDL's Vulkan renderer on `window`, drawing with `device` (made by
/// `Device::vulkan`) on its first graphics queue, which must present to
/// the window, with the window's surface. `hdr`: with an extended-range
/// output, which fails on a surface without one. A renderer that does not
/// open hands the window back with the error.
pub fn vulkan_renderer(
    window: Window,
    device: &Device,
    hdr: bool,
) -> Result<(WindowCanvas, Vk, Surface), (Window, String)> {
    let Some(ctx) = device.vulkan_context() else {
        return Err((window, "not a Vulkan device".to_owned()));
    };
    let Some(get) = ctx.get_proc_addr else {
        return Err((window, "no vkGetInstanceProcAddr".to_owned()));
    };
    // SAFETY: the casts of `get` keep its C signature (Vulkan's dispatchable
    // handles are pointers); the instance, physical and logical device are
    // FFmpeg's and live as long as `device`, which the returned Vk keeps.
    let get: unsafe extern "C" fn(*mut c_void, *const c_char) -> sys::PFN_vkVoidFunction =
        unsafe { std::mem::transmute_copy(&get) };
    let families = &ctx.qf[..ctx.nb_qf.clamp(0, ctx.qf.len() as i32) as usize];
    let Some(family) = families
        .iter()
        .find(|q| q.flags & sys::VK_QUEUE_GRAPHICS_BIT != 0)
        .map(|q| q.idx.max(0) as u32)
    else {
        return Err((window, "the Vulkan device has no graphics queue".to_owned()));
    };
    // The decoding thread submits FFmpeg's frame set-up (compute role) and
    // decodes (decode role) under FFmpeg's queue lock, which SDL's submits
    // on the graphics family's first queue do not take. A shared family
    // races on that queue without an error.
    let shared = sys::VK_QUEUE_COMPUTE_BIT | sys::VK_QUEUE_VIDEO_DECODE_BIT_KHR;
    if families
        .iter()
        .any(|q| q.idx.max(0) as u32 == family && q.flags & shared != 0)
    {
        return Err((window, "FFmpeg decodes on the graphics queues".to_owned()));
    }
    let instance = ctx.inst as *mut c_void;
    let Some(keep) = device.try_clone() else {
        return Err((window, "FFmpeg allocation failed".to_owned()));
    };
    let mut raw: sdl::vulkan::VkSurfaceKHR = null_mut();
    // SAFETY: a live window and FFmpeg's instance, made with SDL's surface
    // extensions; the surface is SDL's out value.
    if !unsafe {
        sdl::vulkan::SDL_Vulkan_CreateSurface(window.raw(), instance as _, null(), &mut raw)
    } {
        return Err((window, sdl3::get_error().to_string()));
    }
    // Dropped on every return below that keeps no renderer on it.
    let surface = Surface {
        raw,
        instance,
        _device: keep,
    };
    let mut presents = 0u32;
    // SAFETY: the function of its name, on FFmpeg's physical device.
    let supported = unsafe {
        load::<sys::PFN_vkGetPhysicalDeviceSurfaceSupportKHR>(
            get,
            instance,
            c"vkGetPhysicalDeviceSurfaceSupportKHR",
        )
        .map(|f| {
            f.is_some_and(|f| {
                f(ctx.phys_dev, family, surface.raw as _, &mut presents) == sys::VK_SUCCESS
                    && presents != 0
            })
        })
    };
    if supported != Ok(true) {
        return Err((
            window,
            "the Vulkan graphics queue does not present to the window".to_owned(),
        ));
    }
    if hdr {
        match super::hdr::takes(get, ctx, &surface) {
            Ok(true) => {}
            Ok(false) => return Err((window, "the window takes no HDR picture".to_owned())),
            Err(e) => return Err((window, e)),
        }
    }
    use sdl::render::*;
    // SAFETY: a property set made, filled and destroyed here; the handles
    // outlive the renderer (`device` is kept by the Vk returned with it,
    // the surface by its guard, which the caller drops after the
    // renderer); a renderer SDL made is owned by the canvas alone.
    let renderer = unsafe {
        let set = sdl::properties::SDL_CreateProperties();
        if set.0 == 0 {
            return Err((window, sdl3::get_error().to_string()));
        }
        let p = sdl::properties::SDL_SetPointerProperty;
        let n = sdl::properties::SDL_SetNumberProperty;
        sdl::properties::SDL_SetStringProperty(
            set,
            SDL_PROP_RENDERER_CREATE_NAME_STRING,
            c"vulkan".as_ptr(),
        );
        p(
            set,
            SDL_PROP_RENDERER_CREATE_WINDOW_POINTER,
            window.raw() as *mut c_void,
        );
        p(
            set,
            SDL_PROP_RENDERER_CREATE_VULKAN_INSTANCE_POINTER,
            instance,
        );
        n(
            set,
            SDL_PROP_RENDERER_CREATE_VULKAN_SURFACE_NUMBER,
            surface.raw as usize as i64,
        );
        p(
            set,
            SDL_PROP_RENDERER_CREATE_VULKAN_PHYSICAL_DEVICE_POINTER,
            ctx.phys_dev as *mut c_void,
        );
        p(
            set,
            SDL_PROP_RENDERER_CREATE_VULKAN_DEVICE_POINTER,
            ctx.act_dev as *mut c_void,
        );
        n(
            set,
            SDL_PROP_RENDERER_CREATE_VULKAN_GRAPHICS_QUEUE_FAMILY_INDEX_NUMBER,
            i64::from(family),
        );
        n(
            set,
            SDL_PROP_RENDERER_CREATE_VULKAN_PRESENT_QUEUE_FAMILY_INDEX_NUMBER,
            i64::from(family),
        );
        if hdr {
            n(
                set,
                SDL_PROP_RENDERER_CREATE_OUTPUT_COLORSPACE_NUMBER,
                i64::from(sdl::pixels::SDL_COLORSPACE_SRGB_LINEAR.0),
            );
        }
        let raw = SDL_CreateRendererWithProperties(set);
        sdl::properties::SDL_DestroyProperties(set);
        raw
    };
    if renderer.is_null() {
        return Err((window, sdl3::get_error().to_string()));
    }
    // SAFETY: a renderer SDL made on this window.
    let canvas = unsafe { Canvas::from_window_and_renderer(window, renderer) };
    let vk = device
        .try_clone()
        .ok_or_else(|| "FFmpeg allocation failed".to_owned())
        .and_then(|device| Vk::new(device, get, instance, ctx.act_dev, family));
    match vk {
        Ok(vk) => Ok((canvas, vk, surface)),
        // The renderer goes with the canvas, then the surface on return.
        Err(e) => Err((canvas.into_window(), e)),
    }
}

impl Vk {
    fn new(
        device: Device,
        get: unsafe extern "C" fn(*mut c_void, *const c_char) -> sys::PFN_vkVoidFunction,
        instance: *mut c_void,
        dev: sys::VkDevice,
        family: u32,
    ) -> Result<Vk, String> {
        // SAFETY: each function is looked up under its own name and type
        // on FFmpeg's live instance and device; the pool, buffers and
        // fences made here are destroyed by Drop.
        unsafe {
            let gdpa: sys::PFN_vkGetDeviceProcAddr = load(get, instance, c"vkGetDeviceProcAddr")?;
            let gdpa = gdpa.ok_or("no vkGetDeviceProcAddr")?;
            let dget: unsafe extern "C" fn(*mut c_void, *const c_char) -> sys::PFN_vkVoidFunction =
                std::mem::transmute_copy(&gdpa);
            let devp = dev as *mut c_void;
            let get_queue: sys::PFN_vkGetDeviceQueue = load(dget, devp, c"vkGetDeviceQueue")?;
            let create_pool: sys::PFN_vkCreateCommandPool =
                load(dget, devp, c"vkCreateCommandPool")?;
            let alloc: sys::PFN_vkAllocateCommandBuffers =
                load(dget, devp, c"vkAllocateCommandBuffers")?;
            let create_fence: sys::PFN_vkCreateFence = load(dget, devp, c"vkCreateFence")?;
            let fns = Fns {
                destroy_command_pool: load(dget, devp, c"vkDestroyCommandPool")?,
                begin_command_buffer: load(dget, devp, c"vkBeginCommandBuffer")?,
                end_command_buffer: load(dget, devp, c"vkEndCommandBuffer")?,
                cmd_pipeline_barrier: load(dget, devp, c"vkCmdPipelineBarrier")?,
                queue_submit: load(dget, devp, c"vkQueueSubmit")?,
                destroy_fence: load(dget, devp, c"vkDestroyFence")?,
                wait_for_fences: load(dget, devp, c"vkWaitForFences")?,
                reset_fences: load(dget, devp, c"vkResetFences")?,
            };
            let (Some(get_queue), Some(create_pool), Some(alloc), Some(create_fence)) =
                (get_queue, create_pool, alloc, create_fence)
            else {
                return Err("a Vulkan device function is missing".to_owned());
            };
            let mut queue = null_mut();
            get_queue(dev, family, 0, &mut queue);
            let mut vk = Vk {
                _device: device,
                dev,
                queue,
                pool: null_mut(),
                slots: Vec::new(),
                next: 0,
                fns,
                locked: None,
            };
            let info = sys::VkCommandPoolCreateInfo {
                sType: sys::VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                flags: sys::VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
                queueFamilyIndex: family,
                ..Default::default()
            };
            let rc = create_pool(dev, &info, null(), &mut vk.pool);
            if rc != sys::VK_SUCCESS {
                return Err(format!("vkCreateCommandPool {rc}"));
            }
            let mut cmds = [null_mut(); SLOTS];
            let info = sys::VkCommandBufferAllocateInfo {
                sType: sys::VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                commandPool: vk.pool,
                level: sys::VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                commandBufferCount: SLOTS as u32,
                ..Default::default()
            };
            let rc = alloc(dev, &info, cmds.as_mut_ptr());
            if rc != sys::VK_SUCCESS {
                return Err(format!("vkAllocateCommandBuffers {rc}"));
            }
            for cmd in cmds {
                let info = sys::VkFenceCreateInfo {
                    sType: sys::VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
                    ..Default::default()
                };
                let mut fence = null_mut();
                let rc = create_fence(dev, &info, null(), &mut fence);
                if rc != sys::VK_SUCCESS {
                    return Err(format!("vkCreateFence {rc}"));
                }
                vk.slots.push(Slot {
                    cmd,
                    fence,
                    busy: false,
                });
            }
            Ok(vk)
        }
    }

    /// Locks `picture`'s image for the frame being drawn and submits, ahead
    /// of the renderer's commands, the wait for its decode and its move to
    /// shader-read layout. The image's handle, for its texture. Until
    /// [`Vk::finish`] the decoder does not touch the image.
    pub fn begin(&mut self, picture: &Picture) -> Result<u64, String> {
        self.finish();
        let (frames, fc, image) = picture.vulkan_parts()?;
        if !matches!(
            fc.format[0],
            sys::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM
                | sys::VK_FORMAT_G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16
        ) {
            return Err(format!(
                "Vulkan picture format {} is neither NV12 nor P010",
                fc.format[0]
            ));
        }
        let (Some(lock), Some(unlock)) = (fc.lock_frame, fc.unlock_frame) else {
            return Err("the Vulkan frames have no lock".to_owned());
        };
        let (Some(wait), Some(reset), Some(begin), Some(end), Some(barrier), Some(submit)) = (
            self.fns.wait_for_fences,
            self.fns.reset_fences,
            self.fns.begin_command_buffer,
            self.fns.end_command_buffer,
            self.fns.cmd_pipeline_barrier,
            self.fns.queue_submit,
        ) else {
            return Err("a Vulkan device function is missing".to_owned());
        };
        let i = self.next;
        self.next = (i + 1) % SLOTS;
        let (cmd, fence) = (self.slots[i].cmd, self.slots[i].fence);
        // SAFETY: the slot's fence and buffer are this Vk's; the frame is
        // locked before its fields are read or written, and FFmpeg's
        // semaphore and image live as long as the picture, which the
        // presenter holds past `finish`. The decoding thread reads the
        // frame's fixed fields outside the lock: its fields are reached
        // through the raw pointer, never as one exclusive reference.
        unsafe {
            if self.slots[i].busy {
                let rc = wait(self.dev, 1, &fence, 1, FENCE_WAIT_NS);
                if rc != sys::VK_SUCCESS {
                    return Err(format!("vkWaitForFences {rc}"));
                }
                reset(self.dev, 1, &fence);
                self.slots[i].busy = false;
            }
            lock(frames, image);
            self.locked = Some(Locked {
                frames,
                image,
                unlock,
            });
            let info = sys::VkCommandBufferBeginInfo {
                sType: sys::VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                flags: sys::VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
                ..Default::default()
            };
            let rc = begin(cmd, &info);
            if rc != sys::VK_SUCCESS {
                self.unlock_only();
                return Err(format!("vkBeginCommandBuffer {rc}"));
            }
            let to_read = sys::VkImageMemoryBarrier {
                sType: sys::VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                srcAccessMask: 0,
                dstAccessMask: sys::VK_ACCESS_SHADER_READ_BIT,
                oldLayout: (*image).layout[0],
                newLayout: sys::VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                srcQueueFamilyIndex: QUEUE_FAMILY_IGNORED,
                dstQueueFamilyIndex: QUEUE_FAMILY_IGNORED,
                image: (*image).img[0],
                subresourceRange: sys::VkImageSubresourceRange {
                    aspectMask: sys::VK_IMAGE_ASPECT_COLOR_BIT,
                    baseMipLevel: 0,
                    levelCount: 1,
                    baseArrayLayer: 0,
                    layerCount: 1,
                },
                ..Default::default()
            };
            barrier(
                cmd,
                sys::VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                sys::VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                0,
                0,
                null(),
                0,
                null(),
                1,
                &to_read,
            );
            let rc = end(cmd);
            if rc != sys::VK_SUCCESS {
                self.unlock_only();
                return Err(format!("vkEndCommandBuffer {rc}"));
            }
            let value = (*image).sem_value[0];
            let timeline = sys::VkTimelineSemaphoreSubmitInfo {
                sType: sys::VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO,
                waitSemaphoreValueCount: 1,
                pWaitSemaphoreValues: &value,
                ..Default::default()
            };
            let stage = sys::VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
            let submit_info = sys::VkSubmitInfo {
                sType: sys::VK_STRUCTURE_TYPE_SUBMIT_INFO,
                pNext: &timeline as *const _ as *const c_void,
                waitSemaphoreCount: 1,
                pWaitSemaphores: &raw const (*image).sem[0],
                pWaitDstStageMask: &stage,
                commandBufferCount: 1,
                pCommandBuffers: &cmd,
                ..Default::default()
            };
            let rc = submit(self.queue, 1, &submit_info, fence);
            if rc != sys::VK_SUCCESS {
                self.unlock_only();
                return Err(format!("vkQueueSubmit {rc}"));
            }
            self.slots[i].busy = true;
            // FFmpeg's next barrier starts from this layout. Its access
            // mask stays: the semaphore orders FFmpeg's next write after
            // the renderer's read.
            (*image).layout[0] = sys::VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            (*image).queue_family[0] = QUEUE_FAMILY_IGNORED;
            Ok((*image).img[0] as usize as u64)
        }
    }

    /// After the present of the frame that drew the image: signals its
    /// semaphore one step further behind the renderer's commands, then
    /// unlocks it. Nothing when no image is locked.
    pub fn finish(&mut self) {
        let Some(l) = self.locked.take() else {
            return;
        };
        // SAFETY: the image is locked and alive (see `begin`), its fields
        // reached through the raw pointer; the signal value is the next of
        // FFmpeg's timeline, which FFmpeg waits for before it uses the
        // image again.
        unsafe {
            let image = l.image;
            let value = (*image).sem_value[0] + 1;
            let timeline = sys::VkTimelineSemaphoreSubmitInfo {
                sType: sys::VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO,
                signalSemaphoreValueCount: 1,
                pSignalSemaphoreValues: &value,
                ..Default::default()
            };
            let submit_info = sys::VkSubmitInfo {
                sType: sys::VK_STRUCTURE_TYPE_SUBMIT_INFO,
                pNext: &timeline as *const _ as *const c_void,
                signalSemaphoreCount: 1,
                pSignalSemaphores: &raw const (*image).sem[0],
                ..Default::default()
            };
            let rc = match self.fns.queue_submit {
                Some(submit) => submit(self.queue, 1, &submit_info, null_mut()),
                None => sys::VK_ERROR_INITIALIZATION_FAILED,
            };
            if rc == sys::VK_SUCCESS {
                (*image).sem_value[0] = value;
            } else {
                // The value stays: FFmpeg's next wait passes at once, so it
                // may rewrite the image while the renderer still reads it
                // (a torn picture). A value never signalled would block
                // its decoding thread for good, and the close waits for
                // that thread.
                eprintln!("podstage-play: Vulkan release submit failed ({rc})");
            }
            (l.unlock)(l.frames, image);
        }
    }

    /// Unlocks without a signal: nothing was submitted that waits.
    fn unlock_only(&mut self) {
        if let Some(l) = self.locked.take() {
            // SAFETY: locked by `begin`, alive (see there).
            unsafe { (l.unlock)(l.frames, l.image) };
        }
    }
}

impl Drop for Vk {
    fn drop(&mut self) {
        self.finish();
        // SAFETY: the fences, buffers and pool are this Vk's. A fence
        // still pending after its bounded wait, and the pool of its
        // command buffer, are left alive: Vulkan forbids destroying either
        // while the GPU may still run that buffer.
        unsafe {
            let mut pending = false;
            for slot in &self.slots {
                let done = !slot.busy
                    || self.fns.wait_for_fences.is_some_and(|wait| {
                        wait(self.dev, 1, &slot.fence, 1, FENCE_WAIT_NS) == sys::VK_SUCCESS
                    });
                if !done {
                    pending = true;
                } else if let Some(destroy) = self.fns.destroy_fence {
                    destroy(self.dev, slot.fence, null());
                }
            }
            if pending {
                eprintln!("podstage-play: a Vulkan submit did not finish, its pool is left");
            } else if !self.pool.is_null()
                && let Some(destroy) = self.fns.destroy_command_pool
            {
                destroy(self.dev, self.pool, null());
            }
        }
    }
}
