//! Real-window regression for the pinned Ely TextInput layout seam.
//! Synthetic composition uses EntityInputHandler, not the system IME.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use ely_core::forms::TextInput;
use ely_core::theme::{Mode, Theme};
use gpui::{
    App, AppContext, Bounds, Context, Entity, EntityId, EntityInputHandler, Focusable, IntoElement,
    ParentElement, Pixels, Render, Styled, Window, WindowBounds, WindowOptions, div, point, px,
    size,
};
use gpui_platform::application;

#[path = "../src/editor/app_assets.rs"]
mod app_assets;
#[allow(dead_code)]
#[path = "../src/palette.rs"]
mod palette;

#[path = "../src/editor/input_frame.rs"]
mod input_frame;
use input_frame::{TextSpace, text_frame};

#[derive(Clone, Copy, Debug)]
struct Case {
    zoom: f32,
    width: f32,
    height: f32,
    selected: bool,
    prompt: bool,
    read_only: bool,
}

#[derive(Default, Debug)]
struct Geometry {
    frame: Option<Bounds<Pixels>>,
    footer: Option<Bounds<Pixels>>,
}

struct Probe {
    input: Entity<TextInput>,
    case: Case,
    geometry: Rc<RefCell<Geometry>>,
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.case;
        let z = c.zoom;
        *self.geometry.borrow_mut() = Geometry::default();
        let observed = self.geometry.clone();
        // The node chrome follows node_card/node_text_body; the input
        // frame and adapter below are the actual production implementation.
        let tokens = palette::canvas_tokens();
        let input_frame = text_frame(
            self.input.clone(),
            TextSpace::new(c.width, c.height, z, c.selected, c.prompt),
            c.read_only,
            [tokens.border, tokens.node_bg, tokens.fg],
            cx,
        );
        let mut body = div()
            .flex_1()
            .min_h(px(0.0))
            .p(px(8.0 * z))
            .flex()
            .flex_col()
            .gap(px(4.0 * z))
            .on_children_prepainted(move |bounds, _, _| {
                let mut g = observed.borrow_mut();
                g.frame = bounds.first().copied();
                g.footer = bounds.get(1).copied();
            })
            .child(input_frame);
        if c.prompt && z >= 0.75 {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(10.0 * z))
                    .child("16 字")
                    .child(div().h(px(22.0 * z)).child("应用文本")),
            );
        }
        let face = div()
            .size_full()
            .border(px(if c.selected { 2.0 } else { 1.0 }))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(div().h(px(2.0 * z)).w_full())
            .child(div().h(px(45.0 * z)).flex_shrink_0().border_b_1())
            .child(body);
        div().size_full().child(
            div()
                .absolute()
                .left(px(71.0))
                .top(px(63.0))
                .w(px(c.width * z))
                .h(px(c.height * z))
                .child(face),
        )
    }
}

#[derive(Debug, PartialEq)]
struct InputState {
    entity: EntityId,
    text: String,
    committed: String,
    selection: Range<usize>,
    cursor: usize,
    label: String,
    marked: Option<Range<usize>>,
    edits: (u64, bool),
    focused: bool,
}

fn input_state(input: &Entity<TextInput>, window: &mut Window, cx: &mut App) -> InputState {
    input.update(cx, |i, cx| InputState {
        entity: input.entity_id(),
        text: i.text().to_owned(),
        committed: i.committed().to_owned(),
        selection: i.selection(),
        cursor: i.cursor(),
        label: i.label_text().to_string(),
        marked: i.marked_text_range(window, cx),
        edits: i.edits(),
        focused: i.focus_handle(cx).is_focused(window),
    })
}

fn inside(child: Bounds<Pixels>, parent: Bounds<Pixels>) -> bool {
    let epsilon = px(0.55); // Physical-pixel rounding at fractional zoom.
    child.left() >= parent.left() - epsilon
        && child.top() >= parent.top() - epsilon
        && child.right() <= parent.right() + epsilon
        && child.bottom() <= parent.bottom() + epsilon
}

fn same_bounds(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    inside(a, b) && inside(b, a)
}

