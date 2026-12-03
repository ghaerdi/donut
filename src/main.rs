//! vice-donut — a spinning donut made of particles, drawn with GPUI.
//!
//! The window is the whole piece; the only UI is a small wordmark and the frame
//! telemetry. Everything in the scene is a pure function of `t`, so `--t 12`
//! freezes the same frame a live run reaches twelve seconds in.

mod math;
mod palette;
mod particles;
mod raster;
mod rng;
mod scene;
mod torus;

use std::path::PathBuf;
use std::time::Instant;

use gpui::{
    canvas, div, prelude::*, px, rgb, size, App, Bounds, Context, CursorStyle, FocusHandle,
    FontWeight, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Render,
    Size, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_platform::application;

use scene::{Scene, ViewControl};

/// The zed release tag this binary is built against: `v1.30.2`.
///
/// The crates.io `gpui` 0.2.2 is an old snapshot of a different tree; a commit
/// is the only reproducible pin. It is a stable release tag, not a branch tip.
pub const GPUI_REV: &str = "610ea4b8de1c6e887f03563f067278002f41256e";
pub const GPUI_TAG: &str = "v1.30.2";

/// Matches the font the flake's shell installs. GPUI resolves families exactly
/// and does not follow fontconfig aliases, so "monospace" would find nothing.
const FONT: &str = "DejaVu Sans Mono";
const CAPTURE_SECS: f32 = 4.0;

#[derive(Clone, Copy, Debug)]
struct Capture {
    t: f32,
}

struct ViceDonut {
    scene: Scene,
    started: Instant,
    last_frame: Instant,
    clock: f32,
    frozen: Option<f32>,
    run_secs: Option<f32>,
    frames: u64,
    fps: f32,
    frame_ms: f32,
    particles: usize,
    compose_ms: f32,
    blit_ms: f32,
    phases: [f32; 5],
    canvas_w: f32,
    canvas_h: f32,
    window_scale: f32,
    render_scale: f32,
    buffer_w: usize,
    buffer_h: usize,
    window_w: f32,
    window_h: f32,
    stats_path: Option<PathBuf>,
    finished: bool,
    focus_handle: FocusHandle,
    /// Pointer capture: fullscreen the window and steer the donut from the
    /// pointer's position. GPUI 1.30.2 has no relative-pointer lock, so this is
    /// the closest honest implementation; see the README.
    captured: bool,
    /// Pointer position in window-normalized `[-1, 1]` coordinates.
    pointer: (f32, f32),
    view_yaw: f32,
    view_pitch: f32,
}

impl ViceDonut {
    fn new(capture: Option<Capture>, window_w: f32, window_h: f32, cx: &mut Context<Self>) -> Self {
        let now = Instant::now();
        let focus_handle = cx.focus_handle();
        let frozen = capture.map(|c| c.t);
        let run_secs: Option<f32> = std::env::var("VICE_RUN_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .or(if frozen.is_some() {
                Some(CAPTURE_SECS)
            } else {
                None
            });
        let stats_path = std::env::var("VICE_STATS_PATH")
            .or_else(|_| std::env::var("HUD_STATS_PATH"))
            .ok()
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        Self {
            scene: Scene::new(),
            started: now,
            last_frame: now,
            clock: frozen.unwrap_or(0.0),
            frozen,
            run_secs,
            frames: 0,
            fps: 0.0,
            frame_ms: 0.0,
            particles: 0,
            compose_ms: 0.0,
            blit_ms: 0.0,
            phases: [0.0; 5],
            canvas_w: 0.0,
            canvas_h: 0.0,
            window_scale: 1.0,
            render_scale: 1.0,
            buffer_w: 0,
            buffer_h: 0,
            window_w,
            window_h,
            stats_path,
            finished: false,
            focus_handle,
            captured: false,
            pointer: (0.0, 0.0),
            view_yaw: 0.0,
            view_pitch: 0.0,
        }
    }

    fn advance(&mut self) -> f32 {
        let now = Instant::now();
        let elapsed = (now - self.last_frame).as_secs_f32().max(1e-6);
        let dt = elapsed.clamp(0.0005, 0.1);
        self.last_frame = now;
        if self.frozen.is_none() {
            self.clock += dt;
        }
        if self.captured {
            let (target_yaw, target_pitch) = view_target(self.pointer);
            // A critically damped-ish follow: the donut steers toward the
            // pointer instead of snapping, so small mouse jitter stays soft.
            let follow = 1.0 - (-dt * 12.0).exp();
            self.view_yaw += (target_yaw - self.view_yaw) * follow;
            self.view_pitch += (target_pitch - self.view_pitch) * follow;
        }
        self.frames += 1;
        let ms = elapsed * 1000.0;
        self.frame_ms = if self.frame_ms == 0.0 {
            ms
        } else {
            self.frame_ms * 0.9 + ms * 0.1
        };
        self.fps = if self.frame_ms > 0.0 {
            1000.0 / self.frame_ms
        } else {
            0.0
        };
        self.clock
    }

    fn draw_frame(&mut self, window: &mut Window, bounds: Bounds<gpui::Pixels>) {
        let cursor = if self.captured {
            CursorStyle::Crosshair
        } else {
            CursorStyle::Arrow
        };
        window.set_window_cursor_style(cursor);
        let stats = self.scene.draw(
            window,
            bounds,
            self.clock,
            ViewControl {
                yaw: self.view_yaw,
                pitch: self.view_pitch,
            },
        );
        self.particles = stats.particles;
        self.compose_ms = stats.compose_ms;
        self.blit_ms = stats.blit_ms;
        self.phases = stats.phases;
        self.canvas_w = stats.canvas_w;
        self.canvas_h = stats.canvas_h;
        self.window_scale = stats.window_scale;
        self.render_scale = stats.render_scale;
        self.buffer_w = stats.buffer_w;
        self.buffer_h = stats.buffer_h;
        // Stats are also the headless harness's "a frame was composed" signal,
        // so they are written on the first paint rather than at shutdown.
        if self.frames == 1 || self.frames % 30 == 0 {
            self.write_stats();
        }
    }

    fn stats_json(&self) -> String {
        format!(
            "{{\"app\":\"vice-donut\",\"gpui_rev\":\"{}\",\"gpui_tag\":\"{}\",\"t\":{:.4},\"frozen\":{},\"captured\":{},\"view_yaw\":{:.3},\"view_pitch\":{:.3},\"frames\":{},\"fps\":{:.2},\"avg_fps\":{:.2},\"frame_ms\":{:.3},\"compose_ms\":{:.3},\"blit_ms\":{:.3},\"window\":[{:.0},{:.0}],\"canvas\":[{:.0},{:.0}],\"window_scale\":{:.3},\"render_scale\":{:.3},\"buffer\":[{},{}],\"particles\":{},\"elapsed_s\":{:.2}}}",
            GPUI_REV,
            GPUI_TAG,
            self.clock,
            self.frozen.is_some(),
            self.captured,
            self.view_yaw,
            self.view_pitch,
            self.frames,
            self.fps,
            self.avg_fps(),
            self.frame_ms,
            self.compose_ms,
            self.blit_ms,
            self.window_w,
            self.window_h,
            self.canvas_w,
            self.canvas_h,
            self.window_scale,
            self.render_scale,
            self.buffer_w,
            self.buffer_h,
            self.particles,
            self.started.elapsed().as_secs_f32(),
        )
    }

    fn write_stats(&self) {
        if let Some(path) = &self.stats_path {
            let _ = std::fs::write(path, self.stats_json());
        }
    }

    fn enter_capture(&mut self, pointer: (f32, f32), window: &mut Window, cx: &mut Context<Self>) {
        if self.captured {
            return;
        }
        self.captured = true;
        self.pointer = pointer;
        println!("[vice-donut] capture: on");
        if !window.is_fullscreen() {
            // Fullscreen is the confinement mechanism: the pointer can no
            // longer leave the window on this single-output host while it
            // steers the donut.
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    fn release_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.captured {
            return;
        }
        self.captured = false;
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        println!(
            "[vice-donut] capture: off (yaw {:.3}, pitch {:.3})",
            self.view_yaw, self.view_pitch
        );
        cx.notify();
    }

    fn avg_fps(&self) -> f32 {
        let elapsed = self.started.elapsed().as_secs_f32();
        if elapsed > 0.0 {
            self.frames as f32 / elapsed
        } else {
            0.0
        }
    }

    fn telemetry(&self) -> String {
        if self.frozen.is_some() {
            format!(
                "frozen t {:.3}  ·  {}x{} buffer",
                self.clock, self.buffer_w, self.buffer_h
            )
        } else {
            format!(
                "{:.0} fps  ·  {:.1} ms frame  ·  {:.1} ms paint",
                self.fps, self.frame_ms, self.compose_ms
            )
        }
    }

    fn hud(&self) -> impl IntoElement {
        let label = |text: &'static str, color: u32, size: f32, alpha: f32| {
            div()
                .font_family(FONT)
                .font_weight(FontWeight::BOLD)
                .text_size(px(size))
                .text_color(rgb(color))
                .opacity(alpha)
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(18.0)).h(px(1.0)).bg(rgb(0x1CE7FF)))
                    .child(label("V I C E   C I T Y", 0xFF6CCB, 10.0, 0.9))
                    .child(div().w(px(18.0)).h(px(1.0)).bg(rgb(0x1CE7FF))),
            )
            .child(
                div()
                    .font_family(FONT)
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(34.0))
                    .text_color(rgb(0xFF2E97))
                    .child("DONUT"),
            )
            .child(label(
                "particle torus  /  gpui v1.30.2",
                0x1CE7FF,
                10.0,
                0.65,
            ))
    }
}

