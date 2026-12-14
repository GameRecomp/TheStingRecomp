// SPDX-License-Identifier: MIT
//! The Bevy backend: a window that shows the game's latest frame, scaled to fit with its aspect
//! kept; keyboard, mouse and window events handed to the input sink; the audio mixer played as
//! one endless Bevy audio source. The guest runs on its own thread; this owns the main thread.

use crate::bevy_screen::{
    present_mode, show_frame, spawn_screen, to_game, touch, Fingers, GlRender, Screen,
};
use crate::{audio, input, Input};
use bevy::asset::RenderAssetUsages;
use bevy::audio::{AddAudioSource, AudioPlayer, Decodable};
use bevy::input::gamepad::{GamepadRumbleIntensity, GamepadRumbleRequest};
use bevy::input::keyboard::KeyboardInput;
use bevy::input::mouse::{MouseButtonInput, MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::settings::{Backends, WgpuSettings};
use bevy::render::RenderPlugin;
use bevy::window::{
    CursorIcon, CursorMoved, CursorOptions, CustomCursor, CustomCursorImage, MonitorSelection,
    WindowCloseRequested, WindowMode,
};
use std::collections::HashMap;
use std::num::NonZero;
use std::sync::Arc;

/// The mixer as a Bevy audio source.
#[derive(Asset, TypePath, Clone)]
struct GameAudio;

/// Pulls stereo samples from the platform's mixer.
struct GameAudioDecoder {
    buf: Vec<f32>,
    pos: usize,
}

impl Iterator for GameAudioDecoder {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.pos >= self.buf.len() {
            self.buf.resize(1024, 0.0);
            audio::mix(&mut self.buf);
            self.pos = 0;
        }
        let v = self.buf[self.pos];
        self.pos += 1;
        Some(v)
    }
}

impl bevy::audio::Source for GameAudioDecoder {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> NonZero<u16> {
        NonZero::new(2).expect("two")
    }
    fn sample_rate(&self) -> NonZero<u32> {
        NonZero::new(audio::RATE).expect("rate")
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

impl Decodable for GameAudio {
    type Decoder = GameAudioDecoder;
    fn decoder(&self) -> Self::Decoder {
        GameAudioDecoder {
            buf: Vec::new(),
            pos: 0,
        }
    }
}

/// Run the window on this thread and `guest` on another; returns never (the window closing
/// ends the process). `app_id` (reverse DNS) names the window to the desktop: Wayland's app id
/// and X11's `WM_CLASS`, which the desktop entry's `StartupWMClass` matches (its icon and name
/// in the task bar).
pub fn run(title: &str, app_id: &str, guest: impl FnOnce() + Send + 'static) -> ! {
    // The renderer draws on the window's GPU (handed over once Bevy has it).
    crate::gpu::expect_shared();
    let start = crate::window::start();
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let start = crate::window::State {
        fullscreen: true,
        ..start
    };
    // `RC_WINDOW_SIZE=WxH` (scripted runs: another window's proportions).
    let asked = std::env::var("RC_WINDOW_SIZE").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    });
    let (width, height) = asked.unwrap_or((start.width, start.height));
    let start = crate::window::State {
        width,
        height,
        maximized: start.maximized && asked.is_none(),
        ..start
    };
    crate::window::start_as(start);
    crate::window::expect();
    std::thread::Builder::new()
        .name("guest-main".into())
        .stack_size(64 << 20)
        .spawn(move || {
            guest();
            std::process::exit(0);
        })
        .expect("the guest thread");
    // On Linux the sound goes straight to PulseAudio (or PipeWire's server for its clients) where
    // there is one: Bevy's audio speaks only ALSA there (`pulse`), and is left out then.
    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    let pulse = crate::pulse::start(title);
    #[cfg(not(all(target_os = "linux", not(target_os = "android"))))]
    let pulse = false;
    // iOS: the audio session set up before Bevy's audio starts.
    #[cfg(target_os = "ios")]
    crate::ios::audio_session();
    let mut plugins = DefaultPlugins.build();
    if pulse {
        plugins = plugins.disable::<bevy::audio::AudioPlugin>();
    }
    let mut app = App::new();
    let mut plugins = plugins
        .set(WindowPlugin {
            primary_window: Some(Window {
                title: title.to_string(),
                name: Some(app_id.to_string()),
                resolution: (start.width, start.height).into(),
                // A phone's or tablet's screen is the window.
                mode: if start.fullscreen {
                    WindowMode::BorderlessFullscreen(MonitorSelection::Current)
                } else {
                    WindowMode::Windowed
                },
                ..default()
            }),
            // Only hidden (`close`): the game ends the process once it has saved, and systems
            // that still use the window until then must find it.
            close_when_requested: false,
            ..default()
        })
        .set(ImagePlugin::default_nearest())
        .set(RenderPlugin {
            render_creation: WgpuSettings {
                backends: Some(window_backends()),
                ..default()
            }
            .into(),
            ..default()
        });
    // OpenGL: Bevy's renderer made with the window's display (`GlRender`).
    if window_backends() == Backends::GL {
        plugins = plugins
            .disable::<RenderPlugin>()
            .add_after::<RenderPlugin>(GlRender::new(winit_display));
    }
    app.add_plugins(plugins)
        .insert_resource(ClearColor(Color::BLACK))
        // Drawn when the game hands over a frame (`wake_on_frames`) or input comes, not on every
        // refresh of the display: each drawing waits on the GPU for a free image of the window
        // (with vsync), and the game's work, on the same device, queued behind it waited too (a
        // phone at 50 to 90 frames a second even at the game's size). Input alone is only handed
        // on, without drawing (`show_frame`). A turn at least every quarter second keeps the
        // gamepads read.
        .insert_resource(bevy::winit::WinitSettings {
            focused_mode: bevy::winit::UpdateMode::reactive(std::time::Duration::from_millis(250)),
            unfocused_mode: bevy::winit::UpdateMode::reactive_low_power(
                std::time::Duration::from_millis(250),
            ),
        })
        .insert_resource(bevy::render::error_handler::RenderErrorHandler(
            render_error,
        ))
        .init_resource::<HardwareCursor>()
        .init_resource::<Fingers>()
        .insert_resource(Movement {
            absolute: std::env::var("RC_MOUSE").is_ok_and(|v| v == "cursor"),
            ..Movement::default()
        })
        .add_systems(Startup, (setup, wake_on_frames))
        .add_systems(
            Update,
            (
                show_frame,
                present_mode,
                keyboard,
                mouse,
                place_cursor.after(mouse),
                gamepad,
                vibrate,
                touch,
                remember_window.before(close),
                close,
                hardware_cursor,
            ),
        );
    if !pulse {
        app.add_audio_source::<GameAudio>();
    }
    #[cfg(target_os = "android")]
    app.add_systems(Update, (refocused, android_mouse));
    #[cfg(windows)]
    app.add_systems(Update, window_icon);
    crate::bevy_screen::add_render_systems(&mut app);
    // Without a mouse (Android, iOS) the game draws its pointer itself, where the finger is.
    crate::cursor::set_enabled(!cfg!(any(target_os = "android", target_os = "ios")));
    app.run();
    std::process::exit(0);
}

