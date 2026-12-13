use std::time::Instant;

use gpui::{Context, StyleRefinement, px};
use serde_json::json;

use crate::css::Env;
use crate::css::Pseudo;
use crate::css::cascade::restyle_in_place;
use crate::css::cascade::{Computed, PSEUDO, PSEUDO_TEXT, StateStyle, StyleCache, pseudo_id};
use crate::css::props::{Disp, GENERATED, counter_style};
use crate::transition::Look;
use crate::tree;
use crate::tree::{IdMap, IdSet, Tree};

use super::{Root, UiState};

/// The text `new` adds to `old` when it only adds at the end: to the last sheet, or as new sheets.
pub(super) fn appended(old: &[String], new: &[String]) -> Option<String> {
    let (last, before) = old.split_last()?;
    let grown = new.get(before.len())?;
    // Split between rules only, or the added text would start inside one.
    let between_rules = last.trim_end().is_empty() || last.trim_end().ends_with('}');
    if new.len() < old.len()
        || before != &new[..before.len()]
        || !grown.starts_with(last.as_str())
        || !between_rules
    {
        return None;
    }
    let mut text = grown[last.len()..].to_owned();
    for sheet in &new[old.len()..] {
        text.push('\n');
        text.push_str(sheet);
    }
    Some(text)
}

/// Counter `name`'s value at `owner`'s generated box: from the nearest `counter-reset` whose
/// scope it is in (the element, a previous sibling, or theirs up the tree), plus every
/// increment since, in document order.
// shortcut: a counter nobody resets counts from 0 at the root rather than at the element.
fn counter_value(tree: &Tree, styles: &IdMap<std::rc::Rc<Computed>>, owner: u64, after: bool, name: &str) -> i32 {
    let find = |x: u64, reset: bool| {
        let c = styles.get(&x)?.counters.as_ref()?;
        let list = if reset { &c.reset } else { &c.increment };
        list.iter().rev().find(|(n, _)| n == name).map(|(_, v)| *v)
    };
    let inc = |x: u64| find(x, false).unwrap_or(0);
    let own = |x: u64, with_after: bool| {
        inc(x) + inc(pseudo_id(x, Pseudo::Before)) + if with_after { inc(pseudo_id(x, Pseudo::After)) } else { 0 }
    };
    let children = |x: u64| tree.nodes.get(&x).map(|n| n.children.clone()).unwrap_or_default();
    // A subtree's increments, past any that start a counter of their own.
    fn subtree(x: u64, own: &dyn Fn(u64, bool) -> i32, reset: &dyn Fn(u64) -> bool, children: &dyn Fn(u64) -> Vec<u64>) -> i32 {
        if reset(x) {
            return 0;
        }
        own(x, true) + children(x).into_iter().map(|k| subtree(k, own, reset, children)).sum::<i32>()
    }
    let resets = |x: u64| find(x, true).is_some();
    let inside = |x: u64| children(x).into_iter().map(|k| subtree(k, &own, &resets, &children)).sum::<i32>();
    let mut total = own(owner, false) + if after { inside(owner) + inc(pseudo_id(owner, Pseudo::After)) } else { 0 };
    let mut at = owner;
    loop {
        if let Some(r) = find(at, true) {
            return r + total;
        }
        let Some(parent) = tree.nodes.get(&at).and_then(|n| n.parent) else {
            return total;
        };
        let siblings = children(parent);
        let before = siblings.iter().position(|&s| s == at).unwrap_or(0);
        for &s in siblings[..before].iter().rev() {
            if let Some(r) = find(s, true) {
                return r + own(s, true) + inside(s) + total;
            }
            total += subtree(s, &own, &resets, &children);
        }
        at = parent;
        total += own(at, false);
    }
}

