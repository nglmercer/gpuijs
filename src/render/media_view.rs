use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use serde_json::json;

use crate::css::cascade::Computed;
use crate::media;
use crate::media::Player;

use super::Root;
use super::images::natural_size;

impl Root {
    /// Gives each `<video>` and `<audio>` a player for its source (its `src`, else its first
    /// `<source>`'s) and its `loop` and `muted` attributes; `autoplay` starts a new one.
    pub(super) fn sync_media(&mut self) {
        let tree = &self.tree;
        for (&id, slot) in &mut self.media {
            let node = tree.get(id);
            let source = node.children.iter().map(|&c| tree.get(c)).find(|c| c.tag == "source" && c.props.src.is_some());
            let src = node.props.src.as_ref().or(source.and_then(|s| s.props.src.as_ref()));
            if slot.as_ref().map(|p| &p.src) != src {
                *slot = src.and_then(|src| Player::open(src, node.tag == "video"));
                if let Some(player) = slot.as_mut().filter(|_| node.props.attrs.contains_key("autoplay")) {
                    player.play();
                    self.bridge.event(id, "media", json!({ "event": "play" }));
                }
            }
            if let Some(player) = slot {
                // Back in the document, decoders may run again: a paused seek must decode
                // its frame, and play() restarts playback. Still detached, the release
                // from an earlier removal stands.
                if super::messages::tree_connected(tree, id) {
                    player.reattach();
                }
                player.looping = node.props.attrs.contains_key("loop");
                player.set_muted(node.props.attrs.contains_key("muted"));
            }
        }
    }

    /// Reports what media did since the last render to JS, and keeps frames coming while any
    /// plays or loads.
    // shortcut: a playing video rebuilds the whole page each frame; give it its own view if pages get slow.
    pub(super) fn poll_media(&mut self, window: &mut Window) {
        let mut busy = false;
        for (&id, player) in self.media.iter_mut().filter_map(|(id, p)| Some((id, p.as_mut()?))) {
            let mut events = Vec::new();
            busy |= player.poll(&mut events);
            for event in events {
                self.bridge.event(id, "media", event);
            }
        }
        if busy {
            window.request_animation_frame();
        }
    }

    /// Plays or pauses from the media controls, as JS's `play()`/`pause()` would.
    fn toggle_media(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(Some(player)) = self.media.get_mut(&id) else {
            return;
        };
        let event = match player.playing() {
            true => {
                player.pause();
                "pause"
            }
            false => {
                player.play();
                "play"
            }
        };
        self.bridge.event(id, "media", json!({ "event": event }));
        cx.notify();
    }

    /// A `<video>`: its current frame, letterboxed in its box as browsers draw video, with a
    /// control bar over it under `controls`. An `<audio>` shows only the bar, and only then.
    pub(super) fn media_element(&self, id: u64, c: &Computed) -> AnyElement {
        let node = self.tree.get(id);
        let video = node.tag == "video";
        let player = self.media.get(&id).and_then(Option::as_ref);
        let attr = |k: &str| node.props.attrs.get(k).and_then(|v| v.trim().parse::<f32>().ok());
        // Chrome's sizes: a video's own (300×150 until it is known), its audio bar's.
        let size = match video {
            true => player.and_then(Player::natural_size).unwrap_or((300.0, 150.0)),
            false => (300.0, 54.0),
        };
        // One attribute alone sizes the other side at the video's ratio, as in a browser.
        let size = match (attr("width"), attr("height")) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * size.1 / size.0),
            (None, Some(h)) => (h * size.0 / size.1, h),
            (None, None) => size,
        };
        let mut el = self.boxed(id, c);
        natural_size(el.style(), size);
        if let Some(frame) = player.and_then(|p| p.frame.clone()) {
            // CSS's initial `fill` would stretch it; a video keeps its shape unless styled to.
            let fit = match c.image.fit {
                gpui::ObjectFit::Fill => gpui::ObjectFit::Contain,
                fit => fit,
            };
            el = el.child(gpui::surface(frame).object_fit(fit).size_full());
        }
        if node.props.attrs.contains_key("controls") {
            el = el.child(self.media_controls(id, player, video));
        }
        el.into_any_element()
    }

    /// Play/pause, the time, and how far it has played, in white over a video's foot or on
    /// Chrome's grey audio bar.
    // shortcut: no seeking, volume or fullscreen; add them when an app relies on native controls.
    fn media_controls(&self, id: u64, player: Option<&Player>, video: bool) -> Div {
        let playing = player.is_some_and(Player::playing);
        let (now, total) = player.map_or((0.0, f64::NAN), |p| (p.current_time(), p.duration()));
        let played = if total > 0.0 { (now / total).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let (ink, track) = match video {
            true => (gpui::rgb(0xffffff), gpui::rgba(0xffffff66)),
            false => (gpui::rgb(0x000000), gpui::rgba(0x0000004d)),
        };
        let this = self.this.clone();
        let toggle = div()
            .id(("media-toggle", id))
            .cursor_pointer()
            .child(if playing { "❚❚" } else { "▶" })
            .on_click(move |_, _, cx| {
                let _ = this.update(cx, |root, cx| root.toggle_media(id, cx));
            });
        let bar = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .px(px(14.0))
            .text_size(px(13.0))
            .text_color(ink)
            .child(toggle)
            .child(format!("{} / {}", media::clock(now), media::clock(total)))
            .child(div().flex_1().h(px(4.0)).rounded_full().bg(track).child(div().h_full().rounded_full().w(gpui::relative(played)).bg(ink)));
        match video {
            true => bar.absolute().left_0().right_0().bottom_0().h(px(36.0)).bg(gpui::rgba(0x00000080)),
            false => bar.size_full().rounded_full().bg(gpui::rgb(0xf1f3f4)),
        }
    }
}