/// The graphics backends Bevy may draw the window with: `WGPU_BACKEND` if set, else OpenGL with
/// the settings' `renderer=opengl` (`render::opengl`), else the primary ones (Vulkan, Direct3D
/// 12, Metal) when any of them has an adapter, else all (OpenGL). On Windows: `windows_backends`.
///
/// Bevy's default, all backends at high performance, can choose an OpenGL adapter over a
/// software Vulkan one (a virtual machine's SVGA3D driver beside lavapipe). Its OpenGL surface for
/// an X11 window then offers no present modes and Bevy panics creating it ("Fallback system
/// failed to choose present mode", docs/RESEARCH.md).
fn window_backends() -> Backends {
    static CHOSEN: std::sync::OnceLock<Backends> = std::sync::OnceLock::new();
    *CHOSEN.get_or_init(|| {
        if let Some(b) = Backends::from_env() {
            return b;
        }
        if crate::render::opengl() {
            return Backends::GL;
        }
        if cfg!(windows) {
            return windows_backends();
        }
        if has_adapter(Backends::PRIMARY) {
            Backends::PRIMARY
        } else {
            Backends::all()
        }
    })
}

/// Whether any of the backends has an adapter.
fn has_adapter(backends: Backends) -> bool {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    !pollster::block_on(instance.enumerate_adapters(backends)).is_empty()
}

/// Windows: Vulkan, else Direct3D 12 when Microsoft's DXC shader compiler (`dxcompiler.dll`) is
/// there, else OpenGL, else Direct3D 12 all the same. Without DXC, wgpu compiles Direct3D 12's
/// shaders with the old FXC, which fails on the compute shaders wgpu and Bevy make with the
/// device ("firstbithigh" undefined, shader model 5.1 resource arrays): the device was lost and
/// the program stopped as it started (docs/RESEARCH.md). Windows has no DXC of its own.
fn windows_backends() -> Backends {
    let dxc = || {
        #[cfg(windows)]
        return crate::windows::has_dll("dxcompiler.dll");
        #[cfg(not(windows))]
        false
    };
    if has_adapter(Backends::VULKAN) {
        Backends::VULKAN
    } else if dxc() && has_adapter(Backends::DX12) {
        Backends::DX12
    } else if has_adapter(Backends::GL) {
        Backends::GL
    } else {
        Backends::DX12
    }
}

/// Wake the window's loop for each frame the game hands over.
fn wake_on_frames(proxy: Res<bevy::winit::EventLoopProxyWrapper>) {
    let proxy = (**proxy).clone();
    crate::set_wake(Box::new(move || {
        let _ = proxy.send_event(bevy::winit::WinitUserEvent::WakeUp);
    }));
}

/// Windows: the program's icon (its resources' first icon group, `games/<game>/build.rs`) on the
/// window's title bar and the taskbar; winit gives a window none of its own.
#[cfg(windows)]
fn window_icon(_main_thread: bevy::ecs::system::NonSendMarker, mut done: Local<bool>) {
    use winit::platform::windows::{IconExtWindows, WindowExtWindows};
    use winit::window::Icon;
    if *done {
        return;
    }
    bevy::winit::WINIT_WINDOWS.with_borrow(|ww| {
        for w in ww.windows.values() {
            w.set_window_icon(Icon::from_resource(1, None).ok());
            w.set_taskbar_icon(Icon::from_resource(1, None).ok());
            *done = true;
        }
    });
}

/// winit's display, for Bevy's renderer on OpenGL (`GlRender`).
fn winit_display(app: &App) -> Box<dyn wgpu::wgt::WgpuHasDisplayHandle> {
    let display = app
        .world()
        .get_resource::<bevy::winit::DisplayHandleWrapper>()
        .map(|d| d.0.clone())
        .expect("winit's display (WinitPlugin before RenderPlugin)");
    Box::new(display)
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    sources: Option<ResMut<Assets<GameAudio>>>,
) {
    spawn_screen(&mut commands, &mut images);
    // Through Bevy unless the sound has a way of its own (`pulse`).
    if let Some(mut sources) = sources {
        let src = sources.add(GameAudio);
        commands.spawn(AudioPlayer(src));
    }
}