impl Render for ViceDonut {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.advance();
        // The root view owns the focus handle so Escape can release the
        // pointer capture. Re-focusing is a no-op once it is already focused.
        window.focus(&self.focus_handle, cx);
        window.request_animation_frame();

        if let Some(limit) = self.run_secs {
            if !self.finished && self.started.elapsed().as_secs_f32() >= limit {
                self.finished = true;
                self.write_stats();
                println!(
                    "[vice-donut] {} frames in {:.2}s | {:.1} fps avg | {:.1} ms/frame | compose {:.1} ms + blit {:.1} ms | {} particles | canvas {:.0}x{:.0} @{:.2} -> {}x{} buffer | gpui {} ({})",
                    self.frames,
                    self.started.elapsed().as_secs_f32(),
                    self.avg_fps(),
                    self.frame_ms,
                    self.compose_ms,
                    self.blit_ms,
                    self.particles,
                    self.canvas_w,
                    self.canvas_h,
                    self.render_scale,
                    self.buffer_w,
                    self.buffer_h,
                    &GPUI_REV[..7],
                    GPUI_TAG,
                );
                if std::env::var("VICE_PROFILE").is_ok() {
                    let names = ["background", "aura", "depth", "particles", "bloom"];
                    let mut total = 0.0;
                    for (name, ms) in names.iter().zip(self.phases) {
                        println!("[vice-donut]   {name:>10}: {ms:6.2} ms");
                        total += ms;
                    }
                    println!("[vice-donut]      compose: {total:6.2} ms");
                }
                cx.quit();
            }
        }

