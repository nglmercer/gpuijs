use std::cell::Cell;
use std::rc::Rc;

use gpui::ParentElement;
use gpui::{
    Context, InteractiveElement, IntoElement, Modifiers, MouseButton, MouseDownEvent,
    PlatformInput, Render, Styled, TestAppContext, Window, div, point, px,
};

struct Control {
    left: Rc<Cell<f32>>,
    presses: Rc<Cell<usize>>,
}

impl Render for Control {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let presses = self.presses.clone();
        div().relative().size_full().child(
            div()
                .absolute()
                .left(px(self.left.get()))
                .top(px(0.))
                .size(px(40.))
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    presses.set(presses.get() + 1)
                }),
        )
    }
}

#[gpui::test]
fn dispatches_a_press_against_pending_layout(cx: &mut TestAppContext) {
    cx.add_empty_window().update(|window, cx| {
        let left = Rc::new(Cell::new(0.));
        let presses = Rc::new(Cell::new(0));
        window.replace_root(cx, |_, _| Control {
            left: left.clone(),
            presses: presses.clone(),
        });
        window.draw_settled(cx).clear();

        // The application has applied state changes but is still coalescing its frame.
        left.set(50.);
        let press = || {
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(65.), px(15.)),
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            })
        };
        window.simulate_platform_input(press(), cx);
        assert_eq!(presses.get(), 0);

        window.on_before_discrete_input(|window, cx| window.draw_settled(cx).clear());
        window.simulate_platform_input(press(), cx);
        assert_eq!(presses.get(), 1);
    });
}
