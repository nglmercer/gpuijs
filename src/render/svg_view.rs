use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AbsoluteLength, AnyElement, Context, DefiniteLength, Image, ImageFormat, ImageSource,
    InteractiveElement, IntoElement, Length, ObjectFit, ParentElement, RenderImage, StyleRefinement,
    Styled, StyledImage, Window, canvas, div, img, px,
};

use lightningcss::properties::overflow::OverflowKeyword;

use crate::css::cascade::{Computed, OverflowCascade, StateStyle};
use crate::css::props::{Disp, REM};
use crate::css::warn_once;
use crate::svg;

use super::Root;

/// An SVG's pixels (none if it can't be drawn) and the frame that last drew it.
pub(super) type RasterizedSvg = (Option<Arc<RenderImage>>, Cell<u64>);

pub(super) type Rasterize = Arc<dyn Fn(&Image) -> anyhow::Result<Arc<RenderImage>> + Send + Sync>;

/// Bigger SVGs than this (CSS px²) are redrawn off the UI thread when they change (see `svg`).
const SVG_SYNC_AREA: f32 = 128.0 * 128.0;

/// A layer of a big drawing with this little markup and no text draws in a ms or two: now.
const SVG_SYNC_MARKUP: usize = 8 * 1024;

/// An `<svg>` whose picture changes again within this long is animating.
const SVG_ANIMATING: Duration = Duration::from_millis(200);

/// How long a part of a big drawing that changed stays a layer of its own: long enough to outlast
/// pauses between hovers, since merging it back means redrawing its neighbours once more.
const SVG_HOT: Duration = Duration::from_secs(5);

/// An SVG's markup drawn to pixels, or none (warned about once) if it can't be.
fn rasterize_svg(rasterize: &Rasterize, markup: &str) -> Option<Arc<RenderImage>> {
    let image = Image::from_bytes(ImageFormat::Svg, markup.as_bytes().to_vec());
    let rendered = rasterize(&image);
    if let Err(e) = &rendered {
        warn_once(&format!("svg that cannot be drawn: {e}"));
    }
    rendered.ok()
}

/// The outline of a `w`×`h` box with corner radius `r`, about its center, as the renderer's
/// rotate · skew · scale transform and local translate `offset` place it.
fn box_outline(
    (w, h): (f32, f32),
    r: f32,
    deg: f32,
    (sx, sy): (f32, f32),
    (kxdeg, kydeg): (f32, f32),
    (ox, oy): (f32, f32),
) -> Vec<(f32, f32)> {
    const ARC_STEPS: usize = 6;
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let (hw, hh) = (w / 2.0 - r, h / 2.0 - r);
    // Corners clockwise from bottom-right (y points down), each an arc about its own center.
    let corners = [(hw, hh), (-hw, hh), (-hw, -hh), (hw, -hh)];
    let (sin, cos) = deg.to_radians().sin_cos();
    let (kx, ky) = (kxdeg.to_radians().tan(), kydeg.to_radians().tan());
    // rotate · skew · scale, as `css_transform` composes them in gpui.
    let a = [
        [(cos - sin * ky) * sx, (cos * kx - sin) * sy],
        [(sin + cos * ky) * sx, (sin * kx + cos) * sy],
    ];
    let mut out = Vec::with_capacity(4 * (ARC_STEPS + 1));
    for (i, (cx, cy)) in corners.into_iter().enumerate() {
        for step in 0..=ARC_STEPS {
            let angle = (i as f32 + step as f32 / ARC_STEPS as f32) * std::f32::consts::FRAC_PI_2;
            let (x, y) = (cx + r * angle.cos() + ox, cy + r * angle.sin() + oy);
            out.push((a[0][0] * x + a[0][1] * y, a[1][0] * x + a[1][1] * y));
        }
    }
    out
}

/// Whether the transform values leave every point in place (`rotate: 0`, `scale: 1`, no skew):
/// visually a no-op, so the plain render paths apply. (`fixed` positioning still treats them as
/// transforms, as CSS does — that check is `fixed_containing_block`'s, not this one.)
fn identity_transform(style: &StyleRefinement) -> bool {
    style.rotate.unwrap_or(0.0) == 0.0
        && style.scale.is_none_or(|s| s.x == 1.0 && s.y == 1.0)
        && style.skew.is_none_or(|s| s.x == 0.0 && s.y == 0.0)
}