/// An element's DOM children that generate boxes. A closed details box slots only its
/// first summary; unlike the element children, direct text cannot be hidden by the UA rule.
fn tree_children(tree: &Tree, id: u64) -> Vec<u64> {
    let node = tree.get(id);
    if node.tag != "details" || node.props.attrs.contains_key("open") {
        return node.children.clone();
    }
    let mut summary = false;
    node.children
        .iter()
        .copied()
        .filter(|&c| {
            let is_summary = tree.get(c).tag == "summary" && !summary;
            summary |= is_summary;
            is_summary
        })
        .collect()
}

impl Root {
    pub(super) fn restyle_frame(&mut self, env: Env, cx: &mut Context<Self>) {
        if self.env != Some(env) {
            self.style_cache = StyleCache::default();
            self.changes.all = true;
        }
        let changes = std::mem::take(&mut self.changes);
        let mut recheck_boxes = false;
        if !changes.is_empty() {
            // New list rows have no cached rectangles to invalidate. Only moving or
            // detaching an existing subtree can hide a previously measured descendant.
            let relocated = changes.attached.iter().chain(&changes.gone).any(|id| {
                self.styles.contains_key(id) && self.tree.nodes.contains_key(id)
            });
            // What transitioning elements show now, so a restyle that changes them (a class
            // or attribute flip, the theme) transitions from there, as in a browser. Elements
            // whose props changed too: a transition can arrive with the change it animates
            // (vaul ends a drag with `transition: none` and sets one with the new transform).
            let changed: IdSet = changes.props.iter().copied().collect();
            let before: Vec<(u64, Look, Look)> = changed
                .union(&self.transitioning)
                .filter_map(|&id| Some((id, self.styles.get(&id)?)))
                .map(|(id, c)| {
                    (
                        id,
                        Look::of(&self.shown(id, c)).resolved(c.color),
                        Look::of(self.target(id, c)).resolved(c.color),
                    )
                })
                .collect();
            self.remove_freed_styles(&changes.gone);
            let (cache, text) = (&self.font_ch, cx.text_system());
            // One family at a time, as stylesheets name them: listing every installed family
            // up front took ~450ms of launch.
            let fonts = &|f: &str| {
                *cache.borrow_mut().entry(f.to_owned()).or_insert_with(|| {
                    let id = text.font_id(&gpui::font(f.to_owned())).ok()?;
                    Some(text.advance(id, px(100.0), '0').map_or(0.5, |s| f32::from(s.width) / 100.0))
                })
            };
            let restyled = gpui::profile::time("restyle", || {
                restyle_in_place(
                    &self.tree,
                    &self.sheet,
                    &env,
                    fonts,
                    &self.style_cache,
                    &self.container_sizes.borrow(),
                    &mut self.styles,
                    &changes,
                )
            });
            recheck_boxes = relocated
                || restyled.changed.iter().any(|id| {
                    self.styles.get(id).is_some_and(|style| {
                        matches!(style.disp, Disp::None | Disp::Contents)
                            || self.target(*id, style).display == Some(gpui::Display::None)
                    })
                });
            let mut cull = self.cull.borrow_mut();
            if changes.all {
                cull.invalidate_all();
            }
            cull.invalidate(&self.tree, restyled.changed, &|n| {
                self.flows(n) && self.cullable(n)
            });
            for id in &changes.gone {
                cull.forget_node(*id);
            }
            drop(cull);
            let styles = &self.styles;
            self.container_sizes
                .borrow_mut()
                .retain(|id, _| styles.get(id).is_some_and(|c| c.container));
            if changes.all {
                self.track_all_styles();
            } else {
                let ids = restyled.visited.into_iter().chain(changes.gone);
                for id in ids {
                    self.track_style(id);
                }
            }
            let now = Instant::now();
            for (id, shown, old_target) in before {
                let Some((c, tr)) = self
                    .styles
                    .get(&id)
                    .and_then(|c| Some((c, c.transition.as_ref()?)))
                else {
                    continue;
                };
                if old_target.moves(&Look::of(self.target(id, c)).resolved(c.color), tr) {
                    self.states.entry(id).or_default().changed = Some((now, shown));
                }
            }
        }
        self.report_boxless_layout(recheck_boxes);
    }

