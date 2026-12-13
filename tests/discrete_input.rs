use std::cell::Cell;
use std::rc::Rc;

use gpui::ParentElement;
use gpui::{
    Context, InteractiveElement, IntoElement, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, PlatformInput, Render, Styled, TestAppContext, Window, div, point, px,
};

struct Control {
    left: Rc<Cell<f32>>,
    presses: Rc<Cell<usize>>,
    releases: Rc<Cell<usize>>,
}

impl Render for Control {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let presses = self.presses.clone();
        let releases = self.releases.clone();
        div().relative().size_full().child(
            div()
                .absolute()
                .left(px(self.left.get()))
                .top(px(0.))
                .size(px(40.))
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    presses.set(presses.get() + 1)
                })
                .on_mouse_up(MouseButton::Left, move |_, _, _| {
                    releases.set(releases.get() + 1)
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
            releases: Rc::new(Cell::new(0)),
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

#[gpui::test]
fn queues_a_press_until_the_application_settles(cx: &mut TestAppContext) {
    cx.add_empty_window().update(|window, cx| {
        let left = Rc::new(Cell::new(0.));
        let presses = Rc::new(Cell::new(0));
        let releases = Rc::new(Cell::new(0));
        window.replace_root(cx, |_, _| Control {
            left: left.clone(),
            presses: presses.clone(),
            releases: releases.clone(),
        });
        window.draw_settled(cx).clear();

        let busy = Rc::new(Cell::new(true));
        window.set_input_busy(busy.clone());
        window.on_before_discrete_input(|window, cx| {
            window.draw_settled(cx).clear();
        });
        let down = || {
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(65.), px(15.)),
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            })
        };
        let up = || {
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(65.), px(15.)),
                modifiers: Modifiers::default(),
                click_count: 1,
            })
        };

        window.simulate_platform_input(down(), cx);
        assert_eq!(presses.get(), 0);
        assert!(window.has_deferred_input());
        window.simulate_platform_input(up(), cx);
        assert!(window.has_deferred_input());

        // The acknowledgement's draw applies the layout before the press is hit-tested.
        left.set(50.);
        busy.set(false);
        assert!(window.dispatch_deferred_input(cx));
        assert_eq!(presses.get(), 1);
        assert!(window.dispatch_deferred_input(cx));
        assert_eq!(releases.get(), 1);
        assert!(!window.has_deferred_input());
    });
}
