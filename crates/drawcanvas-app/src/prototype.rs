//! Stage-2 GPUI + Ely prototype for DrawCanvas Native Preview.
//!
//! Scope: prove that the fixed upstream stack can host the interactions the
//! canvas needs before any production code is written. This file is a spike,
//! not a product surface.
//!
//! Pinned stack (owned by `Cargo.toml` at the workspace root):
//! - `ely-core` = git `927fe68a18e7f3da1ee59d7db631f488ce6ba2ee`, version `=0.3.0`,
//!   features `["fonts", "runtime_shaders"]`; the umbrella `ely-gpui-component`
//!   package is intentionally not used.
//! - `gpui` = package `gpui-pre` `=0.3.14`; `gpui_platform` = package
//!   `gpui-pre-platform` `=0.3.14` with `font-kit`, `wayland`, `x11`.
//!
//! What the window shows and what each part proves:
//! 1. DrawCanvas palette mapped onto Ely's `Palette` (`Theme::set_palette`) —
//!    the existing `styles.css` tokens are applied without changing Ely itself.
//! 2. A Chinese-capable text field (`ely_core::forms::TextInput`) with a live
//!    CJK check; IME commit text is what this exercises.
//! 3. An embedded 32x32 PNG rendered through `gpui::img`, scaled by zoom.
//! 4. Cursor-anchored wheel zoom plus pan, with the pointer's world coordinate
//!    shown live, mirroring `InfiniteCanvas.tsx`'s zoom anchor math.
//! 5. Clipboard write/read-back, file drag-and-drop (`ExternalPaths`, logged as
//!    a count only) and the native file picker (`App::prompt_for_paths`).
//! 6. Toolbar actions built from Ely `Button` (`buttons/button.rs`), which is a
//!    Tab stop by default (`tab_index(0)`) and draws its own focus ring; the
//!    root `FocusScope` plus the `window.focus` in `Prototype::new` put keyboard
//!    focus inside the scope at start-up.
//!
//! Known gaps (see `docs/migration/gpui-spike.md`): the window has not been
//! compiled or launched in this workspace yet, so the Tab order, Enter/Space
//! activation and IME interplay are unverified; candidate windows, large-image
//! decode and media playback are outside this file.

use std::sync::Arc;

use crate::palette::drawcanvas_palette;

use ely_core::{
    buttons::Button,
    forms::{Input, TextInput},
    primitives::FocusScope,
    theme::{ActiveTheme, Mode, Theme},
};
use gpui::{
    App, AppContext, Bounds, ClipboardEntry, ClipboardItem, Context, Entity, ExternalPaths,
    FocusHandle, Image, ImageFormat, ImageSource, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathPromptOptions, Pixels, Render,
    ScrollDelta, ScrollEvent, SharedString, Styled, Subscription, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, img, point, px, size,
};

/// Toolbar height, in logical pixels. This is a layout value only: pointer
/// events arrive in window coordinates and are mapped into the canvas with the
/// bounds measured at prepaint time (`Prototype::canvas_bounds`), never with
/// this number.
const TOOLBAR_H: f32 = 56.0;
/// Where the demo card sits in world coordinates.
const CARD_X: f32 = 120.0;
const CARD_Y: f32 = 90.0;
const CARD_W: f32 = 240.0;
const CARD_H: f32 = 180.0;
/// Interaction limits copied from the React canvas (`InfiniteCanvas.tsx:983`).
const ZOOM_MIN: f32 = 0.2;
const ZOOM_MAX: f32 = 2.5;
const ZOOM_SENSITIVITY: f32 = 0.0015;
/// One wheel line as pixels, for platforms that report `ScrollDelta::Lines`.
const WHEEL_LINE_PX: f32 = 18.0;

/// 32x32 RGBA PNG: four coloured quadrants with a one-pixel dark cross.
/// Embedded so the spike needs no asset pipeline and no network. Generated and
/// then decoded back independently: IHDR/IDAT/IEND CRCs match, the IDAT stream
/// decompresses to exactly 4128 bytes (32 rows of filter byte + 32 RGBA pixels),
/// and spot checks pass for all four quadrants and both cross arms. `sips` and
/// `file(1)` both read it as 32x32 8-bit RGBA.
const SPIKE_PNG: [u8; 131] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 32, 0, 0, 0, 32, 8, 6,
    0, 0, 0, 115, 122, 122, 244, 0, 0, 0, 74, 73, 68, 65, 84, 120, 218, 237, 206, 49, 17, 0, 48, 8,
    4, 65, 164, 32, 5, 169, 145, 20, 9, 145, 128, 131, 79, 176, 0, 69, 154, 43, 110, 230, 171, 159,
    53, 69, 104, 146, 187, 107, 189, 217, 205, 0, 0, 0, 0, 0, 0, 0, 0, 223, 1, 117, 240, 51, 139,
    179, 53, 169, 78, 50, 179, 29, 0, 0, 0, 0, 0, 0, 0, 224, 2, 45, 156, 158, 38, 121, 153, 112,
    86, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

