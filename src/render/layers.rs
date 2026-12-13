use gpui::{
    AnyElement, Div, InteractiveElement, IntoElement, ParentElement, Refineable, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, TextStyleRefinement, div,
};

use crate::css::props::Disp;
use crate::tree::{HTML, IdSet};

use super::Root;
use super::events::at;

pub(super) fn has_transform(style: &StyleRefinement) -> bool {
    style.translate.is_some() || style.rotate.is_some() || style.scale.is_some() || style.skew.is_some()
}

/// Transparent shadows are placeholders kept for transitions; there is nothing to paint.
/// Whether a box draws nothing of its own: no background, border or shadow.
pub(super) fn paints_nothing(s: &StyleRefinement) -> bool {
    let b = &s.border_widths;
    s.background
        .as_ref()
        .is_none_or(|f| f.color().is_none_or(|c| c.is_transparent()))
        && [b.top, b.right, b.bottom, b.left]
            .iter()
            .all(|w| w.is_none_or(|w| w.is_zero()))
        && [&s.box_shadow, &s.inset_shadow]
            .iter()
            .all(|v| v.as_ref().is_none_or(|v| v.iter().all(|sh| sh.color.a == 0.0)))
}

/// Fixed descendants share their outer layer's priority. A painted backdrop must precede
/// its nested fixed panel in both paint and hit order. A transparent wrapper can instead
/// contain a fixed backdrop and an in-flow panel: paint that panel after the backdrop.
/// shortcut: the wrapper's in-flow content is grouped together as a single draw.
fn fixed_order(
    id: u64,
    outer: Option<i32>,
    fixed: &dyn Fn(u64) -> Option<bool>,
    transparent: &dyn Fn(u64) -> bool,
    z_of: &dyn Fn(u64) -> Option<i32>,
    children_of: &dyn Fn(u64) -> Vec<u64>,
    out: &mut Vec<(u64, i32)>,
) {
    let Some(is_fixed) = fixed(id) else {
        return;
    };
    let z = match is_fixed {
        true => Some(outer.unwrap_or_else(|| layer_z(id, z_of, children_of))),
        false => outer,
    };
    let wrapper = is_fixed && transparent(id);
    if let (true, Some(z)) = (is_fixed && !wrapper, z) {
        out.push((id, z));
    }
    for kid in children_of(id) {
        fixed_order(kid, z, fixed, transparent, z_of, children_of, out);
    }
    if let (true, Some(z)) = (wrapper, z) {
        out.push((id, z));
    }
}

/// A deferred draw's priority for a z-index, in the same order.
/// The top layer's paint priority: over every z-index.
// shortcut: modal dialogs stack in document order, not the order they were opened.
const TOP_LAYER: usize = z_priority(i32::MAX) + 1;

pub(super) const fn z_priority(z: i32) -> usize {
    (z as i64 - i32::MIN as i64) as usize
}

/// The z-index a fixed layer stacks by. One without its own takes the nearest z-index inside it:
/// Radix copies its content's `getComputedStyle(content).zIndex` onto the fixed popper wrapper,
/// which gpuijs can't answer from JS, so a tooltip's `z-50` would otherwise sink below a `z-50`
/// toolbar painted before it.
fn layer_z(
    id: u64,
    z_of: &dyn Fn(u64) -> Option<i32>,
    children_of: &dyn Fn(u64) -> Vec<u64>,
) -> i32 {
    let mut queue = std::collections::VecDeque::from([id]);
    while let Some(n) = queue.pop_front() {
        if let Some(z) = z_of(n) {
            return z;
        }
        queue.extend(children_of(n));
    }
    0
}