        let entity = cx.entity();
        let hud = self.hud();
        let telemetry = self.telemetry();
        let hint = if self.frozen.is_none() {
            Some(if self.captured {
                "CAPTURED  ·  MOVE TO ROTATE  ·  CLICK / C / ESC TO RELEASE"
            } else {
                "CLICK OR C  ·  CAPTURE THE POINTER  ·  FULLSCREEN"
            })
        } else {
            None
        };

        let mut root = div()
            .id("vice-donut-root")
            .relative()
            .size_full()
            .bg(rgb(0x07021A))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.is_held {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "escape" => this.release_capture(window, cx),
                    "c" if this.captured => this.release_capture(window, cx),
                    "c" => this.enter_capture((0.0, 0.0), window, cx),
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    if this.captured {
                        // A second click is the fallback release path if the
                        // keyboard focus is ever lost.
                        this.release_capture(window, cx);
                    } else {
                        let pointer = normalized_pointer(event.position, window);
                        this.enter_capture(pointer, window, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if this.captured {
                    this.pointer = normalized_pointer(event.position, window);
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    move |bounds, _window, _cx| bounds,
                    move |bounds, _state, window, cx| {
                        entity.update(cx, |this, _cx| this.draw_frame(window, bounds));
                    },
                )
                .size_full(),
            )
            .child(div().absolute().top(px(26.0)).left(px(30.0)).child(hud))
            .child(
                div()
                    .absolute()
                    .bottom(px(22.0))
                    .right(px(28.0))
                    .font_family(FONT)
                    .text_size(px(10.0))
                    .text_color(rgb(0x1CE7FF))
                    .opacity(0.55)
                    .child(telemetry),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(22.0))
                    .left(px(28.0))
                    .font_family(FONT)
                    .text_size(px(9.0))
                    .text_color(rgb(0xFF6CCB))
                    .opacity(0.55)
                    .child("MIAMI / 1986  ·  TORUS.SYS"),
            );

        if let Some(hint) = hint {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(22.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .flex()
                    .justify_center()
                    .font_family(FONT)
                    .text_size(px(9.0))
                    .text_color(rgb(0x1CE7FF))
                    .opacity(if self.captured { 0.8 } else { 0.45 })
                    .child(hint),
            );
        }
        root
    }
}