/// The game's pointer as the window's cursor.
#[derive(Resource, Default)]
struct HardwareCursor {
    /// What is shown: the pointer's generation and the scale (None: hidden).
    shown: Option<(u64, u32)>,
    /// The cursor images made so far (the game's pointer and the scale they were made at), by
    /// content: Bevy keeps a system cursor for each image to the end, so the same picture must
    /// reuse its image, and there are about `CURSOR_IMAGES` of them at most.
    images: Vec<CursorEntry>,
    index: HashMap<(crate::cursor::Image, u32), usize>,
}

/// A cursor image made: the game's pointer and the scale it was made at, the image and its
/// hotspot.
struct CursorEntry {
    pointer: crate::cursor::Image,
    scale: u32,
    image: Handle<Image>,
    hotspot: (u16, u16),
}

/// The largest cursor the systems take well.
const CURSOR_MAX: u32 = 256;
/// Cursor images made at most; then the most similar one stands in (the pointer turns with the
/// mouse, sways, and is seen from a slightly different side at each place: in a long game it
/// takes thousands of slightly different forms).
const CURSOR_IMAGES: usize = 1024;
/// A pointer that differs from an image made by at most this (`cursor_difference`) shows that
/// image: the turn's smallest steps (about 0.05 to 0.1 apart) and the sway's (0.01) do not each
/// make an image of their own.
const CURSOR_SAME: f32 = 0.05;
/// A pointer that differs from every image made by more than this (one facing another way:
/// 0.2 to 0.3) gets its own even past `CURSOR_IMAGES`, so that no direction is shown by a
/// pointer that points elsewhere.
const CURSOR_FAR: f32 = 0.12;
/// Pointers remembered with the image they show; then forgotten (they are found again).
const CURSOR_INDEX: usize = 8192;

fn hardware_cursor(
    mut commands: Commands,
    mut windows: Query<(Entity, &Window, &mut CursorOptions)>,
    mut images: ResMut<Assets<Image>>,
    screen: Res<Screen>,
    mut hw: ResMut<HardwareCursor>,
) {
    let Ok((entity, win, mut options)) = windows.single_mut() else {
        return;
    };
    let (generation, pointer) = crate::cursor::current();
    let Some(p) = pointer else {
        if hw.shown.take().is_some() || options.visible {
            options.visible = false;
        }
        return;
    };
    // As big as the game's pointer in the scaled frame (window pixels; an enlarged image's
    // pixels are a part of the game's).
    let (gw, gh) = (screen.game.0 as f32, screen.game.1 as f32);
    let fit = (win.width() / gw).min(win.height() / gh) * win.scale_factor()
        / p.scale.max(1) as f32
        * crate::cursor::enlarged(screen.game.1);
    let largest = (CURSOR_MAX as f32 / p.width.max(p.height).max(1) as f32).max(1.0);
    let scale = fit.clamp(1.0 / p.scale.max(1) as f32, largest);
    let key = (generation, scale.to_bits());
    if hw.shown == Some(key) && options.visible {
        return;
    }
    let scale_bits = scale.to_bits();
    let image = (Arc::unwrap_or_clone(p), scale_bits);
    let at = match hw.index.get(&image).copied() {
        Some(i) => i,
        None => {
            // An image made at this scale that looks the same, else a new one; when there are
            // as many as can be, the most similar one unless it looks quite different.
            let near = nearest_cursor(&hw.images, &image.0, scale_bits);
            let at = match near {
                Some((i, d))
                    if d <= CURSOR_SAME
                        || (hw.images.len() >= CURSOR_IMAGES && d <= CURSOR_FAR) =>
                {
                    i
                }
                _ => {
                    let h = images.add(cursor_image(&image.0, scale));
                    let hotspot = scale_cursor(&image.0, scale).hotspot;
                    hw.images.push(CursorEntry {
                        pointer: image.0.clone(),
                        scale: scale_bits,
                        image: h,
                        hotspot: (hotspot.0 as u16, hotspot.1 as u16),
                    });
                    if std::env::var("RC_TRACE").is_ok_and(|v| v.contains("cursor")) {
                        eprintln!(
                            "[cursor] {} cursor images (the nearest differed by {:.4})",
                            hw.images.len(),
                            near.map_or(1.0, |n| n.1)
                        );
                    }
                    hw.images.len() - 1
                }
            };
            if hw.index.len() >= CURSOR_INDEX {
                hw.index.clear();
            }
            hw.index.insert(image, at);
            at
        }
    };
    let (handle, hotspot) = (hw.images[at].image.clone(), hw.images[at].hotspot);
    commands
        .entity(entity)
        .insert(CursorIcon::Custom(CustomCursor::Image(CustomCursorImage {
            handle,
            texture_atlas: None,
            flip_x: false,
            flip_y: false,
            rect: None,
            hotspot,
        })));
    options.visible = true;
    hw.shown = Some(key);
}

