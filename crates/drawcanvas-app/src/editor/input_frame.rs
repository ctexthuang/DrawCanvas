//! Layout adapter for Ely's pinned TextInput root. It keeps the original
//! entity, accessibility identity, input handler, actions and text element.

use ely_core::forms::TextInput;
use gpui::{
    AlignItems, App, Display, Div, Entity, EntityId, Focusable, GridTemplate, GridTemplateMinSize,
    Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Stateful, Styled,
    View, ViewElement, Window, div, px, relative,
};

/// Content space after the original node's chrome. Face and frame borders
/// stay in screen pixels; padding, footer and header follow the canvas zoom.
pub(super) struct TextSpace {
    pub width: f32,
    pub height: f32,
    pub line_height: f32,
    pub font_size: f32,
    zoom: f32,
}

impl TextSpace {
    pub fn new(width: f32, height: f32, zoom: f32, selected: bool, prompt: bool) -> Self {
        let borders = 2.0 * if selected { 2.0 } else { 1.0 } + 2.0;
        let footer = if prompt && zoom >= 0.75 {
            22.0 + 4.0
        } else {
            0.0
        };
        Self {
            width: (width - 16.0 - 12.0) * zoom - borders,
            height: (height - 2.0 - 45.0 - 16.0 - 12.0 - footer) * zoom - borders,
            line_height: 16.0 * zoom,
            font_size: 11.0 * zoom,
            zoom,
        }
    }

    pub fn can_edit(&self) -> bool {
        self.width >= self.font_size && self.height >= self.line_height
    }
}

/// The same frame is used by the canvas and the real-layout regression.
pub(super) fn text_frame(
    input: Entity<TextInput>,
    space: TextSpace,
    read_only: bool,
    colors: [Hsla; 3],
    cx: &App,
) -> Div {
    let focus = input.read(cx).focus_handle(cx);
    let can_edit = space.can_edit();
    let mut frame = div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .p(px(6.0 * space.zoom))
        .rounded(px(6.0 * space.zoom))
        .border_1()
        .border_color(colors[0])
        .bg(colors[1])
        .text_size(px(space.font_size))
        .line_height(px(space.line_height))
        .text_color(colors[2])
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&focus, cx);
            cx.stop_propagation();
        })
        .child(ViewElement::new(CanvasTextInput::new(
            input, can_edit, read_only,
        )));
    if !can_edit {
        frame = frame.child(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .child("增大节点以继续编辑（草稿已保留）"),
        );
    }
    frame
}

pub(super) struct CanvasTextInput {
    input: Entity<TextInput>,
    space_available: bool,
    read_only: bool,
}

impl CanvasTextInput {
    pub fn new(input: Entity<TextInput>, space_available: bool, read_only: bool) -> Self {
        Self {
            input,
            space_available,
            read_only,
        }
    }
}

impl View for CanvasTextInput {
    fn entity_id(&self) -> Option<EntityId> {
        Some(self.input.entity_id())
    }

    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let disabled = !self.space_available || self.read_only;
        let mut root = self.input.update(cx, |input, cx| {
            if input.is_disabled() != disabled {
                input.set_disabled(disabled, cx);
            }
            input.render(window, cx).into_any_element()
        });
        let Some(styled) = root.downcast_mut::<Stateful<Div>>() else {
            // A pinned upstream root change must fail visibly, never render an
            // unconstrained editor that can overwrite or hide the user's draft.
            self.input
                .update(cx, |input, cx| input.set_disabled(true, cx));
            return div()
                .child("文本编辑器布局不兼容，草稿已保留")
                .into_any_element();
        };
        let style = styled.style();
        style.size.width = Some(relative(1.0).into());
        style.min_size.height = Some(px(0.0).into());
        style.flex_grow = Some(1.0);
        style.flex_shrink = Some(1.0);
        style.flex_basis = Some(px(0.0).into());
        style.display = Some(Display::Grid);
        style.grid_rows = Some(GridTemplate {
            repeat: 1,
            min_size: GridTemplateMinSize::Zero,
        });
        style.grid_cols = Some(GridTemplate {
            repeat: 1,
            min_size: GridTemplateMinSize::Zero,
        });
        style.align_items = Some(AlignItems::Stretch);
        if !self.space_available {
            // Keep the same input mounted, including composition and focus,
            // but do not draw a clipped caret or accept edits below one line.
            style.opacity = Some(0.0);
        }
        root
    }
}
