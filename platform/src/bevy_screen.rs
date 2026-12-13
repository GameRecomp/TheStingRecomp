// SPDX-License-Identifier: MIT
//! What every Bevy host shows the game with, on the desktop and the phones (`bevy_app`, on
//! winit) and on the Switch (`horizon::bevy_app`): one sprite holding the game's latest frame,
//! scaled to fit with its aspect kept (copied on the GPU from the renderer's picture, or uploaded
//! from the software rasterizer's pixels), the window's GPU handed to the renderer, Bevy's
//! renderer made on OpenGL with the window system's display (`GlRender`), and the window's shot
//! (`RC_WINDOW_SHOT`).

use crate::{input, Input};
use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::settings::{Backends, RenderCreation};
use bevy::render::RenderPlugin;

/// The game's frame on screen.
#[derive(Resource)]
pub(crate) struct Screen {
    pub(crate) image: Handle<Image>,
    pub(crate) sprite: Entity,
    pub(crate) shown: u64,
    /// The frame's pixels, and the game's screen it shows (input and cursor coordinates).
    pub(crate) size: (u32, u32),
    /// Whether the image is one the GPU's frames are copied into.
    pub(crate) on_gpu: bool,
    pub(crate) game: (u32, u32),
}

/// The camera and the screen's sprite (an empty 640 × 480 image until the first frame).
pub(crate) fn spawn_screen(commands: &mut Commands, images: &mut Assets<Image>) {
    // One sprite, axis-aligned: Bevy's default of four samples a pixel (a multisampled target
    // the window's size, drawn and resolved every frame) adds nothing to it.
    commands.spawn((Camera2d, bevy::render::view::Msaa::Off));
    let image = images.add(new_image(640, 480));
    let sprite = commands
        .spawn(Sprite {
            image: image.clone(),
            custom_size: Some(Vec2::new(640.0, 480.0)),
            ..default()
        })
        .id();
    commands.insert_resource(Screen {
        image,
        sprite,
        shown: 0,
        size: (640, 480),
        on_gpu: false,
        game: (640, 480),
    });
}

/// The render world's systems: the window's GPU handed to the renderer, the renderer held back
/// while the window's surface is reconfigured (`gpu::gate`), the game's GPU frame copied into
/// the screen's image.
pub(crate) fn add_render_systems(app: &mut App) {
    use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
    let render = app.sub_app_mut(RenderApp);
    render.add_systems(RenderStartup, share_gpu);
    render.add_systems(
        Render,
        (|| crate::gpu::gate::close())
            .run_if(bevy::render::view::window::need_surface_configuration)
            .before(bevy::render::view::window::create_surfaces),
    );
    render.add_systems(
        Render,
        (|| crate::gpu::gate::frame()).after(bevy::render::view::window::prepare_windows),
    );
    render.add_systems(
        Render,
        copy_gpu_frame
            .in_set(RenderSystems::PrepareResources)
            .after(RenderSystems::PrepareAssets),
    );
}

/// Bevy's `RenderPlugin` on OpenGL, its renderer made here: Bevy makes wgpu's instance without
/// the window system's display, and OpenGL (EGL) needs it to draw into a window: its surface
/// for an X11 window offered no present modes, and Bevy stopped ("Fallback system failed to
/// choose present mode", docs/RESEARCH.md). Made when the plugin is built (on the desktop after
/// Bevy's winit made the event loop, its display handle; on the Switch with libnx's window), and
/// handed to `RenderPlugin` (`RenderCreation::Manual`), which it then is.
pub(crate) struct GlRender {
    /// The window system's display, from the app as it is when the plugin is built.
    display: fn(&App) -> Box<dyn wgpu::wgt::WgpuHasDisplayHandle>,
    /// The device's limits from the adapter's (the Switch leaves storage buffers out).
    limits: fn(wgpu::Limits) -> wgpu::Limits,
    inner: std::sync::OnceLock<RenderPlugin>,
}

impl GlRender {
    pub(crate) fn new(display: fn(&App) -> Box<dyn wgpu::wgt::WgpuHasDisplayHandle>) -> GlRender {
        GlRender {
            display,
            limits: |l| l,
            inner: std::sync::OnceLock::new(),
        }
    }

    /// With the device's limits made from the adapter's by `limits`.
    #[cfg(target_os = "horizon")]
    pub(crate) fn with_limits(mut self, limits: fn(wgpu::Limits) -> wgpu::Limits) -> GlRender {
        self.limits = limits;
        self
    }