/// `c` as a cursor image at `scale`.
fn cursor_image(c: &crate::cursor::Image, scale: f32) -> Image {
    let scaled = scale_cursor(c, scale);
    Image::new(
        Extent3d {
            width: scaled.width,
            height: scaled.height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        scaled.rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD,
    )
}

/// How different two pointers look, aligned at their hotspots: the mean difference of their
/// pixels' channels over both their areas, 0 (the same) to 1.
fn cursor_difference(a: &crate::cursor::Image, b: &crate::cursor::Image) -> f32 {
    let px = |i: &crate::cursor::Image, x: i32, y: i32| -> [u8; 4] {
        let (x, y) = (x + i.hotspot.0 as i32, y + i.hotspot.1 as i32);
        if x < 0 || y < 0 || x >= i.width as i32 || y >= i.height as i32 {
            return [0; 4];
        }
        let k = 4 * (y as u32 * i.width + x as u32) as usize;
        [i.rgba[k], i.rgba[k + 1], i.rgba[k + 2], i.rgba[k + 3]]
    };
    let x0 = -(a.hotspot.0.max(b.hotspot.0) as i32);
    let y0 = -(a.hotspot.1.max(b.hotspot.1) as i32);
    let x1 = (a.width - a.hotspot.0).max(b.width - b.hotspot.0) as i32;
    let y1 = (a.height - a.hotspot.1).max(b.height - b.hotspot.1) as i32;
    let mut d = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            let (p, q) = (px(a, x, y), px(b, x, y));
            // Colour counts as far as it is seen.
            let (pa, qa) = (u32::from(p[3]), u32::from(q[3]));
            for k in 0..3 {
                d += u64::from((u32::from(p[k]) * pa / 255).abs_diff(u32::from(q[k]) * qa / 255));
            }
            d += u64::from(pa.abs_diff(qa));
        }
    }
    let n = ((x1 - x0) * (y1 - y0)).max(1) as f32;
    d as f32 / (n * 4.0 * 255.0)
}

