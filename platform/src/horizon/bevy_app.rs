// SPDX-License-Identifier: MIT
//! The Bevy host on the Switch, in the place of the one on winit (`crate::bevy_app` elsewhere):
//! the same screen (`bevy_screen`: the game's frame drawn into it, copied on the GPU, the touch
//! screen's fingers) drawn by Bevy's renderer with wgpu on OpenGL ES (Mesa, [`super::egl`]), into
//! libnx's default window; a runner of its own on libnx's applet loop, the controllers
//! ([`super::hid`]) and the sound ([`super::audio`]). Bevy's winit, gilrs and audio know no
//! Switch and are left out of its build.

use super::hid;
use crate::bevy_screen::{present_mode, show_frame, spawn_screen, touch, Fingers, GlRender};
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::window::{PrimaryWindow, RawHandleWrapper, WindowWrapper};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, OhosDisplayHandle,
    OhosNdkWindowHandle, RawDisplayHandle, RawWindowHandle, WindowHandle,
};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

unsafe extern "C" {
    /// libnx: the program's window (the screen's layer).
    fn nwindowGetDefault() -> *mut c_void;
    /// libnx: handles the system's messages (home button, sleep, closing); false: end now.
    fn appletMainLoop() -> bool;
}

/// The screen's size: handheld 1280 × 720, which the system scales up when docked.
const SIZE: (u32, u32) = (1280, 720);

/// libnx's default window as a window for Bevy and wgpu: an OpenHarmony window handle, the one
/// kind whose pointer wgpu's EGL backend hands to `eglCreateWindowSurface` as it is on every
/// system, and Mesa's Switch EGL takes an `NWindow` there.
struct SwitchWindow(NonNull<c_void>);

// SAFETY: the NWindow lives for the program; EGL uses it from the render thread only.
unsafe impl Send for SwitchWindow {}
// SAFETY: as above, nothing is changed through this handle.
unsafe impl Sync for SwitchWindow {}

impl HasWindowHandle for SwitchWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw = RawWindowHandle::OhosNdk(OhosNdkWindowHandle::new(self.0));
        // SAFETY: the window lives for the program.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

impl HasDisplayHandle for SwitchWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(switch_display_handle())
    }
}

/// The display: none of the systems wgpu tells apart, so it takes EGL's default display.
fn switch_display_handle() -> DisplayHandle<'static> {
    // SAFETY: an empty handle, valid for any lifetime.
    unsafe { DisplayHandle::borrow_raw(RawDisplayHandle::Ohos(OhosDisplayHandle::new())) }
}

/// The display for wgpu's instance (`GlRender`).
#[derive(Debug)]
struct SwitchDisplay;

impl HasDisplayHandle for SwitchDisplay {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(switch_display_handle())
    }
}

fn switch_display(_app: &App) -> Box<dyn wgpu::wgt::WgpuHasDisplayHandle> {
    Box::new(SwitchDisplay)
}

/// The device without storage buffers: Bevy then batches through uniform buffers. Mesa's nouveau
/// compiles OpenGL's storage buffers to the GPU's generic loads (`LD`), which run on the console
/// but which not everything that runs such shaders knows (Nintendo's own compiler uses global
/// loads), so the picture stayed black there; uniform buffers are constant-buffer loads, known to
/// both. The game's 2D picture loses nothing by it.
fn no_storage(limits: wgpu::Limits) -> wgpu::Limits {
    wgpu::Limits {
        max_storage_buffers_per_shader_stage: 0,
        max_storage_textures_per_shader_stage: 0,
        max_storage_buffer_binding_size: 0,
        ..limits
    }
}

/// The primary window gets its handles (winit's job elsewhere), before the renderer looks.
fn attach_window(
    mut commands: Commands,
    windows: Query<Entity, (With<PrimaryWindow>, Without<RawHandleWrapper>)>,
) {
    for entity in &windows {
        // SAFETY: a plain call into libnx.
        let nw = unsafe { nwindowGetDefault() };
        let Some(nw) = NonNull::new(nw) else {
            eprintln!("switch: no window");
            continue;
        };
        let wrapper = WindowWrapper::new(SwitchWindow(nw));
        match RawHandleWrapper::new(&wrapper) {
            Ok(handles) => {
                commands.entity(entity).insert(handles);
            }
            Err(e) => eprintln!("switch: the window's handles: {e}"),
        }
    }
}