impl Root {
    fn press_path(&self, target: Option<u64>) -> impl Iterator<Item = u64> + '_ {
        std::iter::successors(target, |id| self.tree.nodes.get(id)?.parent)
    }

    pub(super) fn svg_press_changes_overflow(&self, target: Option<u64>) -> bool {
        self.press_path(target).any(|id| self.styles.get(&id).is_some_and(|c| {
            let differs = |pressed: Option<&StateStyle>, idle: Option<&StateStyle>| {
                let overflow = idle.map_or(c.overflow_cascade, |style| style.overflow);
                pressed.is_some_and(|pressed| pressed.overflow != overflow)
            };
            let hovered_focus = c.hover_focus.as_deref().or(c.focus.as_deref()).or(c.hover.as_deref());
            differs(c.active.as_deref(), c.hover.as_deref())
                || differs(c.active_focus.as_deref(), hovered_focus)
                || differs(c.active_focus_visible.as_deref(), c.focus_visible.as_deref().or(hovered_focus))
        }))
    }

    pub(super) fn focused_press_style<'a>(&self, id: u64, c: &'a Computed) -> Option<&'a StateStyle> {
        if let Some(pressed) = c.active_focus_visible.as_deref()
            && self.has_visible_focus(id)
        {
            return Some(pressed);
        }
        let pressed = c.active_focus.as_deref()?;
        (self.states.get(&id).is_some_and(|s| s.focused) || self.focus_inside(id)).then_some(pressed)
    }

    fn svg_overflow_cascade(&self, id: u64, c: &Computed) -> OverflowCascade {
        if let Some(pressed) = self.focused_press_style(id, c).or(c.active.as_deref())
            && self.press_path(self.reported.down_target.get()).any(|pressed_id| pressed_id == id)
        {
            return pressed.overflow;
        }
        self.target_state(id, c).map_or(c.overflow_cascade, |state| state.overflow)
    }

    // Interaction states are selected at render time. Resolve explicit inheritance
    // against the parent's selected state instead of the parent's base cascade.
    fn svg_overflow(&self, id: u64, cascade: OverflowCascade) -> [OverflowKeyword; 2] {
        let initial = [OverflowKeyword::Visible; 2];
        let parent = if cascade.inherit.iter().any(|inherit| *inherit) {
            self.tree.get(id).parent
                .and_then(|parent| Some((parent, self.styles.get(&parent)?)))
                .map_or(initial, |(parent, style)| {
                    let active = self.svg_overflow_cascade(parent, style);
                    self.svg_overflow(parent, active)
                })
        } else {
            initial
        };
        cascade.resolve(parent)
    }

    /// The expanded viewport for this inner SVG markup, parsed once until the markup, logical
    /// size or device scale changes.
    fn overflow_viewport(
        &self,
        id: u64,
        inner: &str,
        css_size: (f32, f32),
        scale: f32,
    ) -> Option<svg::OverflowViewport> {
        let key = (inner.to_owned(), css_size, scale);
        if let Some((old, viewport)) = self.svg_overflow.borrow().get(&id)
            && *old == key
        {
            return viewport.clone();
        }
        let viewport = svg::expand_overflow(inner, css_size, scale);
        self.svg_overflow
            .borrow_mut()
            .insert(id, (key, viewport.clone()));
        viewport
    }

    /// An inline `<svg>`, rasterized at the window's scale so it stays sharp.
    pub(super) fn svg(&self, id: u64, c: &Computed) -> AnyElement {
        let px_of = |l: Option<Length>| match l {
            Some(Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Pixels(p)))) => {
                Some(f32::from(p))
            }
            _ => None,
        };
        // A browser's default replaced-element size when nothing else says.
        let (iw, ih) = svg::intrinsic_size(&self.tree, id).unwrap_or((300.0, 150.0));
        let (w, h) = (
            px_of(c.base.size.width).unwrap_or(iw),
            px_of(c.base.size.height).unwrap_or(ih),
        );
        let k = self.scale.get();
        // SVG text inherits the page font, as in a browser; resvg would otherwise fall back to a serif.
        let font = std::iter::successors(Some(id), |&n| self.tree.get(n).parent)
            .find_map(|n| self.styles.get(&n)?.base.text.as_ref()?.font_family.clone());
        let paints_of = |n: u64| {
            let c = self.styles.get(&n)?;
            let (fill, stroke) = match &c.hover_paints {
                Some(paints) if self.svg_hover.contains(&n) => paints.clone(),
                _ => (c.fill.clone(), c.stroke.clone()),
            };
            Some(svg::Paints {
                color: c.color,
                fill,
                stroke,
                vars: c.vars.clone(),
                // As shown: a transition may be animating it (an attribute's included, see the cascade).
                opacity: self.shown(n, c).opacity,
                presentation: {
                    // The element's own font size and weight from CSS reach SVG text through
                    // attributes too (MUI X's pie labels are styled so).
                    let mut p = c.presentation.clone();
                    if let Some(t) = &c.base.text {
                        if let Some(AbsoluteLength::Pixels(size)) = t.font_size {
                            p.push(("font-size", format!("{}px", f32::from(size))));
                        }
                        if let Some(weight) = t.font_weight {
                            p.push(("font-weight", weight.0.to_string()));
                        }
                    }
                    p
                },
                hidden: c.disp == Disp::None || c.base.visibility == Some(gpui::Visibility::Hidden),
            })
        };
        // The GPUI box composites the SVG through its CSS transform. The raster can be reused
        // across transform changes, and input and measured geometry follow the same transform.
        let style = self.shown(id, c);
        let sizes = ((w * k, h * k), (w, h));
        let font = font.as_ref().map(|f| f.as_ref());
        // `overflow: visible` SVG content can escape the element's layout box. Expand the raster
        // viewport around the drawing bounds then; hit testing and layout still use the DOM box.
        // An outer SVG's UA overflow is hidden; expanding every drawing whose geometry exceeds
        // its viewport would invert that. Only an explicit overflow declaration (or presentation
        // attribute) opting back into visible overflow gets the expanded raster viewport.
        let overflow_cascade = self.svg_overflow_cascade(id, c);
        let overflow_declared = overflow_cascade.declared
            || (!overflow_cascade.reverted
                && self.tree.get(id).props.attrs.get("overflow")
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("visible")));
        let overflow = (overflow_declared
            && self.svg_overflow(id, overflow_cascade) == [OverflowKeyword::Visible; 2])
        .then(|| {
            let inner = svg::overflow_inner_markup(&self.tree, id, &paints_of, (w, h), font);
            // Text bounds need system fonts, as rasterization does. While those load, this frame
            // takes the ordinary markup path below, which holds the box blank; the redraw after
            // loading measures and expands it.
            if inner.contains("<text") && !self.svg_fonts_ready {
                return None;
            }
            self.overflow_viewport(id, &inner, (w, h), k)
        })
        .flatten();
        // A big plain drawing is drawn in layers, so what changes is redrawn without the rest.
        // Overflow expansion is one layer: each part can extend over a different outside region.
        let layers = match &overflow {
            Some(viewport) => vec![viewport.markup.clone()],
            None => match (w * h > SVG_SYNC_AREA)
                .then(|| svg::parts(&self.tree, id, &paints_of, sizes, font))
                .flatten()
            {
                Some(parts) => self.svg_layers(&parts),
                None => vec![svg::markup(&self.tree, id, &paints_of, sizes, font)],
            },
        };
        // A layer covering wires or one series of a chart is otherwise a full-viewport texture
        // no matter how little it paints: cropped layers rasterize and retain only their content
        // bounds. Compositing reads the crop back out of the markup (`svg::layer_crop`), so the
        // rest of the pipeline — change detection, the raster cache, the async jobs — is
        // untouched.
        let layers: Vec<String> = match overflow {
            Some(_) => layers,
            None => layers
                .into_iter()
                .map(|m| svg::crop_layer_markup(&m, (w, h), k).unwrap_or(m))
                .collect(),
        };
        // Nothing to draw (a chart before it's measured, a hidden root): the box keeps its place,
        // events and size reports.
        let empty = || {
            let mut b = self.boxed(id, c);
            b.style().size.width.get_or_insert(px(w).into());
            b.style().size.height.get_or_insert(px(h).into());
            b.into_any_element()
        };
        if w * k < 1.0 || h * k < 1.0 || layers.iter().all(String::is_empty) {
            return empty();
        }
        if !self.svg_fonts_ready && layers.iter().any(|m| m.contains("<text")) {
            // Holds the space until the font database is loaded; then the window redraws.
            return div().w(px(w)).h(px(h)).into_any_element();
        }
        let frame = self.frame.get();
        let mut svgs = self.svgs.borrow_mut();
        let mut shown = self.svg_shown.borrow_mut();
        // A big one that changed (a chart animating, a map) keeps its last picture while the new
        // layers are drawn off the UI thread, which takes tens of ms; a new or small one (an icon)
        // or a layer with little in it (a hover highlight) is drawn now, so nothing pops in or lags.
        // One changing every frame (an animation) is always drawn off the UI thread: drawn here,
        // its layers took a frame's time several times over.
        let changed = shown.get(&id).is_some_and(|old| *old != layers);
        let animating = changed && {
            let mut at = self.svg_changed.borrow_mut();
            let now = Instant::now();
            let recent = at.get(&id).is_some_and(|t| now - *t < SVG_ANIMATING);
            at.insert(id, now);
            recent
        };
        let quick = |m: &str| {
            w * h <= SVG_SYNC_AREA || (!animating && m.len() < SVG_SYNC_MARKUP && !m.contains("<text"))
        };
        let slow: Vec<String> = layers
            .iter()
            .filter(|m| !svgs.contains_key(*m) && !quick(m))
            .cloned()
            .collect();
        let previous = shown
            .get(&id)
            .filter(|old| !slow.is_empty() && old.iter().all(|m| svgs.contains_key(m)));
        // Layers it will show soon are kept too.
        for m in &layers {
            if let Some(entry) = svgs.get(m) {
                entry.1.set(frame);
            }
        }
        let showing = match previous {
            Some(previous) => {
                self.svg_jobs.borrow_mut().push((id, slow, layers.clone()));
                previous.clone()
            }
            None => {
                if shown.get(&id) != Some(&layers) {
                    shown.insert(id, layers.clone());
                }
                layers
            }
        };
        let images: Vec<(Arc<RenderImage>, String)> = showing
            .into_iter()
            .filter_map(|m| {
                let entry = svgs
                    .entry(m.clone())
                    .or_insert_with_key(|m| (rasterize_svg(&self.rasterize, m), Cell::new(frame)));
                entry.1.set(frame);
                entry.0.clone().map(|image| (image, m))
            })
            .collect();
        drop((svgs, shown));
        let Some((image, first_markup)) = images.first().cloned() else {
            return empty();
        };
        // Percentage-sized SVGs are laid out larger or smaller than the intrinsic size the
        // raster markup was measured at. Fractions scale a positioned layer with the wrapper
        // just as the plain image path does, instead of freezing it at intrinsic px.
        let fraction = |value: f32, of: f32| DefiniteLength::Fraction(value / of);
        if let Some(viewport) = overflow {
            let props = &self.tree.get(id).props;
            let mut wrapper = match props.measure || !props.events.is_empty() {
                true => self.boxed(id, c),
                false => {
                    let mut plain = div().id(("svg", id));
                    if !c.no_pointer {
                        plain = plain.hitbox_tag(id);
                    }
                    *plain.style() = style.clone();
                    plain
                }
            };
            wrapper.style().size.width.get_or_insert(px(w).into());
            wrapper.style().size.height.get_or_insert(px(h).into());
            // The expanded raster and its wrapper must agree even when the unpressed style clips.
            wrapper.style().overflow.x = Some(gpui::Overflow::Visible);
            wrapper.style().overflow.y = Some(gpui::Overflow::Visible);
            let overflowed = div()
                .absolute()
                .left(fraction(viewport.offset.0, w))
                .top(fraction(viewport.offset.1, h))
                .w(fraction(viewport.size.0, w))
                .h(fraction(viewport.size.1, h))
                .child(img(ImageSource::Render(image)).object_fit(ObjectFit::Fill).size_full());
            return wrapper.child(overflowed).into_any_element();
        }
        // One cropped layer still needs the positioning wrapper, or it would paint stretched
        // over the whole box.
        let single_cropped = images.len() == 1 && svg::layer_crop(&first_markup, (w, h)).is_some();
        if images.len() > 1 || single_cropped {
            // Stacked in drawing order, cropped ones at their content's offset.
            let props = &self.tree.get(id).props;
            let mut wrapper = match props.measure || !props.events.is_empty() {
                true => self.boxed(id, c),
                false => {
                    let mut plain = div().id(("svg", id));
                    if !c.no_pointer {
                        plain = plain.hitbox_tag(id);
                    }
                    *plain.style() = style;
                    plain
                }
            };
            wrapper.style().size.width.get_or_insert(px(w).into());
            wrapper.style().size.height.get_or_insert(px(h).into());
            let layers = images.into_iter().map(|(image, markup)| {
                match svg::layer_crop(&markup, (w, h)) {
                    Some((x, y, cw, ch)) => img(ImageSource::Render(image))
                        .absolute()
                        .left(fraction(x, w))
                        .top(fraction(y, h))
                        .w(fraction(cw, w))
                        .h(fraction(ch, h)),
                    None => img(ImageSource::Render(image)).absolute().top_0().left_0().size_full(),
                }
            });
            return wrapper.children(layers).into_any_element();
        }
        let mut el = img(ImageSource::Render(image));
        let props = &self.tree.get(id).props;
        if props.measure || !props.events.is_empty() {
            // JS hit-tests inside the drawing (a chart's bars, a map's regions) and measures it:
            // the box carries the events and the rect reports, the image fills it.
            let mut wrapper = self.boxed(id, c);
            wrapper.style().size.width.get_or_insert(px(w).into());
            wrapper.style().size.height.get_or_insert(px(h).into());
            return wrapper.child(el.size_full()).into_any_element();
        }
        if !c.no_pointer {
            el = el.hitbox_tag(id);
        }
        *el.style() = style;
        el.style().size.width.get_or_insert(px(w).into());
        el.style().size.height.get_or_insert(px(h).into());
        el.into_any_element()
    }

    /// A big drawing's layers: runs of its top-level parts alike in whether they changed lately,
    /// so what keeps changing (a chart's hover highlight, an animating series) is redrawn apart
    /// from what doesn't (axes and their labels).
    fn svg_layers(&self, parts: &svg::Parts) -> Vec<String> {
        use std::hash::{Hash, Hasher};
        let now = Instant::now();
        let mut seen = self.svg_parts.borrow_mut();
        let hot: Vec<bool> = parts
            .children
            .iter()
            .map(|(child, markup, _)| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                markup.hash(&mut h);
                let hash = h.finish();
                let (last, changed) = seen.entry(*child).or_insert((hash, None));
                if *last != hash {
                    (*last, *changed) = (hash, Some(now));
                }
                changed.is_some_and(|t| now - t < SVG_HOT)
            })
            .collect();
        let mut layers = Vec::new();
        let mut start = 0;
        for i in 1..=hot.len() {
            if i == hot.len() || hot[i] != hot[start] {
                layers.push(parts.layer(start..i));
                start = i;
            }
        }
        if layers.is_empty() {
            layers.push(parts.layer(0..0));
        }
        layers
    }

    /// gpui can't rotate or scale a box. A plain one (no content or border, a solid background:
    /// sonner's spinner bars) is painted as a transformed path instead, taking `style`'s background.
    pub(super) fn transformed_fill(&self, id: u64, style: &mut StyleRefinement) -> Option<AnyElement> {
        if identity_transform(style) {
            return None;
        }
        // The canvas below paints the box already turned, in device space: a `clip-path`
        // or `mask-image` would then cut that turned box in layout space. Leave those to
        // the group composite, which turns the clipped group as one.
        if style.clip_path.is_some() || style.mask_gradient.is_some() {
            return None;
        }
        let border = &style.border_widths;
        // Clockwise from the bottom, as `box_outline` lists the corners.
        let widths = [border.bottom, border.left, border.top, border.right]
            .map(|w| w.map_or(0.0, |w| f32::from(w.to_pixels(px(REM)))));
        let radius = style
            .corner_radii
            .top_left
            .map_or(0.0, |r| f32::from(r.to_pixels(px(REM))));
        // shortcut: bordered boxes only when square-cornered (ApexCharts' tooltip arrow).
        let bordered = widths.iter().any(|&w| w > 0.0);
        if !self.tree.get(id).children.is_empty() || (bordered && radius > 0.0) {
            return None;
        }
        let Some(gpui::Fill::Color(background)) = &style.background else {
            return None;
        };
        let color = background.solid_color()?;
        style.background = None;
        let border_color = style.border_color.unwrap_or(color);
        // The canvas draws the borders turned along with the box.
        style.border_widths = Default::default();
        // The canvas draws the transform; the box itself must not scale its new child again.
        let rotate = style.rotate.take().unwrap_or(0.0);
        let scale = style.scale.take().map_or((1.0, 1.0), |s| (s.x, s.y));
        let skew = style.skew.take().map_or((0.0, 0.0), |s| (s.x, s.y));
        let after = style.translate_after.take();
        let paint = canvas(
            |_, _, _, _| {},
            move |bounds, (), window, _| {
                let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let along =
                    |l: DefiniteLength, of: f32| f32::from(l.to_pixels(px(of).into(), px(REM)));
                let offset = after.map_or((0.0, 0.0), |a| (along(a.x, size.0), along(a.y, size.1)));
                let center = bounds.center();
                let points: Vec<_> = box_outline(size, radius, rotate, scale, skew, offset)
                    .into_iter()
                    .map(|(x, y)| gpui::point(center.x + px(x), center.y + px(y)))
                    .collect();
                let mut path = gpui::PathBuilder::fill();
                path.add_polygon(&points, true);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
                // Square corners: each corner is one run of identical points, sides between them.
                let corner = |i: usize| points[(i % 4) * points.len() / 4];
                for (side, &w) in widths.iter().enumerate().filter(|(_, w)| **w > 0.0) {
                    let mut edge = gpui::PathBuilder::stroke(px(w));
                    edge.move_to(corner(side));
                    edge.line_to(corner(side + 1));
                    if let Ok(edge) = edge.build() {
                        window.paint_path(edge, border_color);
                    }
                }
            },
        );
        Some(paint.absolute().size_full().into_any_element())
    }

    pub(super) fn update_svg_images(&self, window: &mut Window, cx: &mut Context<Self>) {
        // Images this frame didn't draw (an animation's past frames) give back their GPU memory.
        let frame = self.frame.get();
        self.svgs.borrow_mut().retain(|_, (image, drawn)| {
            let keep = drawn.get() == frame;
            if let (false, Some(image)) = (keep, image) {
                let _ = window.drop_image(image.clone());
            }
            keep
        });
        // Changed SVGs drawn off the UI thread, one at a time each: when its layers are ready it
        // shows them, and the next frame starts on that SVG's newest markup if it moved on meanwhile.
        for (id, layers, all) in self.svg_jobs.take() {
            if !self.svg_drawing.borrow_mut().insert(id) {
                continue;
            }
            let rasterize = self.rasterize.clone();
            let drawing = cx.background_executor().spawn(async move {
                let images: Vec<_> = layers.iter().map(|m| rasterize_svg(&rasterize, m)).collect();
                layers.into_iter().zip(images).collect::<Vec<_>>()
            });
            cx.spawn(async move |this, cx| {
                let drawn = drawing.await;
                let _ = this.update(cx, |root, cx| {
                    root.svg_drawing.borrow_mut().remove(&id);
                    let mut svgs = root.svgs.borrow_mut();
                    for (markup, image) in drawn {
                        svgs.insert(markup, (image, Cell::new(root.frame.get())));
                    }
                    // The newest picture drawn shows until the next is, even if the svg moved on
                    // meanwhile (an animation's next frame), rather than the one before it.
                    // (Not for an svg freed meanwhile, which `svg_shown` dropped.)
                    let mut shown = root.svg_shown.borrow_mut();
                    if shown.contains_key(&id) && all.iter().all(|m| svgs.contains_key(m)) {
                        shown.insert(id, all);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extent(points: &[(f32, f32)]) -> (f32, f32, f32, f32) {
        let xs = points.iter().map(|p| p.0);
        let ys = points.iter().map(|p| p.1);
        (
            xs.clone().fold(f32::MAX, f32::min),
            xs.fold(f32::MIN, f32::max),
            ys.clone().fold(f32::MAX, f32::min),
            ys.fold(f32::MIN, f32::max),
        )
    }

    #[test]
    fn box_outline_rotates_after_translating() {
        let near = |a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)| {
            [(a.0, b.0), (a.1, b.1), (a.2, b.2), (a.3, b.3)]
                .iter()
                .all(|(x, y)| (x - y).abs() < 1e-3)
        };
        let plain = box_outline((4.0, 2.0), 1.0, 0.0, (1.0, 1.0), (0.0, 0.0), (0.0, 0.0));
        assert!(near(extent(&plain), (-2.0, 2.0, -1.0, 1.0)));
        // `rotate(90deg) translate(4px)`: the box ends up below its center, turned upright.
        let turned = box_outline((4.0, 2.0), 0.0, 90.0, (1.0, 1.0), (0.0, 0.0), (4.0, 0.0));
        assert!(near(extent(&turned), (-1.0, 1.0, 2.0, 6.0)));
        // skewX(45deg) shifts each horizontal side by its y coordinate.
        let skewed = box_outline((4.0, 2.0), 0.0, 0.0, (1.0, 1.0), (45.0, 0.0), (0.0, 0.0));
        assert!(near(extent(&skewed), (-3.0, 3.0, -1.0, 1.0)));
    }
}