impl Root {
    /// Whether an ancestor groups its descendants' painting, as a CSS stacking context: a fixed
    /// box, a positioned one with a z-index, or one see-through, transformed or animating. A
    /// z-index inside one stacks within it, so the box isn't lifted out of it (a menu's sticky
    /// subheaders fade and grow in with the menu). Ancestors are built first, so `animated`
    /// already holds those animating in this frame.
    pub(super) fn in_stacking_context(&self, id: u64) -> bool {
        let animated = self.animated.borrow();
        std::iter::successors(self.tree.get(id).parent, |&a| self.tree.get(a).parent).any(|a| {
            self.styles.get(&a).is_some_and(|s| {
                let b = &s.base;
                s.fixed
                    || (s.z_index.is_some() && b.position.is_some())
                    || b.opacity.is_some_and(|o| o < 1.0)
                    || b.rotate.is_some()
                    || b.scale.is_some()
                    || b.skew.is_some()
                    || b.translate.is_some()
                    || animated.contains(&a)
            })
        })
    }

    pub(super) fn fixed_layers(&self) -> Vec<AnyElement> {
        let fixed = |id: u64| {
            let c = self.styles.get(&id)?;
            (c.disp != Disp::None).then_some(c.fixed)
        };
        let z_of = |id: u64| self.styles.get(&id).and_then(|c| c.z_index);
        let children_of = |id: u64| self.tree.get(id).children.clone();
        let mut order = Vec::new();
        let transparent = |id| {
            let c = &self.styles[&id];
            paints_nothing(self.target(id, c))
        };
        fixed_order(HTML, None, &fixed, &transparent, &z_of, &children_of, &mut order);
        let ids: IdSet = order.iter().map(|&(id, _)| id).collect();
        *self.fixed_wrappers.borrow_mut() = order
            .iter()
            .filter_map(|&(id, _)| {
                std::iter::successors(self.tree.get(id).parent, |&a| self.tree.get(a).parent)
                    .find(|a| ids.contains(a))
            })
            .collect();
        order
            .into_iter()
            .filter_map(|(id, z)| {
                let node = self.tree.get(id);
                // A modal dialog is in the top layer: over everything, against the window.
                let modal = node.tag == "dialog" && node.props.modal;
                let el = if modal {
                    // Browsers lay a modal dialog out as a shrink-to-fit item centered in the
                    // viewport. gpui's absolutely positioned layout instead resolves both opposing
                    // insets before `width/height: fit-content`, which stretches the dialog to the
                    // window. Center it as a normal flex item in the fixed layer.
                    let mut c = self.styles.get(&id)?.as_ref().clone();
                    let strip_position = |s: &mut StyleRefinement| {
                        s.position = None;
                        s.inset = Default::default();
                        s.margin = Default::default();
                    };
                    strip_position(&mut c.base);
                    if let Some(s) = c.active.as_deref_mut() {
                        strip_position(s);
                    }
                    for state in [
                        &mut c.hover,
                        &mut c.focus,
                        &mut c.hover_focus,
                        &mut c.focus_visible,
                    ] {
                        if let Some(s) = state.as_deref_mut() {
                            strip_position(&mut s.style);
                        }
                    }
                    if let Some((_, s)) = &mut c.group {
                        strip_position(&mut s.style);
                    }
                    self.build_box_styled(id, &c)?
                } else {
                    self.build_box(id)?
                };
                let mut text = TextStyleRefinement::default();
                let ancestors: Vec<u64> =
                    std::iter::successors(self.tree.get(id).parent, |&a| self.tree.get(a).parent)
                        .collect();
                for a in ancestors.into_iter().rev() {
                    if let Some(t) = self.styles.get(&a).and_then(|c| c.base.text.as_ref()) {
                        text.refine(t);
                    }
                }
                let mut layer = div().absolute().top_0().left_0().size_full();
                // Inside a transformed ancestor it is placed against that box, not the window.
                if !modal
                    && let Some(Some(b)) = self
                    .fixed_containing_block(id)
                    .and_then(|a| self.containing_blocks.borrow().get(&a).copied())
                {
                    let s = layer.style();
                    s.inset.left = Some(b.origin.x.into());
                    s.inset.top = Some(b.origin.y.into());
                    s.size.width = Some(b.size.width.into());
                    s.size.height = Some(b.size.height.into());
                }
                if modal {
                    layer = layer
                        .child(self.backdrop(id))
                        .flex()
                        .items_center()
                        .justify_center();
                }
                let mut layer = layer.child(el);
                layer.style().text = Some(text);
                // Higher z-index paints later, equal ones in `fixed_order` (gpui's sort is stable),
                // among the page's raised boxes too (a z-99999 modal over a z-99999 header).
                let priority = match modal {
                    true => TOP_LAYER,
                    false => z_priority(z),
                };
                Some(gpui::deferred(layer).with_priority(priority).into_any_element())
            })
            .collect()
    }

