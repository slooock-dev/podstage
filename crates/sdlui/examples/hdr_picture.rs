//! A test picture for a session with HDR, run in it as a program: five
//! columns in white, red, green and blue, at 1 to 5 times the brightness of
//! SDR white. In HDR each column is brighter than the one before; where any
//! part of the way is SDR, all five look the same. A key, a pad's button or
//! five minutes end it. `cargo build -p podstage-sdlui --example hdr_picture`.

use std::time::{Duration, Instant};

use podstage_sdlui::sdl3::get_error;
use podstage_sdlui::sdl3::sys::{events::*, init::*, pixels::*, properties::*, rect::*};
use podstage_sdlui::sdl3::sys::{render::*, timer::SDL_Delay, video::*};

const COLUMNS: u8 = 5;
const ROWS: [[f32; 3]; 4] = [
    [1.0, 1.0, 1.0],
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
];

/// `times` SDR white as SDL takes a colour: sRGB, here beyond 1.
fn encoded(times: f32) -> f32 {
    1.055 * times.powf(1.0 / 2.4) - 0.055
}

fn main() -> Result<(), String> {
    let failed = || get_error().to_string();
    // SAFETY: SDL from one thread, in the order it asks for; each handle is
    // checked before its first use and goes with the process.
    unsafe {
        if !SDL_Init(SDL_INIT_VIDEO | SDL_INIT_GAMEPAD) {
            return Err(failed());
        }
        let flags = SDL_WINDOW_FULLSCREEN | SDL_WINDOW_VULKAN;
        let window = SDL_CreateWindow(c"HDR picture".as_ptr(), 1280, 720, flags);
        if window.is_null() {
            return Err(failed());
        }
        let set = SDL_CreateProperties();
        SDL_SetPointerProperty(set, SDL_PROP_RENDERER_CREATE_WINDOW_POINTER, window.cast());
        let name = SDL_PROP_RENDERER_CREATE_NAME_STRING;
        SDL_SetStringProperty(set, name, c"vulkan".as_ptr());
        let output = SDL_PROP_RENDERER_CREATE_OUTPUT_COLORSPACE_NUMBER;
        SDL_SetNumberProperty(set, output, i64::from(SDL_COLORSPACE_SRGB_LINEAR.0));
        let renderer = SDL_CreateRendererWithProperties(set);
        SDL_DestroyProperties(set);
        if renderer.is_null() {
            return Err(failed());
        }
        let of = SDL_GetRendererProperties(renderer);
        println!(
            "HDR {}, up to {} times SDR white",
            SDL_GetBooleanProperty(of, SDL_PROP_RENDERER_HDR_ENABLED_BOOLEAN, false),
            SDL_GetFloatProperty(of, SDL_PROP_RENDERER_HDR_HEADROOM_FLOAT, 1.0),
        );
        let until = Instant::now() + Duration::from_secs(300);
        while Instant::now() < until {
            let mut event = SDL_Event::default();
            while SDL_PollEvent(&mut event) {
                let kind = event.event_type();
                if [
                    SDL_EVENT_QUIT,
                    SDL_EVENT_KEY_DOWN,
                    SDL_EVENT_GAMEPAD_BUTTON_DOWN,
                ]
                .contains(&kind)
                {
                    return Ok(());
                }
            }
            let (mut w, mut h) = (0, 0);
            SDL_GetRenderOutputSize(renderer, &mut w, &mut h);
            let (w, h) = (w as f32 / f32::from(COLUMNS), h as f32 / ROWS.len() as f32);
            SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255);
            SDL_RenderClear(renderer);
            for (y, row) in ROWS.iter().enumerate() {
                for x in 0..COLUMNS {
                    let [r, g, b] = row.map(|c| c * encoded(f32::from(x + 1)));
                    SDL_SetRenderDrawColorFloat(renderer, r, g, b, 1.0);
                    let at = SDL_FRect {
                        x: f32::from(x) * w,
                        y: y as f32 * h,
                        w,
                        h,
                    };
                    SDL_RenderFillRect(renderer, &at);
                }
            }
            SDL_RenderPresent(renderer);
            SDL_Delay(16);
        }
    }
    Ok(())
}
