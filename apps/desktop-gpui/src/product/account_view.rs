use gpui::{Div, div, prelude::*};

pub fn plan_gate(
    allowed: bool,
    content: impl IntoElement,
    on_blocked: impl Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Div {
    let gate = div().relative().child(content);
    if allowed {
        return gate;
    }
    gate.opacity(0.6).child(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .cursor_not_allowed()
            .on_mouse_down(gpui::MouseButton::Left, on_blocked),
    )
}
