//! The window system's own handles of an SDL window.

use std::ptr::null_mut;

use podstage_sdlui::sdl3::sys as sdl;
use podstage_sdlui::sdl3::video::Window;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy};

/// What draws the window. The connection and the surface are SDL's: neither
/// may be used once the window is gone.
pub enum Native {
    Wayland(Connection, WlSurface),
    X11(u32),
    Other,
}

pub fn native(window: &Window) -> Native {
    use sdl::properties::{SDL_GetNumberProperty, SDL_GetPointerProperty};
    use sdl::video::*;
    // SAFETY: a live window; its properties are read as SDL documents them.
    let (display, surface, id) = unsafe {
        let props = SDL_GetWindowProperties(window.raw());
        (
            SDL_GetPointerProperty(props, SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER, null_mut()),
            SDL_GetPointerProperty(props, SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER, null_mut()),
            SDL_GetNumberProperty(props, SDL_PROP_WINDOW_X11_WINDOW_NUMBER, 0),
        )
    };
    if !display.is_null() && !surface.is_null() {
        // SAFETY: the wl_display and wl_surface of a live SDL window. The
        // backend is a guest on the display and never closes it; the
        // surface is not made here, so dropping its handle destroys nothing.
        let surface = unsafe {
            let conn = Connection::from_backend(Backend::from_foreign_display(display.cast()));
            ObjectId::from_ptr(WlSurface::interface(), surface.cast())
                .and_then(|id| WlSurface::from_id(&conn, id))
                .map(|s| (conn, s))
        };
        if let Ok((conn, surface)) = surface {
            return Native::Wayland(conn, surface);
        }
    }
    match u32::try_from(id) {
        Ok(id) if id != 0 => Native::X11(id),
        _ => Native::Other,
    }
}