/// The image of `images` made at scale `scale` most like `c`, and how different it is.
fn nearest_cursor(
    images: &[CursorEntry],
    c: &crate::cursor::Image,
    scale: u32,
) -> Option<(usize, f32)> {
    images
        .iter()
        .enumerate()
        .filter(|(_, e)| e.scale == scale)
        .map(|(i, e)| (i, cursor_difference(c, &e.pointer)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// `c` enlarged by `scale` with nearest neighbours; made smaller (an enlarged, smoothed image
/// on a small window) by averaging the pixels each covers.
fn scale_cursor(c: &crate::cursor::Image, scale: f32) -> crate::cursor::Image {
    let w = ((c.width as f32 * scale).round() as u32).max(1);
    let h = ((c.height as f32 * scale).round() as u32).max(1);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let sy = ((y as f32 / scale) as u32).min(c.height - 1);
        let ey = (((y + 1) as f32 / scale).ceil() as u32).clamp(sy + 1, c.height);
        for x in 0..w {
            let sx = ((x as f32 / scale) as u32).min(c.width - 1);
            if scale >= 1.0 {
                let i = 4 * (sy * c.width + sx) as usize;
                rgba.extend_from_slice(&c.rgba[i..i + 4]);
                continue;
            }
            // Premultiplied, so transparent pixels add no colour.
            let ex = (((x + 1) as f32 / scale).ceil() as u32).clamp(sx + 1, c.width);
            let mut sum = [0u32; 4];
            for yy in sy..ey {
                for xx in sx..ex {
                    let i = 4 * (yy * c.width + xx) as usize;
                    let a = u32::from(c.rgba[i + 3]);
                    for k in 0..3 {
                        sum[k] += u32::from(c.rgba[i + k]) * a;
                    }
                    sum[3] += a;
                }
            }
            let n = (ey - sy) * (ex - sx);
            let a = sum[3];
            let ch = |k: usize| sum[k].checked_div(a).map_or(0, |v| v.min(255) as u8);
            rgba.extend_from_slice(&[ch(0), ch(1), ch(2), (a / n.max(1)) as u8]);
        }
    }
    let hot = |v: u32, n: u32| ((v as f32 * scale) as u32).min(n - 1);
    crate::cursor::Image {
        width: w,
        height: h,
        hotspot: (hot(c.hotspot.0, w), hot(c.hotspot.1, h)),
        rgba,
        scale: 1,
    }
}

/// A rendering error ends the program (Bevy's way), but for a surface that could not be
/// reconfigured because the GPU was busy (a resize; `gpu::gate` keeps the renderer back, this is
/// the last line): it is configured again on the next frame.
fn render_error(
    error: &bevy::render::error_handler::RenderError,
    main: &mut World,
    _: &mut World,
) -> bevy::render::error_handler::RenderErrorPolicy {
    use bevy::render::error_handler::RenderErrorPolicy;
    if error.description.contains("reconfiguring the Surface") {
        eprintln!("the window's surface: {}; tried again", error.description);
        return RenderErrorPolicy::Ignore;
    }
    eprintln!("Quitting the application due to {:?} RenderError", error.ty);
    main.write_message(AppExit::error());
    RenderErrorPolicy::StopRendering
}

fn keyboard(
    mut keys: MessageReader<KeyboardInput>,
    mut focus: MessageReader<bevy::window::WindowFocused>,
    held: Res<ButtonInput<KeyCode>>,
    mut windows: Query<&mut Window>,
    mut down: Local<std::collections::HashSet<(u8, u32)>>,
) {
    // The window lost the focus: the keys held let go (their release goes to another window,
    // and the hero walked on).
    if focus.read().any(|f| !f.focused) {
        for (scan, vk) in down.drain() {
            input(Input::Key {
                scan,
                vk,
                down: false,
            });
        }
    }
    let toggle = |windows: &mut Query<&mut Window>| {
        if let Ok(mut w) = windows.single_mut() {
            w.mode = match w.mode {
                WindowMode::Windowed => WindowMode::BorderlessFullscreen(MonitorSelection::Current),
                _ => WindowMode::Windowed,
            };
        }
    };
    if crate::render::take_fullscreen_toggle() {
        toggle(&mut windows);
    }
    for k in keys.read() {
        // Alt+Enter and F11 switch between the window and full screen (not passed to the game).
        let alt = held.pressed(KeyCode::AltLeft) || held.pressed(KeyCode::AltRight);
        if (k.key_code == KeyCode::F11 || (alt && k.key_code == KeyCode::Enter))
            && k.state == ButtonState::Pressed
        {
            if !k.repeat {
                toggle(&mut windows);
            }
            continue;
        }
        // Android's back button is Escape (the pause menu); any other key means the keyboard is
        // used (the on-screen buttons go).
        let back = k.logical_key == bevy::input::keyboard::Key::BrowserBack;
        if !back && k.state == ButtonState::Pressed {
            crate::touch::set_in_use(false);
        }
        // (With gestures it is the game's own way: its menu, or a step back in one.)
        if back && crate::gestures::on() {
            if k.state == ButtonState::Pressed && !k.repeat {
                crate::gestures::back();
            }
            continue;
        }
        let code = if back { KeyCode::Escape } else { k.key_code };
        if let Some((scan, vk)) = key_codes(code) {
            let pressed = k.state == ButtonState::Pressed;
            if pressed {
                down.insert((scan, vk));
            } else {
                down.remove(&(scan, vk));
            }
            input(Input::Key {
                scan,
                vk,
                down: pressed,
            });
        }
    }
}

/// Where the mouse's movement comes from. The window system's raw one is as far as the mouse
/// went, whatever the cursor does at the screen's edge: what a game turns its camera with. But the
/// mouse of a virtual machine (VMware's, a tablet's way) tells where it is, 0 to 65535 over the
/// screen, which winit hands on as if it were a movement, and Windows' raw input then tells
/// nothing at all. Then it is the way the cursor went.
#[derive(Resource, Default)]
struct Movement {
    /// The raw movements are positions: not used any more.
    absolute: bool,
    /// Raw movements came, and how often the cursor moved without any.
    raw: bool,
    silent: u32,
    /// Where the cursor was, and the part of a pixel not told yet.
    cursor: Option<Vec2>,
    rest: Vec2,
}

impl Movement {
    /// Whether the raw movement `d` is one; a position (no mouse goes thousands of steps between
    /// two messages, and a position is never negative) makes all of them positions.
    fn raw(&mut self, d: Vec2) -> bool {
        const FAR: f32 = 4096.0;
        if !self.absolute && d.x >= 0.0 && d.y >= 0.0 && d.max_element() > FAR {
            self.absolute = true;
            eprintln!("[input] the mouse tells positions, not movements: the cursor's way instead");
        }
        self.raw |= !self.absolute;
        !self.absolute
    }

    /// The cursor is at `p` (pixels): the movement to tell the game, if the raw ones do not.
    fn cursor(&mut self, p: Vec2) -> Option<(i32, i32)> {
        const SILENT: u32 = 20;
        let before = self.cursor.replace(p)?;
        if !self.raw {
            self.silent = self.silent.saturating_add(1);
        }
        if !self.absolute && self.silent < SILENT {
            return None;
        }
        self.rest += p - before;
        let whole = self.rest.trunc();
        self.rest -= whole;
        (whole != Vec2::ZERO).then_some((whole.x as i32, whole.y as i32))
    }

    /// Whether the cursor can be put somewhere: the next message of a mouse that tells positions
    /// takes it back to where the mouse is.
    fn placeable(&self) -> bool {
        !self.absolute
    }
}

#[allow(clippy::too_many_arguments)]
fn mouse(
    mut movement: ResMut<Movement>,
    mut left: MessageReader<bevy::window::CursorLeft>,
    mut motion: MessageReader<MouseMotion>,
    mut buttons: MessageReader<MouseButtonInput>,
    mut wheel: MessageReader<MouseWheel>,
    mut moved: MessageReader<CursorMoved>,
    windows: Query<&Window>,
    screen: Res<Screen>,
) {
    for m in motion.read() {
        if movement.raw(m.delta) {
            input(Input::MouseMotion {
                dx: m.delta.x.round() as i32,
                dy: m.delta.y.round() as i32,
            });
        }
    }
    for w in wheel.read() {
        // A touchpad scrolls by points: about a hundred are a wheel's notch.
        let notch = match w.unit {
            MouseScrollUnit::Line => 120.0,
            MouseScrollUnit::Pixel => 1.2,
        };
        let dz = (w.y * notch).round() as i32;
        if dz != 0 {
            input(Input::Wheel { dz });
        }
        input(Input::Scroll {
            dx: -w.x * notch / 120.0,
            dy: -w.y * notch / 120.0,
            zoom: false,
        });
    }
    for b in buttons.read() {
        if b.state == ButtonState::Pressed {
            crate::touch::set_in_use(false);
        }
        let n = match b.button {
            MouseButton::Left => 0,
            MouseButton::Right => 1,
            MouseButton::Middle => 2,
            _ => continue,
        };
        input(Input::MouseButton {
            button: n,
            down: b.state == ButtonState::Pressed,
        });
    }
    let Ok(win) = windows.single() else {
        return;
    };
    for c in moved.read() {
        if let Some((dx, dy)) = movement.cursor(c.position * win.scale_factor()) {
            input(Input::MouseMotion { dx, dy });
        }
        let (x, y) = to_game(win, &screen, c.position);
        input(Input::Cursor { x, y });
    }
    // Back in the window elsewhere, it did not move there.
    if left.read().count() > 0 {
        movement.cursor = None;
    }
}

/// The cursor goes where the game put its pointer (`cursor::place`). Wayland lets no program move
/// the cursor, and a mouse that tells positions takes it back: there the game hears where it
/// really is.
fn place_cursor(
    mut movement: ResMut<Movement>,
    mut windows: Query<(&mut Window, Option<&bevy::window::RawHandleWrapper>)>,
    screen: Res<Screen>,
) {
    let Ok((mut win, handle)) = windows.single_mut() else {
        return;
    };
    let Some((x, y)) = crate::cursor::take_place() else {
        return;
    };
    if !win.focused {
        return;
    }
    if handle.is_some_and(on_wayland) || !movement.placeable() {
        if let Some(p) = win.cursor_position() {
            let (x, y) = to_game(&win, &screen, p);
            input(Input::Cursor { x, y });
        }
        return;
    }
    let p = from_game(&win, &screen, (x, y));
    win.set_cursor_position(Some(p));
    // Moved by us, not by the mouse.
    movement.cursor = Some(p * win.scale_factor());
}

/// Whether the window is Wayland's.
fn on_wayland(handle: &bevy::window::RawHandleWrapper) -> bool {
    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    return matches!(
        handle.get_window_handle(),
        raw_window_handle::RawWindowHandle::Wayland(_)
    );
    #[cfg(not(all(target_os = "linux", not(target_os = "android"))))]
    {
        let _ = handle;
        false
    }
}

/// The gamepads' vibration follows the game's force feedback (`rumble`): when it changes, and
/// renewed while it lasts (Bevy's rumbles have a duration). On Android through its own API.
fn vibrate(
    pads: Query<Entity, With<Gamepad>>,
    mut requests: MessageWriter<GamepadRumbleRequest>,
    mut last: Local<(f32, Option<std::time::Instant>)>,
) {
    use std::time::{Duration, Instant};
    const RENEW: Duration = Duration::from_millis(100);
    let s = crate::rumble::strength();
    let now = Instant::now();
    let due = last.1.is_none_or(|t| now.duration_since(t) >= RENEW);
    if (s - last.0).abs() < 0.02 && !(s > 0.0 && due) {
        return;
    }
    *last = (s, Some(now));
    #[cfg(target_os = "android")]
    crate::android::vibrate(s, RENEW + RENEW / 2);
    for gamepad in &pads {
        requests.write(GamepadRumbleRequest::Stop { gamepad });
        if s > 0.0 {
            requests.write(GamepadRumbleRequest::Add {
                gamepad,
                duration: RENEW + RENEW / 2,
                intensity: GamepadRumbleIntensity {
                    strong_motor: s,
                    weak_motor: s,
                },
            });
        }
    }
}

/// The gamepads as one PlayStation pad (their buttons together, the first one's direction that
/// is pushed), sent when it changes. On the main thread (`NonSendMarker`): iOS's GameController
/// framework is read there.
fn gamepad(
    pads: Query<&Gamepad>,
    mut last: Local<Option<crate::pad::PadState>>,
    _main: bevy::ecs::system::NonSendMarker,
) {
    use crate::pad;
    const BUTTONS: [(GamepadButton, u16); 12] = [
        (GamepadButton::West, pad::SQUARE),
        (GamepadButton::North, pad::TRIANGLE),
        (GamepadButton::South, pad::CROSS),
        (GamepadButton::East, pad::CIRCLE),
        (GamepadButton::LeftTrigger2, pad::L2),
        (GamepadButton::LeftTrigger, pad::L1),
        (GamepadButton::RightTrigger2, pad::R2),
        (GamepadButton::RightTrigger, pad::R1),
        (GamepadButton::Select, pad::SELECT),
        (GamepadButton::Start, pad::START),
        (GamepadButton::LeftThumb, pad::L3),
        (GamepadButton::RightThumb, pad::R3),
    ];
    const DIRECTIONS: [(GamepadButton, u16); 4] = [
        (GamepadButton::DPadUp, pad::UP),
        (GamepadButton::DPadRight, pad::RIGHT),
        (GamepadButton::DPadDown, pad::DOWN),
        (GamepadButton::DPadLeft, pad::LEFT),
    ];
    let mut buttons = 0u16;
    let (mut stick, mut right) = (Vec2::ZERO, Vec2::ZERO);
    let mut triggers = (0.0f32, 0.0f32);
    for g in &pads {
        let before = buttons;
        for (b, bit) in BUTTONS.into_iter().chain(DIRECTIONS) {
            if g.pressed(b) {
                buttons |= bit;
            }
        }
        // Whose buttons: the maker of the gamepad pressed.
        if buttons != before {
            if let Some(v) = g.vendor_id() {
                pad::set_style(pad::style_of_vendor(v));
            }
        }
        // The first gamepad whose stick is pushed has it.
        if stick == Vec2::ZERO {
            stick = g.left_stick();
        }
        if right == Vec2::ZERO {
            right = g.right_stick();
        }
        let pulled = |b| g.get(b).unwrap_or(0.0);
        triggers.0 = triggers.0.max(pulled(GamepadButton::LeftTrigger2));
        triggers.1 = triggers.1.max(pulled(GamepadButton::RightTrigger2));
    }
    // Bevy's y points up, ours down.
    #[cfg(not(target_os = "ios"))]
    let now = pad::PadState::new(buttons, (stick.x, -stick.y), (right.x, -right.y), triggers);
    // iOS: the GameController framework's (Bevy's gamepads have no iOS backend).
    #[cfg(target_os = "ios")]
    let now = crate::ios::pads();
    if *last != Some(now) {
        *last = Some(now);
        if now != pad::PadState::NONE {
            crate::touch::set_in_use(false);
        }
        input(Input::Pad(now));
    }
}

/// The window's point of the middle of the game's pixel `p` (`to_game` gives `p` back).
fn from_game(win: &Window, screen: &Screen, p: (i32, i32)) -> Vec2 {
    let (w, h) = (win.width(), win.height());
    let (gw, gh) = (screen.game.0 as f32, screen.game.1 as f32);
    let scale = (w / gw).min(h / gh);
    let (ox, oy) = ((w - gw * scale) / 2.0, (h - gh * scale) / 2.0);
    Vec2::new(
        ox + (p.0 as f32 + 0.5) * scale,
        oy + (p.1 as f32 + 0.5) * scale,
    )
}

/// What [`remember_window`] knows of the window.
#[derive(Default)]
struct Remembered {
    /// As it was told last.
    told: Option<crate::window::State>,
    /// As it is since a moment ago, not told yet.
    new: Option<(crate::window::State, std::time::Instant)>,
    /// Opened maximized or in full screen: the state it still has to be given as a window (it has
    /// no size of its own to go back to otherwise, and is maximized once it is there).
    give: Option<crate::window::State>,
    /// Its size while it filled the screen: not its own when it still has it on the way back.
    filled: Option<(u32, u32)>,
}

/// Tells of a new size, of maximized and full screen (`crate::window`) once it has stayed for half
/// a second, or when the window closes.
fn remember_window(
    mut windows: Query<(Entity, &mut Window)>,
    closed: MessageReader<WindowCloseRequested>,
    mut r: Local<Remembered>,
    _main_thread: bevy::ecs::system::NonSendMarker,
) {
    let Ok((entity, mut win)) = windows.single_mut() else {
        return;
    };
    let before = match r.told {
        Some(s) => s,
        None => {
            let s = crate::window::start();
            r.told = Some(s);
            r.give = (s.fullscreen || s.maximized).then_some(s);
            s
        }
    };
    let size = (win.physical_width(), win.physical_height());
    if size.0 == 0 || size.1 == 0 {
        return;
    }
    // The window's own size is the one to come back to.
    let mut now = crate::window::State {
        fullscreen: win.mode != WindowMode::Windowed,
        ..before
    };
    if now.fullscreen {
        r.filled = Some(size);
    } else if let Some(s) = r.give.take() {
        win.resolution.set_physical_resolution(s.width, s.height);
        if s.maximized {
            win.set_maximized(true);
        }
        return;
    } else {
        now.maximized = bevy::winit::WINIT_WINDOWS
            .with_borrow(|ww| ww.get_window(entity).is_some_and(|w| w.is_maximized()));
        if now.maximized {
            r.filled = Some(size);
        } else if r.filled != Some(size) {
            (now.width, now.height) = size;
            r.filled = None;
        }
    }
    if now == before {
        r.new = None;
        return;
    }
    let since = match r.new {
        Some((s, t)) if s == now => t,
        _ => std::time::Instant::now(),
    };
    r.new = Some((now, since));
    if since.elapsed().as_millis() >= 500 || !closed.is_empty() {
        crate::window::changed(now);
        r.told = Some(now);
        r.new = None;
    }
}

/// The window's close button: the game is asked to end, so that it keeps its settings, and ends
/// the process with it; if it does not for a while, or the button is pressed again, the process
/// ends anyway.
fn close(
    mut closed: MessageReader<WindowCloseRequested>,
    mut windows: Query<&mut Window>,
    mut asked: Local<bool>,
) {
    if closed.read().next().is_none() {
        return;
    }
    if std::mem::replace(&mut *asked, true) {
        std::process::exit(0);
    }
    for mut w in &mut windows {
        w.visible = false;
    }
    input(Input::Close);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::process::exit(0);
    });
}