const MAX_VIEW_YAW: f32 = std::f32::consts::PI * 0.95;
const MAX_VIEW_PITCH: f32 = 0.85;

/// Map a normalized pointer position to a target donut rotation.
///
/// Screen x steers yaw; screen y steers pitch with the sign flipped so moving
/// the pointer up tips the donut up. Both axes are clamped to a comfortable
/// orbit range rather than spun without limit.
fn view_target(pointer: (f32, f32)) -> (f32, f32) {
    (
        pointer.0.clamp(-1.0, 1.0) * MAX_VIEW_YAW,
        -pointer.1.clamp(-1.0, 1.0) * MAX_VIEW_PITCH,
    )
}

fn normalized_pointer(position: gpui::Point<gpui::Pixels>, window: &Window) -> (f32, f32) {
    let size = window.viewport_size();
    let width = size.width.as_f32().max(1.0);
    let height = size.height.as_f32().max(1.0);
    (
        (position.x.as_f32() / width * 2.0 - 1.0).clamp(-1.0, 1.0),
        (position.y.as_f32() / height * 2.0 - 1.0).clamp(-1.0, 1.0),
    )
}

fn parse_window(raw: &str) -> Option<(f32, f32)> {
    let (w, h) = raw.split_once('x')?;
    let w: f32 = w.trim().parse().ok()?;
    let h: f32 = h.trim().parse().ok()?;
    if w < 320.0 || h < 240.0 {
        return None;
    }
    Some((w, h))
}

fn window_size(args: &[String]) -> (f32, f32) {
    let mut requested = None;
    for (i, arg) in args.iter().enumerate() {
        if arg == "--window" {
            requested = args.get(i + 1).cloned();
        } else if let Some(value) = arg.strip_prefix("--window=") {
            requested = Some(value.to_string());
        }
    }
    let raw = requested.or_else(|| std::env::var("VICE_WINDOW").ok().filter(|v| !v.is_empty()));
    match raw {
        Some(raw) => parse_window(&raw).unwrap_or_else(|| {
            panic!("VICE_WINDOW={raw:?} is not <width>x<height> (minimum 320x240)")
        }),
        None => Scene::window_size(),
    }
}