/// The screen as a camera and the game's frame (no Bevy audio: [`super::audio`] plays).
fn setup(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    spawn_screen(&mut commands, &mut images);
}

/// The window drawn again at the latest after this long without a frame of the game's.
const IDLE: Duration = Duration::from_millis(100);
/// How often the controllers are read while the window waits for the game.
const POLL: Duration = Duration::from_millis(4);

/// libnx's loop, until the system ends the program: Bevy drawn when the game hands over a frame
/// (or a finger touches the screen), as winit's loop elsewhere, not at the display's rate. Each
/// drawing waits for the display (wgpu's OpenGL knows no present mode without vsync outside
/// Windows) and holds the one GL context meanwhile, and the game's renderer waited for it.
fn runner(mut app: App) -> AppExit {
    while app.plugins_state() == bevy::app::PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    let mut kept = Instant::now();
    loop {
        // SAFETY: a plain call into libnx, on the main thread.
        if !unsafe { appletMainLoop() } {
            return AppExit::Success;
        }
        if kept.elapsed() >= Duration::from_secs(3) {
            kept = Instant::now();
            super::clock::keep();
        }
        let shown = crate::frame_number();
        app.update();
        if let Some(exit) = app.should_exit() {
            return exit;
        }
        // A frame handed over while Bevy drew is drawn at once.
        let drawn = Instant::now();
        while drawn.elapsed() < IDLE
            && !crate::gpu::gate::is_closed()
            && !crate::wait_for_frame(shown, POLL)
        {
            let touched = app
                .world_mut()
                .get_non_send_mut::<hid::Controllers>()
                .is_some_and(|mut c| c.between_frames());
            if touched {
                break;
            }
        }
    }
}

/// The game on the Switch: `guest` runs on its own thread, Bevy on another, with a large stack
/// (libnx's main thread has the small one the loader gave it, and wgpu's and Bevy's start runs
/// deep; the Switch has no guard page below a stack); this one waits for it. As
/// `crate::bevy_app::run` elsewhere; `app_id` is unused here.
pub fn run(title: &str, _app_id: &str, guest: impl FnOnce() + Send + 'static) -> ! {
    let title = title.to_string();
    let bevy = std::thread::Builder::new()
        .name("bevy".into())
        .stack_size(32 << 20)
        .spawn(move || run_bevy(&title, guest))
        .expect("Bevy's thread");
    let _ = bevy.join();
    std::process::exit(0);
}

fn run_bevy(title: &str, guest: impl FnOnce() + Send + 'static) {
    // The renderer draws on the window's GPU (handed over once Bevy has it).
    crate::gpu::expect_shared();
    // The screen's size, asked for before anything is shown (a game that chooses its mode by it).
    crate::window::start_as(crate::window::State {
        width: SIZE.0,
        height: SIZE.1,
        maximized: false,
        fullscreen: false,
    });
    crate::window::expect();
    std::thread::Builder::new()
        .name("guest-main".into())
        .stack_size(64 << 20)
        .spawn(move || {
            guest();
            std::process::exit(0);
        })
        .expect("the guest thread");
    super::audio::start();
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: title.to_string(),
                    resolution: SIZE.into(),
                    ..default()
                }),
                ..default()
            })
            .set(ImagePlugin::default_nearest())
            .disable::<RenderPlugin>()
            .add_after::<RenderPlugin>(GlRender::new(switch_display).with_limits(no_storage)),
    )
    .insert_resource(ClearColor(Color::BLACK))
    .insert_non_send(hid::Controllers::new())
    .init_resource::<Fingers>()
    .add_systems(PreStartup, attach_window)
    .add_systems(Startup, setup)
    .add_systems(
        Update,
        (
            show_frame,
            present_mode,
            hid::controllers,
            touch.after(hid::controllers),
        ),
    )
    .set_runner(runner);
    crate::bevy_screen::add_render_systems(&mut app);
    // No mouse: the game draws its pointer itself, where the finger is.
    crate::cursor::set_enabled(false);
    app.run();
}