/// A Bevy key as a DirectInput scan code and a Windows virtual key.
fn key_codes(k: KeyCode) -> Option<(u8, u32)> {
    use KeyCode::*;
    Some(match k {
        Escape => (0x01, 0x1b),
        Digit1 => (0x02, 0x31),
        Digit2 => (0x03, 0x32),
        Digit3 => (0x04, 0x33),
        Digit4 => (0x05, 0x34),
        Digit5 => (0x06, 0x35),
        Digit6 => (0x07, 0x36),
        Digit7 => (0x08, 0x37),
        Digit8 => (0x09, 0x38),
        Digit9 => (0x0a, 0x39),
        Digit0 => (0x0b, 0x30),
        Minus => (0x0c, 0xbd),
        Equal => (0x0d, 0xbb),
        Backspace => (0x0e, 0x08),
        Tab => (0x0f, 0x09),
        KeyQ => (0x10, 0x51),
        KeyW => (0x11, 0x57),
        KeyE => (0x12, 0x45),
        KeyR => (0x13, 0x52),
        KeyT => (0x14, 0x54),
        KeyY => (0x15, 0x59),
        KeyU => (0x16, 0x55),
        KeyI => (0x17, 0x49),
        KeyO => (0x18, 0x4f),
        KeyP => (0x19, 0x50),
        BracketLeft => (0x1a, 0xdb),
        BracketRight => (0x1b, 0xdd),
        Enter => (0x1c, 0x0d),
        ControlLeft => (0x1d, 0x11),
        KeyA => (0x1e, 0x41),
        KeyS => (0x1f, 0x53),
        KeyD => (0x20, 0x44),
        KeyF => (0x21, 0x46),
        KeyG => (0x22, 0x47),
        KeyH => (0x23, 0x48),
        KeyJ => (0x24, 0x4a),
        KeyK => (0x25, 0x4b),
        KeyL => (0x26, 0x4c),
        Semicolon => (0x27, 0xba),
        Quote => (0x28, 0xde),
        Backquote => (0x29, 0xc0),
        ShiftLeft => (0x2a, 0x10),
        Backslash => (0x2b, 0xdc),
        KeyZ => (0x2c, 0x5a),
        KeyX => (0x2d, 0x58),
        KeyC => (0x2e, 0x43),
        KeyV => (0x2f, 0x56),
        KeyB => (0x30, 0x42),
        KeyN => (0x31, 0x4e),
        KeyM => (0x32, 0x4d),
        Comma => (0x33, 0xbc),
        Period => (0x34, 0xbe),
        Slash => (0x35, 0xbf),
        ShiftRight => (0x36, 0x10),
        NumpadMultiply => (0x37, 0x6a),
        AltLeft => (0x38, 0x12),
        Space => (0x39, 0x20),
        CapsLock => (0x3a, 0x14),
        F1 => (0x3b, 0x70),
        F2 => (0x3c, 0x71),
        F3 => (0x3d, 0x72),
        F4 => (0x3e, 0x73),
        F5 => (0x3f, 0x74),
        F6 => (0x40, 0x75),
        F7 => (0x41, 0x76),
        F8 => (0x42, 0x77),
        F9 => (0x43, 0x78),
        F10 => (0x44, 0x79),
        F11 => (0x57, 0x7a),
        F12 => (0x58, 0x7b),
        Numpad7 => (0x47, 0x67),
        Numpad8 => (0x48, 0x68),
        Numpad9 => (0x49, 0x69),
        NumpadSubtract => (0x4a, 0x6d),
        Numpad4 => (0x4b, 0x64),
        Numpad5 => (0x4c, 0x65),
        Numpad6 => (0x4d, 0x66),
        NumpadAdd => (0x4e, 0x6b),
        Numpad1 => (0x4f, 0x61),
        Numpad2 => (0x50, 0x62),
        Numpad3 => (0x51, 0x63),
        Numpad0 => (0x52, 0x60),
        NumpadEnter => (0x9c, 0x0d),
        ControlRight => (0x9d, 0x11),
        AltRight => (0xb8, 0x12),
        Home => (0xc7, 0x24),
        ArrowUp => (0xc8, 0x26),
        PageUp => (0xc9, 0x21),
        ArrowLeft => (0xcb, 0x25),
        ArrowRight => (0xcd, 0x27),
        End => (0xcf, 0x23),
        ArrowDown => (0xd0, 0x28),
        PageDown => (0xd1, 0x22),
        Insert => (0xd2, 0x2d),
        Delete => (0xd3, 0x2e),
        IntlBackslash => (0x56, 0xe2),
        _ => return None,
    })
}