fn capture_from_args(args: &[String]) -> Option<Capture> {
    let mut raw = None;
    for (i, arg) in args.iter().enumerate() {
        if arg == "--t" {
            raw = args.get(i + 1).cloned();
        } else if let Some(value) = arg.strip_prefix("--t=") {
            raw = Some(value.to_string());
        }
    }
    let raw = raw.or_else(|| std::env::var("VICE_T").ok().filter(|v| !v.is_empty()))?;
    let t: f32 = raw
        .parse()
        .unwrap_or_else(|_| panic!("VICE_T={raw:?} is not a number of seconds"));
    if !t.is_finite() {
        panic!("VICE_T={raw:?} is not finite");
    }
    Some(Capture { t })
}

fn print_help() {
    println!(
        "vice-donut — a spinning neon torus on GPUI\n\n\
         USAGE:\n  vice-donut [--t SECONDS] [--window WxH]\n\n\
         ENV:\n\
         \x20 VICE_T=SECONDS          freeze the scene at a deterministic time\n\
         \x20 VICE_WINDOW=WxH         logical window size (default 1280x800)\n\
         \x20 VICE_RENDER_SCALE=F     internal pixels per device pixel, 0.25..2.0\n\
         \x20 VICE_RUN_SECS=S         quit after S seconds\n\
         \x20 VICE_STATS_PATH=PATH    write a run-stats JSON file\n\n\
         gpui pin: zed {GPUI_TAG} @ {GPUI_REV}"
    );
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    // Keep the bloom pass from claiming every core: this is a desktop window,
    // not a render farm, and six workers already turn a 10 ms row loop into
    // about 2 ms on this machine.
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(6)
        .thread_name(|i| format!("vice-donut-bloom-{i}"))
        .build_global();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return;
    }
    let (window_w, window_h) = window_size(&args);
    let capture = capture_from_args(&args);
    println!(
        "[vice-donut] gpui {} ({}) | {}x{} window | {} particles",
        &GPUI_REV[..7],
        GPUI_TAG,
        window_w,
        window_h,
        Scene::particle_total(),
    );
    if let Some(capture) = capture {
        println!("[vice-donut] frozen start: t={:.3}s", capture.t);
    }

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(window_w), px(window_h)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Vice City Donut".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                focus: true,
                app_id: Some("vice-donut".to_string()),
                // The animation is the product; an unfocused window must keep
                // running at the display cadence instead of parking at 30/60 Hz.
                inactive_frame_interval: None,
                low_power_frame_interval: None,
                thermal_frame_interval: None,
                window_min_size: Some(Size {
                    width: px(640.0),
                    height: px(480.0),
                }),
                ..Default::default()
            },
            move |window, cx| {
                window.activate_window();
                cx.new(move |cx| ViceDonut::new(capture, window_w, window_h, cx))
            },
        )
        .expect("failed to open the vice-donut window");
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_size_parser_accepts_the_documented_form() {
        assert_eq!(parse_window("1280x800"), Some((1280.0, 800.0)));
        assert_eq!(parse_window(" 960x600 "), Some((960.0, 600.0)));
    }

    #[test]
    fn window_size_parser_rejects_garbage_and_tiny_windows() {
        assert_eq!(parse_window("big"), None);
        assert_eq!(parse_window("100x100"), None);
    }

    #[test]
    fn view_target_centers_and_clamps() {
        assert_eq!(view_target((0.0, 0.0)), (0.0, 0.0));
        let (yaw, pitch) = view_target((10.0, -10.0));
        assert!((yaw - MAX_VIEW_YAW).abs() < 1e-6);
        assert!((pitch - MAX_VIEW_PITCH).abs() < 1e-6);
        let (yaw, pitch) = view_target((-10.0, 10.0));
        assert!((yaw + MAX_VIEW_YAW).abs() < 1e-6);
        assert!((pitch + MAX_VIEW_PITCH).abs() < 1e-6);
    }

    #[test]
    fn capture_argument_supports_both_spellings() {
        let a = capture_from_args(&["--t".into(), "8.5".into()]).unwrap();
        assert_eq!(a.t, 8.5);
        let b = capture_from_args(&["--t=2.25".into()]).unwrap();
        assert_eq!(b.t, 2.25);
    }
}
