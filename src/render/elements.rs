use std::path::PathBuf;

use gpui::{
    AnyElement, DefiniteLength, Div, ImageSource, InteractiveElement, IntoElement, Length,
    MouseButton, ParentElement, Refineable, Stateful, StatefulInteractiveElement, StyleRefinement,
    Styled, StyledImage, TextStyleRefinement, canvas, div, img, point, px,
};
use serde_json::json;

use crate::css::cascade::Computed;
use crate::css::props::{Disp, REM, TableRole};
use crate::css::warn_once;
use crate::sticky::Sticky;
use crate::tree::{BODY, HTML};

use super::Root;
use super::controls::type_is;
use super::images::{clipped_svg_image, data_image, file_url_path};
use super::layers::{paints_nothing, z_priority};
use super::layout::unreported;

// A raised absolute panel paints in front of the page just like a fixed layer.
// GPUI otherwise dispatches to overlapping native controls behind its padding too,
// so an underlying field can take focus even when the DOM target is correct.
fn blocks_pointer(c: &Computed) -> bool {
    c.fixed || (c.base.position == Some(gpui::Position::Absolute) && c.z_index.is_some_and(|z| z > 0))
}

fn visible_shadows(mut s: StyleRefinement) -> StyleRefinement {
    for shadows in [&mut s.box_shadow, &mut s.inset_shadow].into_iter().flatten() {
        shadows.retain(|s| s.color.a > 0.0);
    }
    s
}

impl Root {
    /// The element for a node in page flow; `position: fixed` boxes are built by `fixed_layers`.
    pub(super) fn build(&self, id: u64) -> Option<AnyElement> {
        let c = self.styles.get(&id)?;
        if c.fixed {
            return None;
        }
        let el = self.build_box(id)?;
        // A positioned box with a positive z-index paints over the page after it (a header's
        // dropdown over the cards below), keeping its place in layout and its ancestors' clip.
        // shortcut: positioned boxes without one still paint in tree order; lift them too if a page needs it.
        Some(match c.z_index {
            Some(z) if z > 0 && c.base.position.is_some() && !self.in_stacking_context(id) => gpui::deferred(el)
                .with_priority(z_priority(z))
                .clipped()
                .into_any_element(),
            _ => el,
        })
    }

    pub(super) fn build_box(&self, id: u64) -> Option<AnyElement> {
        self.build_box_styled(id, self.styles.get(&id)?)
    }