    /// The cascade is the app's stylesheet followed by injected ones; a bad one is skipped, not fatal.
    pub(super) fn restyle_sheets(&mut self) {
        let mut sheet = self.app_sheet.clone();
        for text in &self.injected {
            match sheet.with_injected(text) {
                Ok(next) => sheet = next,
                Err(e) => eprintln!("[gpuijs] injected <style> rejected: {e:#}"),
            }
        }
        self.sheet = sheet;
        self.style_cache = StyleCache::default();
        self.changes.all = true;
    }

    /// Takes freed nodes' styles out of `styles`, to be dropped later (see `drop_garbage`). When
    /// most go (a cleared list), the rest move to a fresh map instead: a `Computed` is over a
    /// kilobyte, and moving tens of thousands out one by one took longer than the restyle.
    pub(super) fn remove_freed_styles(&mut self, gone: &[u64]) {
        let tree = &self.tree;
        let freed = |id: u64| !tree.nodes.contains_key(&(id & (PSEUDO_TEXT - 1)));
        if gone.len() * 2 > self.styles.len() {
            let mut old = std::mem::take(&mut self.styles);
            let kept: Vec<u64> = old.keys().copied().filter(|&id| !freed(id)).collect();
            self.styles.reserve(old.capacity());
            for id in kept {
                self.styles.insert(id, old.remove(&id).unwrap());
            }
            self.garbage.push(Box::new(old));
            return;
        }
        let mut removed = Vec::new();
        for &id in gone.iter().filter(|&&id| freed(id)) {
            for key in [
                id,
                pseudo_id(id, Pseudo::Before),
                pseudo_id(id, Pseudo::After),
            ] {
                removed.extend(self.styles.remove(&key));
            }
        }
        self.garbage.push(Box::new(removed));
    }

    /// Frees what removed nodes left; called once JS no longer waits on this draw.
    pub(super) fn drop_garbage(&mut self) {
        drop(self.tree.take_garbage());
        self.garbage.clear();
    }