    fn renderer(&self, app: &App) -> RenderCreation {
        use bevy::render::renderer::{
            RenderAdapter, RenderAdapterInfo, RenderDevice, RenderInstance, RenderQueue,
        };
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: Backends::GL,
            ..wgpu::InstanceDescriptor::new_with_display_handle((self.display)(app))
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..default()
        }))
        .expect("an OpenGL adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("window (OpenGL)"),
            required_features: wgpu::Features::empty(),
            required_limits: (self.limits)(adapter.limits()),
            ..default()
        }))
        .expect("an OpenGL device");
        let info = adapter.get_info();
        eprintln!("[gpu] the window on OpenGL with its display: {}", info.name);
        RenderCreation::manual(
            RenderDevice::new(device),
            RenderQueue::new(queue),
            RenderAdapterInfo::new(info),
            RenderAdapter::new(adapter),
            RenderInstance::new(instance),
        )
    }

    fn inner(&self) -> &RenderPlugin {
        self.inner.get().expect("built")
    }
}

impl Plugin for GlRender {
    fn build(&self, app: &mut App) {
        let plugin = RenderPlugin {
            render_creation: self.renderer(app),
            ..default()
        };
        plugin.build(app);
        let _ = self.inner.set(plugin);
    }

    fn ready(&self, app: &App) -> bool {
        self.inner().ready(app)
    }

    fn finish(&self, app: &mut App) {
        self.inner().finish(app);
    }

    fn cleanup(&self, app: &mut App) {
        self.inner().cleanup(app);
    }
}

/// The window's GPU to the renderer (see `gpu::share`).
pub(crate) fn share_gpu(
    device: Res<bevy::render::renderer::RenderDevice>,
    queue: Res<bevy::render::renderer::RenderQueue>,
    adapter: Res<bevy::render::renderer::RenderAdapter>,
) {
    crate::gpu::share(crate::gpu::Shared {
        device: device.wgpu_device().clone(),
        queue: (**queue).clone(),
        adapter: (**adapter).clone(),
    });
}

/// The screen's image (its asset id) and the GPU frame to show in it: set by `show_frame`,
/// copied by `copy_gpu_frame` in the render world.
static GPU_FRAME: std::sync::Mutex<Option<(AssetId<Image>, crate::gpu::GpuPicture, u64)>> =
    std::sync::Mutex::new(None);

