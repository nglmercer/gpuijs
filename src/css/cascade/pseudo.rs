use std::rc::Rc;

use crate::css::props::Disp;
use crate::css::{Entry, Pseudo};

use super::{Cascaded, Computed, Inherited, MarkerStyle, PlaceholderStyle, Walk, WebkitScrollbar};

/// A pseudo-element's box (`::before`, `::after`, `::backdrop`) from its cascade: it has no states.
pub(super) fn generated(c: Cascaded) -> Computed {
    Computed {
        zoom: c.inherited.zoom,
        color: c.inherited.color,
        accent: c.inherited.accent,
        caret_color: c.inherited.caret_color,
        scrollbar_width: c.inherited.scrollbar_width,
        scrollbar_color: c.inherited.scrollbar_color,
        color_scheme: c.inherited.color_scheme,
        dark: c.dark,
        rtl: c.inherited.rtl,
        case: c.inherited.case,
        ws: c.inherited.ws,
        no_pointer: c.inherited.no_pointer,
        backdrop: c.inherited.backdrop,
        disp: c.disp,
        overflow: c.overflow,
        overflow_cascade: c.overflow_cascade,
        smooth_scroll: c.inherited.smooth_scroll,
        hover: None,
        active: None,
        active_focus: None,
        active_focus_visible: None,
        focus: None,
        hover_focus: None,
        focus_visible: None,
        group: None,
        base: c.style,
        fit_block: c.fit_block,
        float: c.float,
        clip_polygon: c.clip_polygon,
        transition: c.transition,
        fixed: c.fixed,
        sticky: c.sticky,
        field_grows: false,
        resize: c.resize,
        native_appearance: c.native_appearance,
        app_region: c.app_region,
        z_index: c.z_index,
        fill: c.fill,
        stroke: c.stroke,
        hover_paints: None,
        vars: c.inherited.vars,
        container: false,
        content: c.content,
        counters: c.counters,
        presentation: c.presentation,
        animation: c.animation,
        image: c.image,
        list: c.list,
        table: c.table,
        text_shadow: c.text_shadow,
        border_sides: c.border_sides,
        mask_image: c.mask_image,
        bg_image: c.bg_image,
        bg_layers: c.bg_layers,
        bg_origin: c.bg_origin,
        bg_clip: c.bg_clip,
        order: c.order,
        placeholder: None,
        marker: None,
        selection: c.inherited.selection,
        backdrop_box: None,
        webkit_scrollbar: None,
    }
}

/// The id of an element's `::before`/`::after` box: host-only, never sent by JS (whose ids are
/// small), so it can't clash. Its text child is `pseudo_id(..) | PSEUDO_TEXT`.
pub fn pseudo_id(id: u64, kind: Pseudo) -> u64 {
    id | PSEUDO
        | if kind == Pseudo::After {
            PSEUDO_AFTER
        } else {
            0
        }
}

pub const PSEUDO: u64 = 1 << 62;

const PSEUDO_AFTER: u64 = 1 << 61;

pub const PSEUDO_TEXT: u64 = 1 << 60;