/// Reports a fatal startup failure and exits non-zero instead of panicking.
///
/// The spike exists to produce evidence, so a failed start must leave one
/// desensitized line on stderr and a distinguishable exit status; a panic
/// backtrace would bury the cause and look like a crash rather than a blocked
/// stage-2 item.
fn fail(stage: &str, error: impl std::fmt::Display) -> ! {
    eprintln!("[spike] fatal at {stage}: {error}");
    std::process::exit(2);
}

/// Entry point required by `main.rs`.
pub fn run() {
    gpui_platform::application()
        .with_assets(ely_core::Assets)
        .run(|cx: &mut App| {
            if let Err(error) = ely_core::init(cx) {
                fail("ely-core init (assets, fonts or theme)", error);
            }

            // Map the existing DrawCanvas tokens onto Ely's palette instead of
            // editing Ely's own colors.
            Theme::set_palette(Mode::Light, Some(drawcanvas_palette(Mode::Light)), cx);
            Theme::set_palette(Mode::Dark, Some(drawcanvas_palette(Mode::Dark)), cx);
            // `set_palette`/`set_mode` cross-fade towards the target; before the
            // window exists that would leave the first frame mid-fade. `set_mode_now`
            // applies the palette at once, so the first paint is already DrawCanvas
            // dark (`theme/mod.rs`: "Sets `mode` at once, stopping any fade").
            Theme::set_mode_now(Mode::Dark, cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(80.), px(80.)),
                    size: size(px(1100.), px(760.)),
                })),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("DrawCanvas Native Preview — GPUI spike")),
                    ..Default::default()
                }),
                ..Default::default()
            };

            if let Err(error) = cx.open_window(options, |window, cx| {
                cx.new(|cx| Prototype::new(window, cx))
            }) {
                fail("window creation", error);
            }
            cx.activate(true);
            println!("[spike] window opened: 1100x760, ely-core palette mapped");
        });
}

/// The text field's live CJK check, used as visible IME evidence.
fn has_cjk(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'))
}

struct Prototype {
    focus: FocusHandle,
    text: Entity<TextInput>,
    /// Kept alive so the parent repaints when the field's text changes.
    _text_subscription: Subscription,
    zoom: f32,
    /// Pan in canvas-local logical pixels.
    pan_x: f32,
    pan_y: f32,
    /// Where the canvas actually starts, measured at prepaint time
    /// (`on_children_prepainted` on the canvas element). Pointer events are in
    /// window coordinates; canvas-local coordinates subtract this origin.
    canvas_bounds: Bounds<Pixels>,
    /// Pointer position in canvas-local logical pixels.
    pointer_x: f32,
    pointer_y: f32,
    dragging: bool,
    last_drag_x: f32,
    last_drag_y: f32,
    /// Number of dropped paths. The spike only counts them: file names stay out
    /// of stdout and out of the status bar so logs stay desensitized.
    dropped_count: usize,
    clipboard_status: String,
    /// True while a platform modal is up, to reject repeat clicks.
    dialog_open: bool,
    dialog_status: String,
    /// Held so the dialog future is not dropped before it reports back — in this
    /// scheduler, dropping a `Task` cancels it (`gpui-pre-scheduler 0.3.8`
    /// `executor.rs`: "If you drop a task it will be cancelled immediately").
    /// Ely keeps its timers the same way (`feedback/toast.rs`: `_timer`).
    _dialog_task: Option<Task<()>>,
    image: Arc<Image>,
}

impl Prototype {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx
            .new(|cx| TextInput::new(window, cx).placeholder("中文输入试验：输入「破军」或 emoji"));
        let subscription = cx.observe(&text, |_, _, cx| cx.notify());