/// The renderer's frame into the screen's image, on the GPU: the first one of a size copied,
/// the next ones drawn there by the renderer itself.
pub(crate) fn copy_gpu_frame(
    images: Res<bevy::render::render_asset::RenderAssets<bevy::render::texture::GpuImage>>,
    queue: Res<bevy::render::renderer::RenderQueue>,
    device: Res<bevy::render::renderer::RenderDevice>,
    mut copied: Local<u64>,
) {
    let Some((id, pic, n)) = GPU_FRAME.lock().expect("gpu frame").clone() else {
        return;
    };
    if n == *copied {
        return;
    }
    let Some(img) = images.get(id) else {
        return;
    };
    let (iw, ih) = (img.texture.width(), img.texture.height());
    if (iw, ih) != (pic.width, pic.height) {
        return;
    }
    *copied = n;
    let window: &wgpu::Texture = &img.texture;
    if pic.texture == *window {
        return;
    }
    crate::gpu::set_window_picture(window.clone());
    let mut enc = device
        .wgpu_device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("game frame"),
        });
    enc.copy_texture_to_texture(
        pic.texture.as_image_copy(),
        img.texture.as_image_copy(),
        wgpu::Extent3d {
            width: pic.width,
            height: pic.height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
}

/// `RC_WINDOW_SHOT=frame:file.ppm`: once that frame has been shown, the window's picture as
/// Bevy rendered it (what is on screen, unlike `RC_SCREENSHOT`, which is the game's frame).
pub(crate) fn window_shot(commands: &mut Commands, number: u64, done: &mut bool) {
    use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
    if *done {
        return;
    }
    let Some((frame, path)) = std::env::var("RC_WINDOW_SHOT")
        .ok()
        .and_then(|v| {
            v.split_once(':')
                .map(|(f, p)| (f.parse::<u64>().ok(), p.to_string()))
        })
        .and_then(|(f, p)| Some((f?, p)))
    else {
        return;
    };
    if number < frame {
        return;
    }
    *done = true;
    commands
        .spawn(Screenshot::primary_window())
        .observe(move |shot: On<ScreenshotCaptured>| {
            let img = &shot.image;
            let (w, h) = (img.width(), img.height());
            let Some(data) = img.data.as_ref() else {
                return;
            };
            let bgra = matches!(
                img.texture_descriptor.format,
                TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb
            );
            let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in data.as_chunks::<4>().0 {
                if bgra {
                    out.extend_from_slice(&[p[2], p[1], p[0]]);
                } else {
                    out.extend_from_slice(&p[..3]);
                }
            }
            let _ = std::fs::write(&path, out);
            eprintln!("window shot in {path}");
        });
}

pub(crate) fn new_image(w: u32, h: u32) -> Image {
    let mut img = Image::new_fill(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0, 0, 0, 255],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    img.sampler = ImageSampler::nearest();
    img
}

/// The window's present mode as the frame rate's limit has it: with vsync the display's
/// refresh, else Mailbox (no waiting, no tearing; Immediate or FIFO where it is missing).
pub(crate) fn present_mode(mut windows: Query<&mut Window>) {
    let want = if crate::render::vsync() {
        bevy::window::PresentMode::AutoVsync
    } else {
        bevy::window::PresentMode::Mailbox
    };
    for mut w in &mut windows {
        if w.present_mode != want {
            w.present_mode = want;
        }
    }
}

/// The window drawn again at the latest after this long without a new frame.
const REDRAW: std::time::Duration = std::time::Duration::from_millis(240);

/// The window as it was last drawn: when, and its size.
#[derive(Default)]
pub(crate) struct Drawn(Option<(std::time::Instant, UVec2)>);

/// The game's latest frame into the screen's sprite. The camera is on only when there is
/// something new to draw: Bevy also runs for each input (a finger held on a phone's screen sends
/// some hundred a second, a mouse up to a thousand), which the game is to have at once, but
/// drawing the same picture again for each kept the GPU busy and the game's renderer waiting for
/// it (its submits: 3 ms a frame on a phone while a finger held the directional pad).
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_frame(
    mut commands: Commands,
    mut screen: ResMut<Screen>,
    mut images: ResMut<Assets<Image>>,
    mut sprites: Query<&mut Sprite>,
    windows: Query<&Window>,
    mut cameras: Query<&mut Camera>,
    mut drawn: Local<Drawn>,
    mut shot: Local<bool>,
) {
    let f = crate::latest_frame();
    window_shot(&mut commands, f.number, &mut shot);
    let new = f.number != screen.shown;
    let size = windows.single().map_or(UVec2::ZERO, Window::physical_size);
    let draw = new
        || drawn
            .0
            .is_none_or(|(at, was)| was != size || at.elapsed() >= REDRAW);
    if draw {
        drawn.0 = Some((std::time::Instant::now(), size));
    }
    for mut c in &mut cameras {
        if c.is_active != draw {
            c.is_active = draw;
        }
    }
    if f.number != screen.shown && f.width > 0 {
        screen.shown = f.number;
        screen.game = f.game;
        let on_gpu = f.gpu.is_some();
        if (f.width, f.height, on_gpu) != (screen.size.0, screen.size.1, screen.on_gpu) {
            // A new image for a new size (the sprite does not show one resized in place); one
            // the GPU's frames are copied into has no pixels of its own.
            screen.size = (f.width, f.height);
            screen.on_gpu = on_gpu;
            let mut img = new_image(f.width, f.height);
            if on_gpu {
                img.data = None;
                // Drawn into by the renderer (`gpu::set_window_picture`), read for screenshots.
                img.texture_descriptor.usage |=
                    bevy::render::render_resource::TextureUsages::RENDER_ATTACHMENT
                        | bevy::render::render_resource::TextureUsages::COPY_SRC;
            }
            screen.image = images.add(img);
            if let Ok(mut s) = sprites.get_mut(screen.sprite) {
                s.image = screen.image.clone();
            }
        }
        match f.gpu {
            Some(pic) => {
                *GPU_FRAME.lock().expect("gpu frame") = Some((screen.image.id(), pic, f.number));
            }
            None => {
                *GPU_FRAME.lock().expect("gpu frame") = None;
                if let Some(mut img) = images.get_mut(&screen.image) {
                    img.data = Some(f.rgba);
                }
            }
        }
    }
    let Ok(win) = windows.single() else {
        return;
    };
    crate::render::set_output(win.physical_width(), win.physical_height());
    let (w, h) = (win.width(), win.height());
    let (gw, gh) = (screen.game.0 as f32, screen.game.1 as f32);
    let scale = (w / gw).min(h / gh);
    if let Ok(mut s) = sprites.get_mut(screen.sprite) {
        s.custom_size = Some(Vec2::new(gw * scale, gh * scale));
    }
}

/// Window coordinates to the game's, through the letterboxing.
pub(crate) fn to_game(win: &Window, screen: &Screen, p: Vec2) -> (i32, i32) {
    let (w, h) = (win.width(), win.height());
    let (gw, gh) = (screen.game.0 as f32, screen.game.1 as f32);
    let scale = (w / gw).min(h / gh);
    let (ox, oy) = ((w - gw * scale) / 2.0, (h - gh * scale) / 2.0);
    let x = ((p.x - ox) / scale).clamp(0.0, gw - 1.0);
    let y = ((p.y - oy) / scale).clamp(0.0, gh - 1.0);
    (x as i32, y as i32)
}

/// The fingers on a touch screen in the game's menus, as the mouse: the first one moves the
/// pointer and holds the left button, a second one meanwhile holds the right button (while the
/// game is played its layout takes them, `touch::finger`).
#[derive(Resource, Default)]
pub(crate) struct Fingers {
    /// The first finger, where it is in the game, whether its button is down yet, and the
    /// game's frame when it came.
    first: Option<(u64, (i32, i32), bool, u64)>,
    second: Option<u64>,
}

pub(crate) fn touch(
    mut touches: MessageReader<TouchInput>,
    mut f: ResMut<Fingers>,
    windows: Query<&Window>,
    screen: Res<Screen>,
) {
    let Ok(win) = windows.single() else {
        return;
    };
    // The button goes down once the game has made a frame since the pointer moved there: it takes
    // the position from its window messages, the button from DirectInput (docs/RESEARCH.md). By
    // the game's frames, not this loop's: on the Switch it draws at the display's rate while the
    // game may run slower.
    if let Some((_, _, down @ false, at)) = &mut f.first {
        if crate::frame_number() > *at {
            *down = true;
            input(Input::MouseButton {
                button: 0,
                down: true,
            });
        }
    }
    for t in touches.read() {
        crate::touch::set_in_use(true);
        let pos = to_game(win, &screen, t.position);
        let first = f.first.map(|(id, ..)| id);
        // While the game is played its layout takes the fingers (`touch::finger`: the buttons,
        // the directional pad on the left, the action on the right); in its menus they are the
        // mouse.
        let phase = match t.phase {
            TouchPhase::Started => crate::touch::Phase::Start,
            TouchPhase::Moved => crate::touch::Phase::Move,
            TouchPhase::Ended => crate::touch::Phase::End,
            TouchPhase::Canceled => crate::touch::Phase::Cancel,
        };
        if crate::touch::finger(
            t.id,
            phase,
            pos.0 as f32,
            pos.1 as f32,
            screen.game.0 as f32,
        ) {
            continue;
        }
        match t.phase {
            TouchPhase::Started if first.is_none() => {
                input(Input::Cursor { x: pos.0, y: pos.1 });
                f.first = Some((t.id, pos, false, crate::frame_number()));
            }
            TouchPhase::Started if f.second.is_none() => {
                f.second = Some(t.id);
                input(Input::MouseButton {
                    button: 1,
                    down: true,
                });
            }
            TouchPhase::Moved if first == Some(t.id) => {
                if let Some((_, at, ..)) = &mut f.first {
                    input(Input::MouseMotion {
                        dx: pos.0 - at.0,
                        dy: pos.1 - at.1,
                    });
                    *at = pos;
                }
                input(Input::Cursor { x: pos.0, y: pos.1 });
            }
            TouchPhase::Ended | TouchPhase::Canceled if first == Some(t.id) => {
                if let Some((_, _, down, _)) = f.first.take() {
                    input(Input::Cursor { x: pos.0, y: pos.1 });
                    if down {
                        input(Input::MouseButton {
                            button: 0,
                            down: false,
                        });
                    } else {
                        // Lifted within the frame: a click all the same.
                        input(Input::MouseButton {
                            button: 0,
                            down: true,
                        });
                        input(Input::MouseButton {
                            button: 0,
                            down: false,
                        });
                    }
                }
            }
            TouchPhase::Ended | TouchPhase::Canceled if f.second == Some(t.id) => {
                f.second = None;
                input(Input::MouseButton {
                    button: 1,
                    down: false,
                });
            }
            _ => {}
        }
    }
}