impl Walk<'_> {
    pub(super) fn apply_pseudo_styles(
        &self, pseudo: &[Vec<&Entry>; 9], dialog: bool, inherited: &mut Inherited, computed: &mut Computed,
    ) {
        let placeholder = &pseudo[Pseudo::Placeholder as usize];
        computed.placeholder = (!placeholder.is_empty()).then(|| {
            let c = self.memo_cascade(placeholder, &None, inherited);
            // The rule's own color when it sets one; otherwise the field's color, dimmed to
            // half opacity unless the rule sets an opacity of its own. A rule that sets a
            // color gets no extra dimming, so `color: red` draws at full strength.
            let set_color = c.style.text.as_ref().and_then(|t| t.color);
            let opacity = c.style.opacity.or_else(|| set_color.is_none().then_some(0.5));
            PlaceholderStyle { color: set_color.unwrap_or(c.inherited.color), opacity, text: c.style.text.clone() }
        });
        // `::marker` colors, sizes and can re-label the item's marker text. Only color,
        // font-size and a plain-string content carry over — the marker is drawn as text
        // inside the item, not as a box of its own.
        let marker_rules = &pseudo[Pseudo::Marker as usize];
        computed.marker = (!marker_rules.is_empty()).then(|| {
            let c = self.memo_cascade(marker_rules, &None, inherited);
            MarkerStyle { text: c.style.text.clone(), content: c.content.clone() }
        });
        let backdrop = &pseudo[Pseudo::Backdrop as usize];
        computed.backdrop_box = (dialog && !backdrop.is_empty())
            .then(|| Rc::new(generated(self.memo_cascade(backdrop, &None, inherited))));
        // `::selection` inherits into the subtree, as a browser's does: a rule on an ancestor
        // styles selected text below it. Its color defaults to this element's (the cascade's
        // inherited color when the rule sets none); its background keeps an ancestor rule's
        // when this rule sets none. shortcut: the two properties don't merge per-property —
        // a nested rule that sets only a background resets the text color to the element's.
        let selection = &pseudo[Pseudo::Selection as usize];
        if !selection.is_empty() {
            let c = self.memo_cascade(selection, &None, inherited);
            let bg = c
                .style
                .background
                .as_ref()
                .and_then(|f| f.color())
                .and_then(|b| b.solid_color())
                .or_else(|| inherited.selection.and_then(|s| s.1));
            inherited.selection = Some((Some(c.inherited.color), bg));
            computed.selection = inherited.selection;
        }
        // `::-webkit-scrollbar*` styles the element's own overlay bars; they don't inherit.
        // Only the bar thicknesses, the thumb's color and radius and the track's color are
        // read — the overlay has no buttons or pieces for the rest to style.
        let bar = &pseudo[Pseudo::Scrollbar as usize];
        let thumb = &pseudo[Pseudo::ScrollbarThumb as usize];
        let track = &pseudo[Pseudo::ScrollbarTrack as usize];
        if !bar.is_empty() || !thumb.is_empty() || !track.is_empty() {
            let px_length = |length: Option<gpui::Length>| match length {
                Some(gpui::Length::Definite(gpui::DefiniteLength::Absolute(gpui::AbsoluteLength::Pixels(px)))) => {
                    Some(f32::from(px))
                }
                _ => None,
            };
            let solid = |cascaded: &Cascaded| {
                cascaded
                    .style
                    .background
                    .as_ref()
                    .and_then(|f| f.color())
                    .and_then(|b| b.solid_color())
            };
            let radius = |cascaded: &Cascaded| {
                let r = &cascaded.style.corner_radii;
                [r.top_left, r.top_right, r.bottom_right, r.bottom_left]
                    .into_iter()
                    .flatten()
                    .filter_map(|l| match l {
                        gpui::AbsoluteLength::Pixels(px) => Some(f32::from(px)),
                        _ => None,
                    })
                    .reduce(f32::max)
            };
            let mut style = WebkitScrollbar {
                width: None,
                height: None,
                thumb: None,
                thumb_radius: None,
                track: None,
            };
            if !bar.is_empty() {
                let c = self.memo_cascade(bar, &None, inherited);
                // `display: none` is how pages hide the bars with the webkit pseudos;
                // a zero thickness paints nothing, as `width: 0` would.
                if c.disp == Disp::None {
                    style.width = Some(0.0);
                    style.height = Some(0.0);
                } else {
                    style.width = px_length(c.style.size.width);
                    style.height = px_length(c.style.size.height);
                }
            }
            if !thumb.is_empty() {
                let c = self.memo_cascade(thumb, &None, inherited);
                style.thumb = solid(&c);
                style.thumb_radius = radius(&c);
            }
            if !track.is_empty() {
                let c = self.memo_cascade(track, &None, inherited);
                style.track = solid(&c);
            }
            computed.webkit_scrollbar = Some(Rc::new(style));
        }
    }
}
