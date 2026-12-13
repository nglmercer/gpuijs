use std::collections::HashMap;
use std::rc::Rc;

use gpui::AlignItems;
use lightningcss::declaration::DeclarationBlock;
use lightningcss::properties::{Property, PropertyId};
use lightningcss::properties::overflow::OverflowKeyword;

use crate::css::props::{Builder, Ctx, Disp, ScrollBehavior};
use crate::css::{Entry, value_text};
use crate::transition::Look;

use super::declarations::resolve;
use super::variables::custom_value;
use super::{CascadeKey, Cascaded, Inherited, ParentLayout, Walk, over, substitute};

impl Walk<'_> {
    pub(super) fn cascade(
        &self,
        matched: &[&Entry],
        inline: &DeclarationBlock<'static>,
        parent: &Inherited,
    ) -> Cascaded {
        // Sorted ascending, later wins: normal < inline < !important (earlier layers win) < inline !important.
        let mut decls: Vec<(CascadeKey, &Property<'static>)> = Vec::new();
        for e in matched {
            let r = &self.sheet.rules[e.rule];
            decls.extend(
                r.decls
                    .iter()
                    .map(|d| ((0, r.layer, e.specificity, r.order), d)),
            );
            decls.extend(
                r.important
                    .iter()
                    .map(|d| ((2, u32::MAX - r.layer, e.specificity, r.order), d)),
            );
        }
        decls.extend(inline.declarations.iter().map(|d| ((1, 0, 0, 0), d)));
        decls.extend(
            inline
                .important_declarations
                .iter()
                .map(|d| ((3, 0, 0, 0), d)),
        );
        decls.sort_by_key(|(k, _)| *k);

        // Custom properties first: every other value may reference them. Unlike ordinary
        // inherited properties, a custom property's *computed* value is what inherits: `var()`s
        // in it are resolved on the element where it is declared, not again on each descendant.
        // Desktop's menu relies on that: at `:root` `--app-menu-pane-background-color` resolves
        // through `--toolbar-button-active-background-color` to the root `--background-color`, and
        // `.menu-pane` can then reuse that frozen value while overriding `--background-color`.
        let mut vars = parent.vars.clone();
        let mut raw: HashMap<String, (String, bool)> = HashMap::new();
        for (_, d) in &decls {
            let Property::Custom(c) = d else { continue };
            let name = c.name.as_ref();
            if !name.starts_with("--") {
                continue; // An unknown property, not a variable.
            }
            let value = value_text(d);
            let non_inherited = self.sheet.registered.get(name).is_some_and(|r| !r.inherits);
            match value.trim() {
                // `initial` is the guaranteed-invalid value: `var()` falls back to its fallback or @property initial.
                "initial" => {
                    raw.remove(name);
                    Rc::make_mut(&mut vars).remove(name);
                }
                // For an inherited custom property these keywords select the parent's already
                // computed value (with no author custom property below `revert`); for a
                // non-inherited one there was no inherited value anyway.
                "inherit" | "unset" | "revert" => {
                    raw.remove(name);
                }
                _ => {
                    raw.insert(name.to_owned(), (value, non_inherited));
                }
            }
        }
        let mut local = HashMap::new();
        let names: Vec<String> = raw.keys().cloned().collect();
        for name in names {
            let Some(value) = custom_value(&name, &raw, &vars, &self.sheet.registered, 0) else {
                // A missing reference or cycle makes the property invalid at computed-value time.
                // It must not fall through to the parent's value: descendants see that invalid
                // value too, so fallbacks in their `var()` uses apply. (Representing it as absent
                // is a shortcut; exact guaranteed-invalid serialization only matters to CSSOM.)
                if raw[&name].1 {
                    local.remove(&name);
                } else {
                    Rc::make_mut(&mut vars).remove(&name);
                }
                continue;
            };
            if raw[&name].1 {
                local.insert(name, value);
            } else {
                Rc::make_mut(&mut vars).insert(name, value);
            }
        }
        let lookup = |name: &str| {
            local
                .get(name)
                .or_else(|| vars.get(name))
                .map(String::as_str)
                .or_else(|| self.sheet.registered.get(name)?.initial.as_deref())
        };

        // SVG needs the author/UA boundary: an explicit `visible` overrides the SVG viewport's
        // UA clipping, while `revert` rolls the property back to it. Other CSS-wide keywords are
        // author declarations (`initial` and `unset` are visible for non-inherited overflow), so
        // only a rollback clears these axis flags in cascade order.
        let mut overflow_axes = [false, false];
        let mut overflow_inherit = [false, false];
        for (_, d) in &decls {
            let axes = match d {
                Property::All(_) | Property::Overflow(_) => Some([true, true]),
                Property::OverflowX(_) => Some([true, false]),
                Property::OverflowY(_) => Some([false, true]),
                Property::Unparsed(unparsed) => match unparsed.property_id {
                    PropertyId::All | PropertyId::Overflow => Some([true, true]),
                    PropertyId::OverflowX => Some([true, false]),
                    PropertyId::OverflowY => Some([false, true]),
                    _ => None,
                },
                _ => None,
            };
            let Some(axes) = axes else { continue };
            let value = substitute(&value_text(d), &lookup, 0);
            let rollback = value
                .as_deref()
                .is_some_and(|text| text.trim().eq_ignore_ascii_case("revert"));
            let inherit = !rollback
                && value
                    .as_deref()
                    .is_some_and(|text| text.trim().eq_ignore_ascii_case("inherit"));
            for axis in 0..2 {
                if axes[axis] {
                    overflow_axes[axis] = !rollback;
                    overflow_inherit[axis] = inherit;
                }
            }
        }
        let overflow_declared = overflow_axes.iter().all(|declared| *declared);

        let resolved = resolve(decls.iter().map(|(_, d)| *d), &lookup, parent.backdrop);

        let ctx = Ctx {
            case: parent.case,
            ws: parent.ws,
            no_pointer: parent.no_pointer,
            font_px: parent.font_px,
            zoom: parent.zoom,
            ch: parent.ch,
            parent_font_px: parent.font_px,
            color: parent.color,
            parent_color: parent.color,
            accent: parent.accent,
            caret_color: parent.caret_color,
            scrollbar_width: parent.scrollbar_width,
            scrollbar_color: parent.scrollbar_color,
            rtl: parent.rtl,
            vw: self.env.width,
            vh: self.env.height,
            media_dark: self.env.dark,
            color_scheme: parent.color_scheme,
            dark: parent.color_scheme.used_dark(self.env.dark),
            backdrop: parent.backdrop,
        };
        let mut b = Builder::new(ctx, self.fonts);
        b.parent_areas = parent.grid_areas.clone();
        b.parent_column_lines = parent.grid_column_lines.clone();
        b.parent_row_lines = parent.grid_row_lines.clone();
        // The winning `color-scheme` (the last in cascade order) before anything else,
        // wherever it was declared: this element's `light-dark()`s and system colors
        // resolve against its used scheme. Losing declarations must not be applied
        // at all — re-applying one in the early pass below would resolve an earlier
        // `color` against the losing scheme — so exclude `color-scheme` there too.
        if let Some(p) = resolved
            .iter()
            .rev()
            .find(|p| matches!(p, Property::ColorScheme(_)))
        {
            b.apply_early(p);
        }
        let rest: Vec<&Property> = resolved
            .iter()
            .filter(|p| !matches!(p, Property::ColorScheme(_)) && !b.apply_early(p))
            .collect();
        for p in rest {
            b.apply(p);
        }
        let ctx = b.ctx;
        let field_grows = b.field_grows;
        let native_appearance = b.native_appearance;
        let transition = b.transition();
        let animation = b.animation();
        // Before the tuple below reads `gradient_mid`: finalizing the layers can refresh it
        // (a `background-color` written after `background-image` still composites under it).
        let bg_layers = b.bg_layers().into();
        let (bg_origin, bg_clip) = (b.bg_origin, b.bg_clip);
        let (bg, gradient_mid, fit, float, clip_polygon, fixed, sticky, app_region, resize) = (
            b.bg,
            b.gradient_mid,
            b.fit_width,
            b.float,
            b.clip_polygon.clone(),
            b.fixed,
            b.sticky,
            b.app_region,
            b.resize,
        );
        let container = b.contain_inline.then(|| b.container_names.clone());
        let (z_index, fill, stroke) = (b.z_index, b.fill.take(), b.stroke.take());
        let content = b.content.clone();
        let counters = b.counters.take().map(Rc::new);
        let presentation = std::mem::take(&mut b.presentation);
        let grid_areas = b.grid_areas.take();
        let (grid_column_lines, grid_row_lines) = (b.grid_column_lines.take(), b.grid_row_lines.take());
        let (image, order, list, table, text_shadow) = (b.image, b.order, b.list.clone(), b.table, b.text_shadow);
        let border_sides = b.border_sides();
        let mask_image = b
            .mask_url
            .take()
            .map(|url| (url, b.bg.unwrap_or(b.ctx.color)));
        let bg_image = b.bg_url.take().map(|url| {
            let mut place = b.bg_place;
            // The url image is the last background layer; its repeat cycles its own list.
            // `background-repeat` defaults to tiling on both axes.
            if let Some(r) = b.bg_repeats.last() {
                place.repeat = *r;
            }
            (url, place)
        });
        let mut overflow = b.computed_overflow();
        if overflow_inherit.iter().any(|inherit| *inherit) {
            for axis in 0..2 {
                if overflow_inherit[axis] {
                    overflow[axis] = parent.overflow[axis];
                }
            }
            // Copying only one axis can change how `visible` on the other computes.
            let [x, y] = overflow;
            let compute = |axis, other| match (axis, other) {
                (_, OverflowKeyword::Visible | OverflowKeyword::Clip) => axis,
                (OverflowKeyword::Visible, _) => OverflowKeyword::Auto,
                (OverflowKeyword::Clip, _) => OverflowKeyword::Hidden,
                _ => axis,
            };
            overflow = [compute(x, y), compute(y, x)];
        }
        let smooth_scroll = match b.scroll_behavior {
            ScrollBehavior::Auto => false,
            ScrollBehavior::Smooth => true,
            ScrollBehavior::Inherit => parent.smooth_scroll,
        };
        let (mut style, mut disp) = b.finish();
        // gpui has no float layout yet. Treating a floated block as inline-level is the
        // closest useful approximation for the common float-as-columns pattern: consecutive
        // floated boxes share wrapping line boxes instead of stacking vertically.
        if float.is_some() && matches!(disp, Disp::Block | Disp::Inline) {
            disp = Disp::InlineBlock;
        }
        if mask_image.is_some() {
            // These masks exist to color an empty icon box; painting its background color
            // as a solid rectangle would hide the icon shape the mask provides.
            style.background = None;
        }
        // Keyframes resolve against this element: its variables (tw-animate-css's
        // `--tw-enter-opacity`...) and its font size and color.
        let animation = animation.and_then(|mut a| {
            let frames = self.sheet.keyframes.get(&a.name)?;
            a.frames = frames
                .iter()
                .map(|(offset, block)| {
                    let props = resolve(block.declarations.iter(), &lookup, parent.backdrop);
                    let mut kb = Builder::new(ctx, self.fonts);
                    kb.keyframe = true;
                    // As in the base cascade: only the winning `color-scheme`, first.
                    if let Some(p) = props
                        .iter()
                        .rev()
                        .find(|p| matches!(p, Property::ColorScheme(_)))
                    {
                        kb.apply_early(p);
                    }
                    let rest: Vec<&Property> = props
                        .iter()
                        .filter(|p| !matches!(p, Property::ColorScheme(_)) && !kb.apply_early(p))
                        .collect();
                    for p in rest {
                        kb.apply(p);
                    }
                    (*offset, Look::of(&kb.finish().0))
                })
                .collect();
            Some(a)
        });
        let mut fit_block = false;
        if fit {
            match parent.layout {
                ParentLayout::FlexColumn { stretch: true } if style.align_self.is_none() => {
                    style.align_self = Some(AlignItems::Start)
                }
                ParentLayout::Grid { stretch: true } if style.justify_self.is_none() => {
                    style.justify_self = Some(AlignItems::Start)
                }
                ParentLayout::Flow => fit_block = !disp.is_inline_level(),
                _ => {}
            }
        }
        let backdrop = gradient_mid
            .or(bg)
            .map_or(parent.backdrop, |c| over(c, parent.backdrop));
        // gpui paints a box-shadow under the whole box, so a see-through box would show it inside.
        // Filling it with what is behind it looks the same and keeps the shadow outside, as in CSS.
        let see_through =
            style.background.is_none() || (gradient_mid.is_none() && bg.is_some_and(|c| c.a < 1.0));
        if see_through && style.box_shadow.as_ref().is_some_and(|s| !s.is_empty()) {
            style.background = Some(backdrop.into());
        }
        Cascaded {
            overflow,
            overflow_declared,
            fixed,
            sticky,
            field_grows,
            resize,
            native_appearance,
            app_region,
            z_index,
            fill,
            stroke,
            animation,
            style,
            disp,
            inherited: Inherited {
                vars,
                // Set per node after the (shared) cascade: it names the node itself.
                containers: Rc::default(),
                color: ctx.color,
                accent: ctx.accent,
                caret_color: ctx.caret_color,
                scrollbar_width: ctx.scrollbar_width,
                scrollbar_color: ctx.scrollbar_color,
                smooth_scroll,
                overflow,
                color_scheme: ctx.color_scheme,
                selection: parent.selection,
                rtl: ctx.rtl,
                case: ctx.case,
                ws: ctx.ws,
                no_pointer: ctx.no_pointer,
                font_px: ctx.font_px,
                zoom: ctx.zoom,
                ch: ctx.ch,
                backdrop,
                layout: parent.layout,
                grid_areas,
                grid_column_lines,
                grid_row_lines,
            },
            fit_block,
            float,
            clip_polygon,
            transition,
            container,
            content,
            counters,
            presentation,
            image,
            list,
            table,
            text_shadow,
            border_sides,
            mask_image,
            bg_image,
            bg_layers,
            bg_origin,
            bg_clip,
            order,
            dark: ctx.dark,
        }
    }
}