    /// The node's style for its current hover/focus state, partway through a transition if one runs.
    /// The style the node's state calls for, before any transition or animation.
    pub(super) fn target<'a>(&self, id: u64, c: &'a Computed) -> &'a StyleRefinement {
        self.target_state(id, c).map_or(&c.base, |state| &state.style)
    }

    pub(super) fn target_state<'a>(&self, id: u64, c: &'a Computed) -> Option<&'a StateStyle> {
        let state = self.states.get(&id);
        // shortcut: a group's hover switches its descendants without a transition.
        let group = c
            .group
            .as_ref()
            .filter(|(g, _)| self.states.get(g).is_some_and(|s| s.hovered));
        let focused = state.is_some_and(|s| s.focused);
        // shortcut: hover styles don't combine with `:focus-visible` ones; the latter win.
        if let Some(style) = c.focus_visible.as_deref()
            && self.has_visible_focus(id)
        {
            return Some(style);
        }
        // `:focus-within` rules are among the `:focus` ones: focus inside the element shows them.
        // shortcut: so do its `:focus` rules (a focusable box with focus inside it is rare).
        let within = !focused && c.focus.is_some() && self.focus_inside(id);
        match state.map_or((false, within), |s| (s.hovered, s.focused || within)) {
            (true, true) => c
                .hover_focus
                .as_deref()
                .or(c.focus.as_deref())
                .or(c.hover.as_deref()),
            (false, true) => c.focus.as_deref(),
            (true, false) => c.hover.as_deref(),
            (false, false) => group.map(|(_, style)| &**style),
        }
    }

    pub(super) fn has_visible_focus(&self, id: u64) -> bool {
        // A text field or editing host retains its focus indication during pointer use.
        self.states.get(&id).is_some_and(|s| s.focused)
            && (!self.reported.pointer_focus.get()
                || self.inputs.contains_key(&id)
                || self.is_editing_host(id))
    }

    /// Whether something inside `id` has focus.
    pub(super) fn focus_inside(&self, id: u64) -> bool {
        let tree = &self.tree;
        self.states.iter().filter(|(_, s)| s.focused).any(|(&f, _)| {
            std::iter::successors(tree.nodes.get(&f).and_then(|n| n.parent), |&p| tree.nodes.get(&p).and_then(|n| n.parent))
                .any(|p| p == id)
        })
    }

    pub(super) fn shown(&self, id: u64, c: &Computed) -> StyleRefinement {
        let state = self.states.get(&id);
        let target = self.target(id, c);
        let mut style = target.clone();
        if matches!(
            self.tree.get(id).tag.as_str(),
            "img" | "input" | "textarea" | "select" | "canvas" | "video" | "audio" | "embed" | "object" | "iframe"
        ) {
            style.item_is_replaced = Some(true);
        }
        if let (Some(t), Some((since, from))) = (&c.transition, state.and_then(|s| s.changed.as_ref())) {
            if !t.is_done(since.elapsed()) {
                Look::mix(
                    from,
                    &Look::of(target).resolved(c.color),
                    t.progress(since.elapsed()),
                    t,
                )
                .apply(&mut style);
                self.animating.set(true);
                self.animated.borrow_mut().insert(id);
            } else if self.transition_reported.borrow().get(&id) != Some(since) {
                // Finished this frame: a `transitionend` per property that changed, as the DOM
                // fires — the real property names even for `transition-property: all`.
                self.transition_reported.borrow_mut().insert(id, *since);
                let to = Look::of(target).resolved(c.color);
                for property in from.moving(&to, t) {
                    self.bridge.event(
                        id,
                        "transitionend",
                        json!({ "propertyName": property, "elapsedTime": t.duration }),
                    );
                }
            }
        }
        let mut clocks = self.animation_clocks.borrow_mut();
        match &c.animation {
            Some(animation) => {
                // An animation starts when the element first shows with it, and again if it changes.
                let now = Instant::now();
                let (name, start, reported) = clocks
                    .entry(id)
                    .or_insert_with(|| (animation.name.clone(), now, false));
                if *name != animation.name {
                    (*name, *start, *reported) = (animation.name.clone(), now, false);
                }
                let elapsed = now.duration_since(*start).as_secs_f32();
                if let Some(look) = animation.sample(&Look::of(&style), elapsed) {
                    look.apply(&mut style);
                }
                if !animation.is_done(elapsed) {
                    self.animating.set(true);
                    self.animated.borrow_mut().insert(id);
                } else if !*reported {
                    *reported = true;
                    self.bridge.event(
                        id,
                        "animationend",
                        json!({
                            "animationName": animation.name,
                            "elapsedTime": animation.duration * animation.iterations,
                        }),
                    );
                }
            }
            None => {
                clocks.remove(&id);
            }
        }
        style
    }

    pub(super) fn set_state(&mut self, id: u64, update: impl FnOnce(&mut UiState), cx: &mut Context<Self>) {
        if self.change_state(id, update) {
            cx.notify();
        }
    }

    pub(super) fn change_state(&mut self, id: u64, update: impl FnOnce(&mut UiState)) -> bool {
        let shown = self
            .styles
            .get(&id)
            .map(|c| Look::of(&self.shown(id, c)).resolved(c.color));
        let state = self.states.entry(id).or_default();
        let before = (state.hovered, state.focused);
        update(state);
        // gpui reports focus a frame after we already applied it; a repeat must not restart the transition.
        if before == (state.hovered, state.focused) {
            return false;
        }
        state.changed = shown.map(|look| (Instant::now(), look));
        self.cull
            .borrow_mut()
            .invalidate(&self.tree, [id], &|n| self.cullable(n));
        true
    }

    /// Updates the state styles, transition tracking and generated boxes for a restyled or removed node.
    pub(super) fn track_style(&mut self, id: u64) {
        let c = self.styles.get(&id);
        let group = c.and_then(|c| Some(c.group.as_ref()?.0));
        let transition = c.is_some_and(|c| c.transition.is_some());
        if c.is_some_and(|c| c.hover.is_some() || c.hover_focus.is_some()) {
            self.hover_styled.insert(id);
        } else {
            self.hover_styled.remove(&id);
        }
        let old = match group {
            Some(g) => self.group_of.insert(id, g),
            None => self.group_of.remove(&id),
        };
        if old != group {
            if let Some(o) = old
                && let Some(n) = self.groups.get_mut(&o)
            {
                *n -= 1;
                if *n == 0 {
                    self.groups.remove(&o);
                }
            }
            if let Some(g) = group {
                *self.groups.entry(g).or_default() += 1;
            }
        }
        match transition {
            true => self.transitioning.insert(id),
            false => self.transitioning.remove(&id),
        };
        for kind in [Pseudo::Before, Pseudo::After] {
            self.sync_pseudo_box(pseudo_id(id, kind));
        }
    }

    /// `track_style` for every node, after a full restyle.
    pub(super) fn track_all_styles(&mut self) {
        self.hover_styled.clear();
        self.groups.clear();
        self.group_of.clear();
        self.transitioning.clear();
        let ids: Vec<u64> = self
            .styles
            .keys()
            .copied()
            .filter(|id| id & PSEUDO == 0)
            .collect();
        for id in ids {
            self.track_style(id);
        }
        // Generated boxes of nodes no longer styled (detached ones) go too.
        let styles = &self.styles;
        self.tree
            .nodes
            .retain(|&id, _| id & PSEUDO == 0 || styles.contains_key(&(id & !PSEUDO_TEXT)));
    }

    /// `content` text with its `attr()`s and `counter()`s (see `GENERATED`) filled in for the
    /// generated box of `owner` (its `::after` when `after`).
    // shortcut: filled in when the box is styled; counters don't follow later sibling changes.
    fn generated(&self, owner: u64, after: bool, text: &str) -> String {
        let (open, shut) = GENERATED;
        let mut out = String::new();
        let mut parts = text.split(open);
        out.push_str(parts.next().unwrap_or(""));
        for part in parts {
            let (marker, rest) = part.split_once(shut).unwrap_or((part, ""));
            let words: Vec<&str> = marker.split(' ').collect();
            match words[..] {
                ["attr", name] => out.extend(self.tree.nodes.get(&owner).and_then(|n| n.props.attrs.get(name)).cloned()),
                ["counter", name, style] => {
                    let n = counter_value(&self.tree, &self.styles, owner, after, name);
                    let label = counter_style(style).label(n).unwrap_or_default();
                    out.push_str(label.trim_end_matches([' ', '.']));
                }
                _ => {}
            }
            out.push_str(rest);
        }
        out
    }

    /// A `::before`/`::after` box as a host-only node under its element, with its `content` as a
    /// text child, or gone when it has no style. They aren't among its children, so selectors and
    /// JS never see them; `kids` lays them out.
    fn sync_pseudo_box(&mut self, id: u64) {
        let text_id = id | PSEUDO_TEXT;
        let Some(c) = self.styles.get(&id) else {
            self.tree.nodes.remove(&id);
            self.tree.nodes.remove(&text_id);
            return;
        };
        let owner = id & (PSEUDO_TEXT - 1);
        let mut text = c.content.clone().unwrap_or_default();
        if text.contains(GENERATED.0) {
            text = self.generated(owner, id == pseudo_id(owner, Pseudo::After), &text);
        }
        let node = tree::Node {
            tag: "::pseudo".into(),
            children: if text.is_empty() {
                vec![]
            } else {
                vec![text_id]
            },
            parent: Some(owner),
            ..Default::default()
        };
        self.tree.nodes.insert(id, node);
        if !text.is_empty() {
            let text = tree::Node {
                text: Some(text),
                parent: Some(id),
                ..Default::default()
            };
            self.tree.nodes.insert(text_id, text);
        }
    }

    /// An element's children for layout: its `::before` box, its children, its `::after` box.
    pub(super) fn kids(&self, id: u64) -> Vec<u64> {
        // A generated box has none of its own (and its id would name itself).
        let generated = |kind| {
            Some(pseudo_id(id, kind))
                .filter(|p| id & PSEUDO == 0 && self.tree.nodes.contains_key(p))
        };
        let children = tree_children(&self.tree, id);
        let mut out = Vec::new();
        for c in generated(Pseudo::Before)
            .into_iter()
            .chain(children.iter().copied())
            .chain(generated(Pseudo::After))
        {
            // `display: contents` generates no box: its children are laid out in its place (MUI
            // X's grid viewport, around its header and the absolutely placed rows).
            match self.styles.get(&c).is_some_and(|s| s.disp == Disp::Contents) {
                true => out.extend(self.kids(c)),
                false => out.push(c),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_text_added_at_the_end_is_parsed_alone() {
        let s = |v: &[&str]| v.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let old = s(&[".a{}", ".b{}"]);
        assert_eq!(appended(&old, &s(&[".a{}", ".b{}.c{}"])).as_deref(), Some(".c{}"));
        assert_eq!(appended(&old, &s(&[".a{}", ".b{}", ".d{}"])).as_deref(), Some("\n.d{}"));
        // A rule added to an earlier sheet comes before later ones: everything is parsed again.
        assert_eq!(appended(&old, &s(&[".a{}.c{}", ".b{}"])), None);
        assert_eq!(appended(&old, &s(&[".a{}"])), None);
        assert_eq!(appended(&s(&[".a{color:"]), &s(&[".a{color:red}"])), None);
        assert_eq!(appended(&[], &s(&[".a{}"])), None);
    }

    #[test]
    fn counters_count_from_their_reset_in_document_order() {
        use crate::protocol::{Op, Props};
        use crate::tree::{BODY, Tree};
        // ol.c (from 4) > li, li > (ol.c > li, li), li: the inner list counts on its own.
        let css = ".c { counter-reset: n 4 } .i::before { counter-increment: n; content: counter(n) }";
        let sheet = crate::css::Stylesheet::parse(css).unwrap();
        let mut tree = Tree::default();
        let el = |id, class: &str| Op::El(id, "div".into(), Props { class: class.into(), ..Default::default() });
        for (id, class, parent) in [(2, "c", BODY), (3, "i", 2), (4, "i", 2), (5, "c", 4), (6, "i", 5), (7, "i", 5), (8, "i", 2)] {
            tree.apply(el(id, class));
            tree.apply(Op::Append(parent, id));
        }
        let env = crate::css::Env { width: 800.0, height: 600.0, dark: false, scale: 1.0 };
        let styles = crate::css::cascade::compute(&tree, &sheet, &env, &|_| Some(0.5));
        let at = |id| counter_value(&tree, &styles, id, false, "n");
        assert_eq!([3, 4, 6, 7, 8].map(at), [5, 6, 5, 6, 7]);
    }

    #[test]
    fn closed_details_layout_keeps_only_the_first_summary() {
        use crate::protocol::{Op, Props};
        use crate::tree::{BODY, Tree};
        let mut tree = Tree::default();
        let el = |id, tag: &str| Op::El(id, tag.into(), Props::default());
        for op in [
            el(2, "details"),
            Op::Append(BODY, 2),
            Op::Txt(3, "hidden".into()),
            Op::Append(2, 3),
            el(4, "summary"),
            Op::Append(2, 4),
            el(5, "div"),
            Op::Append(2, 5),
            el(6, "summary"),
            Op::Append(2, 6),
        ] {
            tree.apply(op);
        }
        assert_eq!(tree_children(&tree, 2), vec![4]);
        tree.apply(Op::Set(2, Props { attrs: [("open".to_string(), String::new())].into_iter().collect(), ..Default::default() }));
        assert_eq!(tree_children(&tree, 2), vec![3, 4, 5, 6]);
    }
}