    /// What a modal dialog covers the page with: its `::backdrop`'s look over the whole window,
    /// taking the pointer from the page. A click on it is the dialog's, as in a browser ("click
    /// outside to close" compares `event.target` with the dialog).
    pub(super) fn backdrop(&self, dialog: u64) -> Stateful<Div> {
        let mut el = div().id(("backdrop", dialog)).occlude();
        if let Some(c) = self.styles.get(&dialog).and_then(|c| c.backdrop_box.as_ref()) {
            *el.style() = c.base.clone();
        }
        let el = el.absolute().top_0().left_0().size_full();
        if !self.tree.get(dialog).props.listens("click") {
            return el;
        }
        let bridge = self.bridge.clone();
        el.on_click(move |_, window, _| bridge.event(dialog, "click", at(window)))
    }

    /// A fixed box's containing block when it isn't the window: its nearest transformed ancestor, as
    /// in CSS (MUI X puts a sparkline's tooltip in the data grid's translated rows).
    /// shortcut: `filter`, `perspective`, `will-change` and `contain` make none here.
    pub(super) fn fixed_containing_block(&self, id: u64) -> Option<u64> {
        std::iter::successors(self.tree.get(id).parent, |&a| self.tree.get(a).parent).find(|a| {
            self.styles.get(a).is_some_and(|c| has_transform(&c.base))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn z_priorities_keep_z_order() {
        let p = [i32::MIN, -1, 0, 1, 99999, i32::MAX].map(z_priority);
        assert!(p.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn fixed_layers_without_a_z_index_take_their_contents() {
        // 1 > 2 > (3 z-50, 4 z-10); 5 has its own z-index 7 and a child 6 at z-90.
        let z_of = |id| match id {
            3 => Some(50),
            4 => Some(10),
            5 => Some(7),
            6 => Some(90),
            _ => None,
        };
        let children_of = |id| match id {
            1 => vec![2],
            2 => vec![3, 4],
            5 => vec![6],
            _ => vec![],
        };
        assert_eq!(layer_z(1, &z_of, &children_of), 50);
        assert_eq!(layer_z(5, &z_of, &children_of), 7);
        assert_eq!(layer_z(9, &z_of, &children_of), 0);
    }

    #[test]
    fn a_fixed_backdrop_stays_behind_its_panel_in_both_nesting_patterns() {
        // TailAdmin's modal: 1 > (2 page, 3 fixed z-99999 > (4 fixed backdrop, 5 panel)), 6 fixed,
        // 7 hidden fixed.
        let fixed = |id| match id {
            3 | 4 | 6 => Some(true),
            7 => None,
            _ => Some(false),
        };
        let z_of = |id| (id == 3).then_some(99999);
        let children_of = |id| match id {
            1 => vec![2, 3, 6, 7],
            3 => vec![4, 5],
            _ => vec![],
        };
        let mut order = Vec::new();
        fixed_order(1, None, &fixed, &|id| id == 3, &z_of, &children_of, &mut order);
        assert_eq!(order, [(4, 99999), (3, 99999), (6, 0)]);

        // A painted backdrop (3) with a fixed, percentage-centered panel (4).
        order.clear();
        fixed_order(1, None, &fixed, &|_| false, &z_of, &children_of, &mut order);
        assert_eq!(order, [(3, 99999), (4, 99999), (6, 0)]);
    }
}