        // Put focus inside the root scope at start, as Ely's own docs example
        // does, so Tab walks the scope without a click first.
        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        Self {
            focus,
            text,
            _text_subscription: subscription,
            zoom: 1.0,
            pan_x: 80.0,
            pan_y: 70.0,
            canvas_bounds: Bounds::default(),
            pointer_x: 0.0,
            pointer_y: 0.0,
            dragging: false,
            last_drag_x: 0.0,
            last_drag_y: 0.0,
            dropped_count: 0,
            clipboard_status: String::from("尚未试验"),
            dialog_open: false,
            dialog_status: String::from("尚未试验"),
            _dialog_task: None,
            image: Arc::new(Image::from_bytes(ImageFormat::Png, SPIKE_PNG.to_vec())),
        }
    }

    /// Window coordinates to canvas-local coordinates, using the measured
    /// canvas origin. Before the first prepaint the origin is (0, 0), so the
    /// very first frame can be off; every later frame is measured.
    fn local_at(&self, window_x: f32, window_y: f32) -> (f32, f32) {
        (
            window_x - f32::from(self.canvas_bounds.origin.x),
            window_y - f32::from(self.canvas_bounds.origin.y),
        )
    }

    /// Screen (canvas-local) to world coordinates.
    fn world_at(&self, screen_x: f32, screen_y: f32) -> (f32, f32) {
        (
            (screen_x - self.pan_x) / self.zoom,
            (screen_y - self.pan_y) / self.zoom,
        )
    }

    /// Cursor-anchored zoom, matching the React canvas rule: keep the world
    /// point under the pointer fixed while the scale changes.
    fn zoom_at(&mut self, screen_x: f32, screen_y: f32, delta_y: f32) {
        let (world_x, world_y) = self.world_at(screen_x, screen_y);
        let next_zoom = (self.zoom * (-delta_y * ZOOM_SENSITIVITY).exp()).clamp(ZOOM_MIN, ZOOM_MAX);
        self.pan_x = screen_x - world_x * next_zoom;
        self.pan_y = screen_y - world_y * next_zoom;
        self.zoom = next_zoom;
    }

    fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan_x = 80.0;
        self.pan_y = 70.0;
    }

    /// Native file picker through GPUI's platform prompt
    /// (`App::prompt_for_paths`, gpui-pre 0.3.8 `src/app.rs:1771`, options in
    /// `src/platform.rs:2749`). On macOS this is `NSOpenPanel`; the call is
    /// asynchronous, so a repeat click is rejected while the modal is up and the
    /// result is applied back on the entity. A platform that cannot open a
    /// picker reports an error here instead of failing silently.
    fn open_file_dialog(&mut self, cx: &mut Context<Self>) {
        if self.dialog_open {
            return;
        }
        self.dialog_open = true;
        self.dialog_status = String::from("对话框已打开…");

        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from("选择要加入画布的文件")),
        });

        // `receiver.await` yields `Result<Result<Option<Vec<PathBuf>>>, Canceled>`
        // because the platform channel itself can close. Log a fixed marker,
        // never the path: evidence must stay desensitized.
        self._dialog_task = Some(cx.spawn(async move |this, cx| {
            let (message, marker) = match receiver.await {
                Ok(Ok(Some(paths))) => (
                    format!("已选择 {} 个文件", paths.len()),
                    format!("selected {} path(s)", paths.len()),
                ),
                Ok(Ok(None)) => (String::from("已取消"), String::from("cancelled")),
                Ok(Err(error)) => (
                    format!("系统无法打开对话框：{error}"),
                    String::from("platform error"),
                ),
                Err(_) => (
                    String::from("对话框通道已关闭"),
                    String::from("channel closed"),
                ),
            };
            println!("[spike] file dialog: {marker}");
            let _ = this.update(cx, |prototype, cx| {
                prototype.dialog_open = false;
                prototype.dialog_status = message;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for Prototype {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let is_dark = theme.is_dark();

        // Controls mutate through the entity handle, as Ely's own docs example
        // does (`cx.entity()` + `update`): an Ely `Button` carries `tab_index(0)`
        // by default, so it is a real Tab stop and handles Enter/Space itself.
        let view = cx.entity();

        let typed = self.text.read(cx).text().to_owned();
        let char_count = typed.chars().count();
        let cjk_mark = if has_cjk(&typed) { "是" } else { "否" };

        // Canvas-local pointer position and the world coordinate under it.
        let pointer_x = self.pointer_x;
        let pointer_y = self.pointer_y;
        let (world_x, world_y) = self.world_at(pointer_x, pointer_y);

        let card_left = self.pan_x + CARD_X * self.zoom;
        let card_top = self.pan_y + CARD_Y * self.zoom;
        let card_w = CARD_W * self.zoom;
        let card_h = CARD_H * self.zoom;

        let status = format!(
            "缩放 {:.0}% · 指针 ({:.0}, {:.0}) · 世界 ({:.0}, {:.0}) · 文本 {} 字符 · 含中文 {} · 拖入 {} 个文件 · 剪贴板：{} · 文件对话框：{}",
            self.zoom * 100.0,
            pointer_x,
            pointer_y,
            world_x,
            world_y,
            char_count,
            cjk_mark,
            self.dropped_count,
            self.clipboard_status,
            self.dialog_status,
        );

        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .h(px(TOOLBAR_H))
            .w_full()
            .bg(colors.surface)
            .border_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(colors.fg)
                            .child(SharedString::from("DrawCanvas · GPUI 原型")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.fg_muted)
                            .child(SharedString::from(format!(
                                "Ely palette · {}",
                                if is_dark { "dark" } else { "light" }
                            ))),
                    )
                    .child(div().w(px(240.)).child(Input::new(&self.text))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Button::new("zoom-out", "缩小").on_click({
                        let view = view.clone();
                        move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                this.zoom = (this.zoom * 0.9).clamp(ZOOM_MIN, ZOOM_MAX);
                                cx.notify();
                            });
                        }
                    }))
                    .child(Button::new("zoom-reset", "100%").on_click({
                        let view = view.clone();
                        move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                this.reset_view();
                                cx.notify();
                            });
                        }
                    }))
                    .child(Button::new("zoom-in", "放大").on_click({
                        let view = view.clone();
                        move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                this.zoom = (this.zoom * 1.1).clamp(ZOOM_MIN, ZOOM_MAX);
                                cx.notify();
                            });
                        }
                    }))
                    .child(Button::new("clipboard", "剪贴板回环").on_click({
                        let view = view.clone();
                        move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                let typed = this.text.read(cx).text().to_owned();
                                let payload = if typed.is_empty() {
                                    String::from("DrawCanvas Native Preview · clipboard spike")
                                } else {
                                    typed
                                };
                                cx.write_to_clipboard(ClipboardItem::new_string(payload.clone()));
                                let read_back = cx.read_from_clipboard().and_then(|item| {
                                    item.entries.into_iter().find_map(|entry| match entry {
                                        ClipboardEntry::String(string) => Some(string.text),
                                        _ => None,
                                    })
                                });
                                this.clipboard_status = match read_back {
                                    Some(value) if value == payload => {
                                        format!("回环成功（{} 字符）", value.chars().count())
                                    }
                                    Some(value) => {
                                        format!("回读不一致（{} 字符）", value.chars().count())
                                    }
                                    None => String::from("写入成功但回读为空"),
                                };
                                println!("[spike] clipboard round-trip: {}", this.clipboard_status);
                                cx.notify();
                            });
                        }
                    }))
                    .child(Button::new("file-dialog", "选择文件…").on_click({
                        let view = view.clone();
                        move |_, _, cx| {
                            view.update(cx, |this, cx| this.open_file_dialog(cx));
                        }
                    })),
            );

        // The canvas measures itself instead of trusting a hard-coded toolbar
        // height: the first child is a transparent full-size layer whose bounds
        // are the canvas rect, and `on_children_prepainted` reports child bounds
        // in window coordinates (`div.rs` prepaint: `window.layout_bounds`).
        // Writing the result only when it changes keeps prepaint from looping.
        let measure = view.downgrade();
        let canvas = div()
            .relative()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .bg(colors.bg)
            .on_children_prepainted(move |bounds, _window, cx| {
                let Some(rect) = bounds.first().copied() else {
                    return;
                };
                let _ = measure.update(cx, |this, cx| {
                    if this.canvas_bounds != rect {
                        this.canvas_bounds = rect;
                        cx.notify();
                    }
                });
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    let (local_x, local_y) = this.local_at(x, y);
                    this.dragging = true;
                    this.last_drag_x = local_x;
                    this.last_drag_y = local_y;
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.dragging {
                        this.dragging = false;
                        cx.notify();
                    }
                }),
            )
            // Capture-phase listener that fires for any mouse-up where this
            // hitbox is not hovered (`div.rs`: `!hitbox.is_hovered`), which is
            // exactly the release that happens outside the canvas — over the
            // toolbar, the status bar, or outside the window if the platform
            // delivers the up. Without it a drag released off-canvas would stay
            // armed and the next move over the canvas would keep panning.
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.dragging {
                        this.dragging = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                // `MouseMoveEvent::dragging()` reports whether the left button is
                // still held (`interactive.rs`). Trust it over our own flag: a
                // release that never reached us (window lost, platform quirk)
                // then self-heals on the next move instead of panning forever.
                if this.dragging && !event.dragging() {
                    this.dragging = false;
                    cx.notify();
                }
                let (x, y) =
                    this.local_at(f32::from(event.position.x), f32::from(event.position.y));
                if this.dragging {
                    this.pan_x += x - this.last_drag_x;
                    this.pan_y += y - this.last_drag_y;
                    this.last_drag_x = x;
                    this.last_drag_y = y;
                }
                this.pointer_x = x;
                this.pointer_y = y;
                cx.notify();
            }))
            // `ScrollEvent`/`on_scroll`: the `ScrollWheelEvent`/`on_scroll_wheel`
            // names are deprecated aliases in 0.3.14 (`interactive.rs:542`,
            // `div.rs:401`).
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let delta_y = match event.delta {
                    ScrollDelta::Pixels(delta) => f32::from(delta.y),
                    ScrollDelta::Lines(delta) => delta.y * WHEEL_LINE_PX,
                };
                let (x, y) =
                    this.local_at(f32::from(event.position.x), f32::from(event.position.y));
                this.pointer_x = x;
                this.pointer_y = y;
                this.zoom_at(x, y, delta_y);
                cx.notify();
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                // Log a count only: dropped file names are user data and must
                // not reach stdout or any log sink.
                this.dropped_count = paths.0.len();
                println!("[spike] dropped {} path(s)", this.dropped_count);
                cx.notify();
            }))
            // Measuring layer: transparent, no hitbox, first child so its bounds
            // land at index 0 of `on_children_prepainted`.
            .child(div().absolute().inset_0())
            // World axes: the origin of world space, so panning is visible.
            .child(
                div()
                    .absolute()
                    .left(px(self.pan_x))
                    .top(px(0.))
                    .w(px(1.))
                    .h_full()
                    .bg(colors.border),
            )
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(self.pan_y))
                    .w_full()
                    .h(px(1.))
                    .bg(colors.border),
            )
            .child(
                div()
                    .absolute()
                    .left(px(card_left))
                    .top(px(card_top))
                    .w(px(card_w))
                    .h(px(card_h))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(colors.accent)
                    .overflow_hidden()
                    .child(
                        img(ImageSource::Image(self.image.clone()))
                            .w_full()
                            .h_full(),
                    ),
            )
            // Crosshair at the pointer: visual proof the coordinate mapping is right.
            .child(
                div()
                    .absolute()
                    .left(px(pointer_x - 3.))
                    .top(px(pointer_y - 3.))
                    .w(px(6.))
                    .h(px(6.))
                    .rounded(px(3.))
                    .bg(colors.accent),
            )
            // Canvas-local origin (0,0): the calibration gate for the coordinate
            // math. It makes the pointer reading falsifiable on screen: with the
            // crosshair on this corner the status bar must read 指针 (0, 0) ±1px.
            // If the hard-coded toolbar height drifts from the real layout, the
            // reading is off by exactly that difference — which is why production
            // must measure the real element bounds (see gpui-spike.md §6.6).
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .w(px(14.))
                    .h(px(14.))
                    .border_1()
                    .border_color(colors.accent),
            )
            .child(
                div()
                    .absolute()
                    .left(px(18.))
                    .top(px(2.))
                    .text_xs()
                    .text_color(colors.accent)
                    .child(SharedString::from("原点 (0,0)")),
            )
            .child(
                div()
                    .absolute()
                    .left(px(12.))
                    .bottom(px(12.))
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .bg(colors.surface)
                    .border_1()
                    .border_color(colors.border)
                    .text_xs()
                    .text_color(colors.fg_muted)
                    .child(SharedString::from(status)),
            );

        let body = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.bg)
            .child(toolbar)
            .child(canvas);

        div()
            .size_full()
            .child(FocusScope::new(&self.focus).root().size_full().child(body))
    }
}