    pub(super) fn build_box_styled(&self, id: u64, c: &Computed) -> Option<AnyElement> {
        let node = self.tree.get(id);
        if c.disp == Disp::None {
            return None;
        }
        // A range is a slider (its type read case-insensitively, as `sync_ranges` registers
        // it): checked before text fields so a mixed-case `type="Range"` can never render
        // through a text entity the older spelling mistake might have created.
        if node.tag == "input" && type_is(&node.props, "range") {
            return Some(self.range(id, c));
        }
        if let Some(input) = self.inputs.get(&id) {
            input.inert.set(c.no_pointer);
            *input.placeholder_style.borrow_mut() = c.placeholder.clone();
            input.selection_style.set(c.selection);
            input.caret_color.set(c.caret_color);
            input.grows.set(c.field_grows);
            input.resize.set(c.resize);
            input.native_appearance.set(c.native_appearance);
            let el = self.boxed(id, c).child(input.entity.clone());
            if c.no_pointer || self.tree.disabled_state(id) == Some(true) {
                return Some(el.into_any_element());
            }
            // Clicking anywhere in the box focuses the field, and shows the focus style on this press
            // rather than after gpui reports the focus change at the end of the next frame.
            let (focus, this) = (input.focus.clone(), self.this.clone());
            let el = el.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus);
                let _ = this.update(cx, |root, cx| root.set_state(id, |s| s.focused = true, cx));
                // The root would otherwise treat this as a click outside and blur.
                cx.stop_propagation();
            });
            return Some(el.into_any_element());
        }
        if node.tag == "select" {
            return Some(self.select(id, c));
        }
        if matches!(node.tag.as_str(), "progress" | "meter") {
            return Some(self.gauge(id, c));
        }
        if node.tag == "canvas" {
            return Some(self.canvas(id, c));
        }
        if node.tag == "iframe" {
            return Some(self.iframe(id, c));
        }
        if matches!(node.tag.as_str(), "video" | "audio") {
            return Some(self.media_element(id, c));
        }
        if node.tag == "svg" {
            return Some(self.svg(id, c));
        }
        if node.tag == "table" || c.table.role == Some(TableRole::Table) {
            return Some(self.table(id, c));
        }
        if node.tag == "img" {
            let source = match node.props.src.as_deref().filter(|src| !src.is_empty()) {
                Some(src) => {
                    // Local files and data URLs. Remote URLs need an HTTP client in gpui.
                    let file = file_url_path(src).unwrap_or_else(|| PathBuf::from(src));
                    let mut source = data_image(src).map_or_else(|| file.into(), ImageSource::from);
                    if let Some(points) = &c.clip_polygon {
                        match clipped_svg_image(src, points) {
                            Some(clipped) => source = clipped,
                            None => warn_once("clip-path on an image that is not SVG"),
                        }
                    }
                    source
                }
                // An image with no source can still have a CSS box.
                None => ImageSource::from(|_: &mut gpui::Window, _: &mut gpui::App| None),
            };
            let mut image = img(source)
                .object_fit(c.image.fit)
                .object_position(point(c.image.at.0, c.image.at.1));
            *image.style() = visible_shadows(self.shown(id, c));
            if c.no_pointer {
                image.style().mouse_cursor = None;
            }
            // gpui clips overflow to rectangles, so an image takes the rounded corners of the box
            // clipping it (an avatar's `overflow-hidden rounded-full`) unless it has its own.
            let own = &image.style().corner_radii;
            let unrounded = [
                own.top_left,
                own.top_right,
                own.bottom_right,
                own.bottom_left,
            ]
            .iter()
            .all(Option::is_none);
            if unrounded
                && let Some(parent) = node.parent.and_then(|p| self.styles.get(&p))
                && parent.base.overflow.x == Some(gpui::Overflow::Hidden)
            {
                image.style().corner_radii = parent.base.corner_radii.clone();
            }
            if let Some(report) = self.image_layout_probe(id, c, image.style()) {
                image = image.on_prepaint(report);
            }
            let mut image = image.id(("n", id));
            if blocks_pointer(c) && !c.no_pointer {
                image = image.occlude();
            }
            image = self.wire_box_actions(image, id, c, c.no_pointer);
            if !c.no_pointer {
                image = self.wire_box_pointer(image.hitbox_tag(id), id);
            }
            return Some(image.into_any_element());
        }
        let mut el = self.boxed(id, c);
        // Sticky boxes aren't offset in flow; `Sticky` moves them while scrolled.
        let sticky_top = c.sticky.then(|| el.style().inset.top.take()).flatten();
        let el = match self.marker(id) {
            // An inside marker leads the item's content, which keeps to its right.
            // shortcut: wrapped lines hang under the content, not back under the marker.
            Some((marker, true)) => {
                el.style().display = Some(gpui::Display::Flex);
                let content = self.children(div().id(("list-item", id)).flex_1().min_w_0(), id, c.disp);
                let mut m = div().flex_none().whitespace_nowrap();
                if let Some(t) = c.marker.as_ref().and_then(|m| m.text.clone()) {
                    *m.text_style() = Some(t);
                }
                el.items_baseline()
                    .child(m.child(marker))
                    .child(content)
            }
            _ => self.children(el, id, c.disp),
        };
        // The host-painted overlay thumb goes on last, over the content (see `scrollbar`).
        let el = self.scrollbar(el, id, c);
        let el = el.into_any_element();
        Some(match sticky_top {
            Some(Length::Definite(DefiniteLength::Absolute(top))) => {
                Sticky::new(el, top.to_pixels(px(REM))).into_any_element()
            }
            // shortcut: only `top` sticks; percent, `bottom`, `left` and `right` are ignored.
            _ => el,
        })
    }

    /// A div carrying the node's own box: styles, state styles and events.
    pub(super) fn boxed(&self, id: u64, c: &Computed) -> Stateful<Div> {
        let props = &self.tree.get(id).props;
        let mut el = div().id(("n", id));
        *el.style() = visible_shadows(self.shown(id, c));
        if (type_is(props, "checkbox") || type_is(props, "radio"))
            && props.attrs.contains_key("checked")
            && let Some(accent) = c.accent
        {
            let ua_fill: gpui::Fill = gpui::rgb(0x0075ff).into();
            let ua_color: gpui::Hsla = gpui::rgb(0x0075ff).into();
            if el.style().background == Some(ua_fill) {
                el.style().background = Some(accent.into());
            }
            if el.style().border_color == Some(ua_color) {
                el.style().border_color = Some(accent);
            }
        }
        // A `display: contents` parent has no box to pass its text style down through.
        // shortcut: text directly inside one doesn't get it; only its elements do.
        let contents = std::iter::successors(self.tree.get(id).parent, |&p| self.tree.get(p).parent)
            .map_while(|p| self.styles.get(&p).filter(|s| s.disp == Disp::Contents))
            .collect::<Vec<_>>();
        if !contents.is_empty() {
            let mut text = TextStyleRefinement::default();
            for s in contents.iter().rev() {
                if let Some(t) = &s.base.text {
                    text.refine(t);
                }
            }
            if let Some(own) = &el.style().text {
                text.refine(own);
            }
            el.style().text = Some(text);
        }
        // A fixed box (a modal's overlay, a drawer, a popover) takes the pointer where it is, as
        // the topmost box does in a browser: what it covers gets no hover or press. Its own
        // contents are in front of it and stay interactive; `document` listens at window level.
        // A transparent one around other fixed boxes (MUI's modal root around its backdrop) draws
        // nothing over them, so it doesn't either: they stack just under it (see `fixed_order`),
        // and a press on its empty area is the backdrop's. Presses on its content bubble to it in JS.
        let wrapper = c.fixed
            && self.fixed_wrappers.borrow().contains(&id)
            && paints_nothing(el.style());
        // `pointer-events: none` (MUI's outline over a field): no hitbox, so presses, hovers and
        // the cursor are those of what is behind it.
        let no_pointer = c.no_pointer || wrapper;
        if blocks_pointer(c) && !no_pointer {
            el = el.occlude();
        }
        if no_pointer {
            el.style().mouse_cursor = None;
        }
        if let Some((list, prev)) = self.in_list.take()
            && self.tree.get(id).parent == Some(list)
        {
            el = self.kid_probe(el, id, c, list, prev);
        }
        if let Some(paint) = self.transformed_fill(id, el.style()) {
            el = el.child(paint);
        }
        if id == HTML {
            // The root fills the window and scrolls, like a browser viewport.
            el = el.size_full().overflow_y_scroll();
            if el.style().background.is_none() {
                el.style().background = self
                    .styles
                    .get(&BODY)
                    .and_then(|b| b.base.background.clone())
                    // A browser's canvas is white when the page paints nothing.
                    .or(Some(gpui::white().into()));
            }
        }
        // A scroll container's offset goes to JS as it changes: `scroll` events and `scrollTop`.
        let scroller = [el.style().overflow.x, el.style().overflow.y].contains(&Some(gpui::Overflow::Scroll));
        let mut own_scroll = None;
        if scroller {
            let handle = self.scrolls.borrow_mut().entry(id).or_insert_with(unreported).0.clone();
            el = el.track_scroll(&handle);
            own_scroll = Some(handle);
            let (scrolls, bridge) = (self.scrolls.clone(), self.bridge.clone());
            let frame = self.frame.get();
            let probe = canvas(
                move |_, _, _, _| {
                    if let Some((handle, last)) = scrolls.borrow_mut().get_mut(&id) {
                        let now = handle.offset();
                        if now != *last {
                            // The first report only tells JS the box scrolls (`scrollIntoView` looks for one).
                            let init = f32::from(last.x).is_nan();
                            *last = now;
                            let (left, top) = (-f32::from(now.x), -f32::from(now.y));
                            bridge.event(id, "scroll", json!({ "scrollLeft": left, "scrollTop": top, "init": init, "layoutFrame": frame }));
                        }
                    }
                },
                |_, _, _, _| {},
            );
            el = el.child(probe.absolute().top_0().left_0().size_0());
        }
        // Absolute boxes in a static body are placed against the viewport (the initial containing
        // block), not its height: a centered `top-1/2` 404 sat above the window in a 0px body.
        // shortcut: a body taller than the window still places them against its own height.
        if id == BODY && c.base.position.is_none() && el.style().min_size.height.is_none() {
            el.style().min_size.height = Some(gpui::relative(1.).into());
        }
        if let Some(active) = c.active.as_deref()
            && !no_pointer
        {
            let mut a = visible_shadows(active.style.clone());
            if self.tree.get(id).tag == "svg" {
                // The SVG wrapper handles clipping together with raster selection.
                a.overflow = Default::default();
            } else if let Some(pressed) = self.focused_press_style(id, c) {
                a.overflow = pressed.style.overflow.clone();
            }
            el = el.active(move |_| a);
        }
        el = self.wire_box_actions(el, id, c, no_pointer);
        el = self.layout_probes(el, id, c, own_scroll);
        if no_pointer {
            return el;
        }
        self.wire_box_pointer(el.hitbox_tag(id), id)
    }
}