#[derive(Default)]
struct Checks {
    passed: usize,
    failed: usize,
}

impl Checks {
    fn check(&mut self, id: &str, ok: bool, detail: impl std::fmt::Debug) {
        if ok {
            self.passed += 1;
        } else {
            self.failed += 1;
        }
        println!(
            "{{\"id\":{id:?},\"ok\":{ok},\"detail\":{:?}}}",
            format!("{detail:?}")
        );
    }
}

fn run(cx: &mut App, result: &Cell<Option<bool>>) -> gpui::Result<()> {
    let geometry = Rc::new(RefCell::new(Geometry::default()));
    let initial = Case {
        zoom: 1.0,
        width: 288.0,
        height: 199.0,
        selected: true,
        prompt: true,
        read_only: false,
    };
    let handle = cx.open_window(
        WindowOptions {
            show: false,
            focus: false,
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(80.0), px(80.0)),
                size(px(800.0), px(700.0)),
            ))),
            ..Default::default()
        },
        |window, cx| {
            let input = cx.new(|cx| {
                TextInput::new(window, cx)
                    .multi_line(6, 12)
                    .max_len(20_000)
                    .label("Canvas text regression")
            });
            cx.new(|_| Probe {
                input,
                case: initial,
                geometry: geometry.clone(),
            })
        },
    )?;
    let input = handle.read(cx)?.input.clone();
    let mut checks = Checks::default();
    // The same entity is reused across all text modes and all actual frames.
    for prompt in [true, false] {
        for lines in [1_usize, 6, 8, 16] {
            for mode in ["caret", "selection", "preedit"] {
                let text = format!("{}12", "line\n".repeat(lines - 1));
                cx.update_window(handle.into(), |_, window, cx| {
                    input.update(cx, |i, cx| {
                        i.set_text(text.clone(), cx);
                        let end = text.len();
                        i.select(
                            if mode == "selection" {
                                end - 2..end
                            } else {
                                end..end
                            },
                            cx,
                        );
                        if mode == "preedit" {
                            i.replace_and_mark_text_in_range(
                                None,
                                "ni'hao",
                                Some(6..6),
                                window,
                                cx,
                            );
                        }
                    });
                    window.focus(&input.read(cx).focus_handle(cx), cx);
                })?;
                let before =
                    cx.update_window(handle.into(), |_, w, cx| input_state(&input, w, cx))?;
                checks.check(
                    "state-precondition",
                    before.focused
                        && !before.label.is_empty()
                        && (mode != "preedit"
                            || (before.marked.is_some()
                                && before.edits.1
                                && before.text != before.committed)),
                    &before,
                );
                for (index, (zoom, width, height, selected)) in [
                    (1.0, 288.0, 199.0, true),
                    (1.0, 220.0, 160.0, false),
                    (1.0, 390.0, 300.0, true),
                    (0.75, 288.0, 199.0, true),
                    (0.623, 220.0, 160.0, false),
                    (0.5, 288.0, 199.0, true),
                    (0.623, 390.0, 300.0, true),
                    (0.75, 288.0, 199.0, false),
                    (1.0, 288.0, 199.0, true),
                    (1.0, 288.0, 120.0, true),
                    (1.0, 288.0, 199.0, true),
                    (0.75, 288.0, 120.0, true),
                    (0.75, 288.0, 199.0, true),
                    (0.5, 60.0, 40.0, true),
                    (1.0, 288.0, 199.0, true),
                    (1.0, 288.0, 199.0, true),
                    (1.0, 288.0, 199.0, true),
                ]
                .into_iter()
                .enumerate()
                {
                    let case = Case {
                        zoom,
                        width,
                        height,
                        selected,
                        prompt,
                        read_only: index == 15,
                    };
                    handle.update(cx, |probe, _, cx| {
                        probe.case = case;
                        cx.notify();
                    })?;
                    // No root or input entity borrow crosses a draw.
                    cx.update_window(handle.into(), |_, window, cx| {
                        window.draw(cx).clear(cx);
                    })?;
                    let space = TextSpace::new(width, height, zoom, selected, prompt);
                    let editable = space.can_edit() && !case.read_only;
                    if !editable {
                        cx.update_window(handle.into(), |_, window, cx| {
                            input.update(cx, |i, cx| {
                                i.replace_text_in_range(None, "must not replace draft", window, cx)
                            });
                        })?;
                    }
                    let after =
                        cx.update_window(handle.into(), |_, w, cx| input_state(&input, w, cx))?;
                    let (bounds, caret, boxes) = {
                        let i = input.read(cx);
                        (
                            i.bounds(),
                            i.caret_bounds(),
                            i.bounds_for_range(i.selection()),
                        )
                    };
                    let g = geometry.borrow();
                    let frame = g.frame.expect("frame must be laid out");
                    let pad = px(6.0 * zoom + 1.0);
                    let content = Bounds::new(
                        frame.origin + point(pad, pad),
                        size(frame.size.width - 2.0 * pad, frame.size.height - 2.0 * pad),
                    );
                    let id = format!(
                        "{}-{lines}-{mode}-{index}",
                        if prompt { "prompt" } else { "note" }
                    );
                    checks.check(&format!("{id}-state"), before == after, (&before, &after));
                    checks.check(
                        &format!("{id}-bounds"),
                        content.left() > px(71.0)
                            && content.top() > px(63.0)
                            && bounds.is_some_and(|b| same_bounds(b, content))
                            && (!space.can_edit()
                                || ((f32::from(content.size.height) - space.height).abs() < 0.55
                                    && (f32::from(content.size.width) - space.width).abs() < 0.55))
                            && input.read(cx).is_disabled() != editable,
                        (case, &g, bounds, content),
                    );
                    checks.check(
                        &format!("{id}-caret"),
                        if space.can_edit() {
                            caret.is_some_and(|b| {
                                inside(b, content)
                                    && (f32::from(b.size.height) - 16.0 * zoom).abs() < 0.55
                            })
                        } else {
                            input.read(cx).is_disabled() && before == after
                        },
                        (editable, caret, content),
                    );
                    checks.check(
                        &format!("{id}-selection"),
                        if !space.can_edit() {
                            input.read(cx).is_disabled() && before == after
                        } else if mode == "selection" {
                            !boxes.is_empty() && boxes.iter().all(|b| inside(*b, content))
                        } else {
                            !boxes.is_empty()
                                && boxes
                                    .iter()
                                    .all(|b| b.size.width == px(0.0) && inside(*b, content))
                        },
                        (&boxes, content),
                    );
                    checks.check(
                        &format!("{id}-footer"),
                        if prompt && zoom >= 0.75 {
                            g.footer.is_some_and(|f| {
                                frame.bottom() <= f.top() + px(0.55)
                                    && (f32::from(f.size.height) - 22.0 * zoom).abs() < 0.55
                            })
                        } else {
                            g.footer.is_none()
                        },
                        &g,
                    );
                }
            }
        }
    }
    checks.check(
        "complete",
        checks.passed + checks.failed == 2064,
        "all frame and state checks executed",
    );
    println!(
        "{{\"input_layout_matrix\":\"done\",\"passed\":{},\"failed\":{}}}",
        checks.passed, checks.failed
    );
    result.set(Some(checks.failed == 0));
    if checks.failed != 0 {
        std::process::exit(1);
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    let result = Rc::new(Cell::new(None));
    let outcome = result.clone();
    application()
        .with_assets(ely_core::Assets::before(app_assets::AppAssets))
        .run(move |cx| {
            if let Err(error) = ely_core::init(cx) {
                eprintln!("Ely initialization failed: {error}");
                outcome.set(Some(false));
                std::process::exit(1);
            }
            Theme::set_palette(
                Mode::Light,
                Some(palette::drawcanvas_palette(Mode::Light)),
                cx,
            );
            Theme::set_mode_now(Mode::Light, cx);
            if let Err(error) = run(cx, &outcome) {
                eprintln!("Layout matrix failed: {error}");
                outcome.set(Some(false));
                std::process::exit(1);
            }
            cx.quit();
        });
    if result.get() == Some(true) {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