/// Android: the system bars hidden again when the window has the focus back (another app, the
/// notifications, a dialog took it).
#[cfg(target_os = "android")]
fn refocused(mut focus: MessageReader<bevy::window::WindowFocused>) {
    if focus.read().fold(false, |_, f| f.focused) {
        crate::android::immersive();
        crate::android::mouse_refocused();
    }
}

/// A mouse on Android (`android::take_mouse`, taken before winit made it a finger): the pointer
/// where it is (or moved by it while captured, kept in the window), its buttons and its wheel.
#[cfg(target_os = "android")]
fn android_mouse(mut state: Local<(Vec2, u32)>, windows: Query<&Window>, screen: Res<Screen>) {
    use crate::android::MouseEvent;
    let events = crate::android::take_mouse();
    if events.is_empty() {
        return;
    }
    let Ok(win) = windows.single() else {
        return;
    };
    crate::touch::set_in_use(false);
    let size = Vec2::new(win.physical_width() as f32, win.physical_height() as f32);
    for e in events {
        let to = match e {
            MouseEvent::At(x, y) => Vec2::new(x, y),
            MouseEvent::By(dx, dy) => state.0 + Vec2::new(dx, dy),
            MouseEvent::Buttons(b) => {
                for (bit, button) in [(1, 0), (2, 1), (4, 2)] {
                    if (b ^ state.1) & bit != 0 {
                        input(Input::MouseButton {
                            button,
                            down: b & bit != 0,
                        });
                    }
                }
                state.1 = b;
                continue;
            }
            MouseEvent::Wheel(v) => {
                input(Input::Wheel {
                    dz: (v * 120.0) as i32,
                });
                input(Input::Scroll {
                    dx: 0.0,
                    dy: -v,
                    zoom: false,
                });
                continue;
            }
        };
        let to = to.clamp(Vec2::ZERO, (size - 1.0).max(Vec2::ZERO));
        let (from, now) = (state.0.round(), to.round());
        state.0 = to;
        if now != from {
            input(Input::MouseMotion {
                dx: (now.x - from.x) as i32,
                dy: (now.y - from.y) as i32,
            });
        }
        let (x, y) = to_game(win, &screen, to / win.scale_factor());
        input(Input::Cursor { x, y });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mouse_that_tells_positions() {
        let mut m = Movement::default();
        assert_eq!(m.cursor(Vec2::new(100.0, 100.0)), None);
        // A virtual machine's: where it is on a screen of 65536 by 65536.
        assert!(!m.raw(Vec2::new(30_000.0, 12_000.0)));
        assert!(!m.placeable());
        assert_eq!(m.cursor(Vec2::new(103.5, 98.0)), Some((3, -2)));
        assert_eq!(m.cursor(Vec2::new(104.0, 98.0)), Some((1, 0)), "the rest");
        // Near the corner its numbers are small, but no movements either.
        assert!(!m.raw(Vec2::new(12.0, 5.0)));
    }

    #[test]
    fn a_mouse_that_tells_movements() {
        let mut m = Movement::default();
        for i in 0..100u16 {
            assert!(m.raw(Vec2::new(-3.0, 2.0)));
            assert!(m.raw(Vec2::new(900.0, 0.0)), "thrown across the table");
            assert_eq!(m.cursor(Vec2::splat(f32::from(i))), None);
        }
        assert!(m.placeable());
    }

    #[test]
    fn a_mouse_without_raw_movements() {
        let mut m = Movement::default();
        let told = (0..40u16).filter(|&i| m.cursor(Vec2::splat(f32::from(i))).is_some());
        assert!(told.count() > 10);
    }
}
