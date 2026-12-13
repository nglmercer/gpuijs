use super::*;

#[test]
fn paint_only_differences_lay_out_the_same() {
    use crate::css::cascade::same_layout;
    let css = ".a { color: red; background: blue; opacity: .5; box-shadow: 0 0 2px black; padding: 4px }
        .b { color: green; background: white; border-radius: 4px; padding: 4px }
        .c { color: red; padding: 5px } .d { color: red; padding: 4px; font-weight: 700 }";
    let (a, b) = (inner(css, "a"), inner(css, "b"));
    assert!(same_layout(&a, &b));
    assert!(!same_layout(&a, &inner(css, "c")));
    assert!(!same_layout(&a, &inner(css, "d")));
}

#[test]
fn accent_color_inherits_and_resolves_current_color() {
    let css = ".outer { accent-color: #f00 } .c { color: #00f; accent-color: currentColor }";
    let s = styles(css, "outer", "c", None, WIDE);
    assert_eq!(s[&2].accent, rgb(1.0, 0.0, 0.0));
    assert_eq!(s[&3].accent, rgb(0.0, 0.0, 1.0));
}

#[test]
fn caret_color_inherits_and_resolves_current_color() {
    let css = ".outer { caret-color: #f00 } .c { color: #00f; caret-color: currentColor }";
    let s = styles(css, "outer", "c", None, WIDE);
    assert_eq!(s[&2].caret_color, rgb(1.0, 0.0, 0.0));
    assert_eq!(s[&3].caret_color, rgb(0.0, 0.0, 1.0));
    assert_eq!(inner(".c { caret-color: auto }", "c").caret_color, None);
    assert_eq!(inner(".c { caret: red }", "c").caret_color, rgb(1.0, 0.0, 0.0));
}

#[test]
fn scrollbar_width_and_color_inherit() {
    let css = ".outer { scrollbar-width: thin; scrollbar-color: #f00 rgb(0 0 255 / 50%) } \
               .c { color: #00f; scrollbar-width: none; scrollbar-color: currentColor #0f0 }";
    let s = styles(css, "outer", "c", None, WIDE);
    let track = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 128.0 / 255.0 };
    assert_eq!(s[&2].scrollbar_width, ScrollbarWidth::Thin);
    assert_eq!(
        s[&2].scrollbar_color,
        Some((rgb(1.0, 0.0, 0.0).unwrap(), track.into()))
    );
    assert_eq!(s[&3].scrollbar_width, ScrollbarWidth::None);
    assert_eq!(
        s[&3].scrollbar_color,
        Some((rgb(0.0, 0.0, 1.0).unwrap(), rgb(0.0, 1.0, 0.0).unwrap()))
    );
    // Unset: the initial values, not a parent's.
    let s = styles(".outer { scrollbar-width: thin; scrollbar-color: red blue } .c { scrollbar-color: auto }", "outer", "c", None, WIDE);
    assert_eq!(s[&3].scrollbar_width, ScrollbarWidth::Thin, "width inherits");
    assert_eq!(s[&3].scrollbar_color, None, "`auto` resets the color");
    let c = inner(".x { scrollbar-width: bogus; scrollbar-color: red }", "x");
    assert_eq!(c.scrollbar_width, ScrollbarWidth::Auto);
    assert_eq!(c.scrollbar_color, None, "one color alone is invalid");
}

#[test]
fn scrollbar_width_and_color_resolve_var() {
    // The shadcn dashboard pattern: the thumb color is a custom property defined elsewhere
    // (`:root` here, a theme there), the track a plain keyword; both inherit down to `.c`.
    let css = ":root { --border: #123456; --w: thin; --track: rgb(0 0 255 / 50%) } \
               .c { scrollbar-width: var(--w); scrollbar-color: var(--border) var(--track) }";
    let c = inner(css, "c");
    assert_eq!(c.scrollbar_width, ScrollbarWidth::Thin);
    let track = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 128.0 / 255.0 };
    assert_eq!(
        c.scrollbar_color,
        Some((rgb(0x12 as f32 / 255.0, 0x34 as f32 / 255.0, 0x56 as f32 / 255.0).unwrap(), track.into()))
    );
    // A fallback resolves too, and a transparent track is a real track color.
    let c = inner(".c { scrollbar-color: var(--missing, #0f0) transparent }", "c");
    assert_eq!(
        c.scrollbar_color,
        Some((
            rgb(0.0, 1.0, 0.0).unwrap(),
            Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }.into()
        ))
    );
    // An unresolvable `var()` drops the declaration, leaving the inherited initial values.
    let c = inner(".c { scrollbar-width: var(--missing); scrollbar-color: var(--missing) red }", "c");
    assert_eq!(c.scrollbar_width, ScrollbarWidth::Auto);
    assert_eq!(c.scrollbar_color, None);
}

#[test]
fn color_scheme_drives_light_dark_system_colors_and_ua_controls() {
    use crate::css::props::ColorScheme;
    const DARK_MEDIA: Env = Env { dark: true, ..WIDE };
    let bg = |css: &str, env: Env| {
        let s = styles(css, "outer", "c", None, env);
        (
            fill_color(&s[&3].base.background),
            s[&3].dark,
            s[&3].color_scheme,
        )
    };
    let shades = ".c { background-color: light-dark(white, black) }";
    // The element's own scheme, declared after the color that uses it.
    assert_eq!(
        bg(".c { color: light-dark(black, white); background-color: light-dark(white, black); color-scheme: dark }", WIDE),
        (Some(gpui::black()), true, ColorScheme { light: false, dark: true }),
        "dark-only in a light system: the dark shade, even for `color` written first"
    );
    assert_eq!(text_color(&inner(".c { color: light-dark(black, white); color-scheme: dark }", "c")), rgb(1.0, 1.0, 1.0));
    // Inherited: the parent's scheme is the child's used scheme.
    assert_eq!(
        bg(&format!(".outer {{ color-scheme: dark }} {shades}"), WIDE),
        (Some(gpui::black()), true, ColorScheme { light: false, dark: true })
    );
    // A lone light scheme holds in a dark system.
    assert_eq!(
        bg(&format!(".c {{ color-scheme: light }} {shades}"), DARK_MEDIA),
        (Some(gpui::white()), false, ColorScheme { light: true, dark: false })
    );
    // Both schemes: the media preference decides.
    assert_eq!(bg(&format!(".outer {{ color-scheme: light dark }} {shades}"), DARK_MEDIA).0, Some(gpui::black()));
    assert_eq!(bg(&format!(".outer {{ color-scheme: light dark }} {shades}"), WIDE).0, Some(gpui::white()));
    // `normal` and `initial` reset an inherited scheme to no schemes: light in any system.
    assert_eq!(bg(&format!(".outer {{ color-scheme: dark }} .c {{ color-scheme: normal }} {shades}"), WIDE).0, Some(gpui::white()));
    assert_eq!(bg(&format!(".outer {{ color-scheme: dark }} .c {{ color-scheme: initial }} {shades}"), WIDE).0, Some(gpui::white()));
    assert_eq!(bg(&format!(".outer {{ color-scheme: dark }} .c {{ color-scheme: normal }} {shades}"), DARK_MEDIA).0, Some(gpui::white()), "`normal` never follows the system into dark");
    // No scheme at all (`normal` by default) likewise stays light under a dark system:
    // opted-in `light dark` above flips, a hardcoded light surface keeps light text.
    assert_eq!(
        bg(shades, DARK_MEDIA),
        (Some(gpui::white()), false, ColorScheme::default()),
        "a dark system alone does not flip `light-dark()` for `normal`"
    );
    let c = styles(".c { background-color: white }", "", "c", None, DARK_MEDIA).remove(&3).unwrap();
    assert_eq!(fill_color(&c.base.background), Some(gpui::white()));
    assert_eq!(c.color, gpui::black(), "default text on an author light background stays black under a dark system");
    assert!(!c.dark);
    // Through a variable, as theme scaffolds write it.
    assert_eq!(bg(&format!(":root {{ --s: dark }} .c {{ color-scheme: var(--s) }} {shades}"), WIDE).0, Some(gpui::black()));
    // System colors follow the used scheme too.
    let c = inner(".c { color-scheme: dark; background-color: Canvas; color: CanvasText }", "c");
    assert_eq!(fill_color(&c.base.background), rgb(0x12 as f32 / 255.0, 0x12 as f32 / 255.0, 0x12 as f32 / 255.0));
    assert_eq!(c.color, gpui::white());
    // The UA sheet's unstyled controls: light in a light scheme, dark under `color-scheme: dark`.
    let sheet = Stylesheet::parse("body { color-scheme: dark }").unwrap();
    let mut tree = Tree::default();
    tree.apply(Op::El(2, "input".into(), Props::default()));
    tree.apply(Op::Append(BODY, 2));
    let out = compute(&tree, &sheet, &WIDE, &|_| Some(0.5));
    assert_eq!(fill_color(&out[&2].base.background), rgb(0x3b as f32 / 255.0, 0x3b as f32 / 255.0, 0x3b as f32 / 255.0), "a dark-scheme field");
    assert_eq!(out[&2].color, gpui::white());
    let out = compute(&tree, &Stylesheet::parse("").unwrap(), &WIDE, &|_| Some(0.5));
    assert_eq!(fill_color(&out[&2].base.background), Some(gpui::white()), "unchanged in a light scheme");
    assert_eq!(out[&2].color, gpui::black());
    // A dark system alone must not flip the UA controls: with no opt-in they stay light.
    let out = compute(&tree, &Stylesheet::parse("").unwrap(), &DARK_MEDIA, &|_| Some(0.5));
    assert_eq!(fill_color(&out[&2].base.background), Some(gpui::white()), "no opt-in: light controls under a dark system");
    assert_eq!(out[&2].color, gpui::black());
    assert!(!out[&2].dark);
    // Opting the document in (`light dark`) is the author's choice, and then they flip.
    let out = compute(&tree, &Stylesheet::parse("body { color-scheme: light dark }").unwrap(), &DARK_MEDIA, &|_| Some(0.5));
    assert_eq!(fill_color(&out[&2].base.background), rgb(0x3b as f32 / 255.0, 0x3b as f32 / 255.0, 0x3b as f32 / 255.0), "opted in: dark controls under a dark system");
    assert_eq!(out[&2].color, gpui::white());
}

#[test]
fn hidden_inputs_have_no_box_in_the_ua_sheet() {
    let mut tree = Tree::default();
    tree.apply(Op::El(
        2,
        "input".into(),
        Props { attrs: [("type".into(), "hidden".into())].into_iter().collect(), ..Default::default() },
    ));
    tree.apply(Op::Append(BODY, 2));
    let out = compute(&tree, &Stylesheet::parse("").unwrap(), &WIDE, &|_| Some(0.5));
    assert_eq!(out[&2].disp, Disp::None);
}

#[test]
fn winning_color_scheme_resolves_early_color_and_background() {
    use crate::css::props::ColorScheme;
    // Inline `dark` beats the rule's `light`: both the early `color` and the later
    // `background` must resolve dark (white on black), not `color` against the loser.
    let css = ".c { color-scheme: light; color: light-dark(black, white); background: light-dark(white, black) }";
    let s = styles(css, "", "c", Some("color-scheme: dark"), WIDE);
    let c = &s[&3];
    assert_eq!(c.color_scheme, ColorScheme { light: false, dark: true });
    assert!(c.dark);
    assert_eq!(c.color, gpui::white(), "white text under the winning dark scheme");
    assert_eq!(text_color(c), rgb(1.0, 1.0, 1.0));
    assert_eq!(fill_color(&c.base.background), Some(gpui::black()), "black background under the winning dark scheme");
    // The reverse: inline `light` beats a rule's `dark`, in a dark system.
    let css = ".c { color-scheme: dark; color: light-dark(black, white); background: light-dark(white, black) }";
    let dark = Env { dark: true, ..WIDE };
    let s = styles(css, "", "c", Some("color-scheme: light"), dark);
    let c = &s[&3];
    assert_eq!(c.color_scheme, ColorScheme { light: true, dark: false });
    assert!(!c.dark);
    assert_eq!(c.color, gpui::black(), "black text under the winning light scheme");
    assert_eq!(fill_color(&c.base.background), Some(gpui::white()), "white background under the winning light scheme");
}

#[test]
fn svg_mask_image_replaces_the_solid_icon_background() {
    let css = ".x { --icon: url('data:image/svg+xml;utf8,<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M0 0h10v10z\"/></svg>'); background-color: red; mask-image: var(--icon) }";
    let c = inner(css, "x");
    assert!(c.mask_image.is_some());
    assert_eq!(c.base.background, None);
}

#[test]
fn percentage_clip_path_polygons_are_kept_for_replaced_images() {
    let c = inner(".x { clip-path: polygon(50% 0, 100% 0%, 100% 100%, 50% 100%) }", "x");
    assert_eq!(c.clip_polygon, Some(vec![(0.5, 0.0), (1.0, 0.0), (1.0, 1.0), (0.5, 1.0)]));
}

#[test]
fn current_color_and_em() {
    let css = ".outer { font-size: 10px; color: #f00 } .c { font-size: 2em; border-top: 1px solid currentColor; padding-left: 2em }";
    let s = styles(css, "outer", "c", None, WIDE);
    let c = &s[&3];
    assert_eq!(c.base.border_color, rgb(1.0, 0.0, 0.0));
    assert_eq!(c.base.padding.left, pxd(40.0));
    assert_eq!(
        c.base.border_widths.top,
        Some(AbsoluteLength::Pixels(px(1.0)))
    );
}

#[test]
fn border_width_needs_a_style() {
    let c = inner(".b { border-width: 2px }", "b");
    assert_eq!(
        c.base.border_widths.top,
        Some(AbsoluteLength::Pixels(px(0.0)))
    );
}

#[test]
fn hover_rules_keep_svg_paints() {
    // TailAdmin's map regions: the highlight comes from CSS `:hover` over an `!important` fill.
    let css = ".r { fill: #d0d5dd !important } @media (hover: hover) { .r:hover { fill: #465fff !important } }";
    let c = inner(css, "r");
    let color = |p: Option<Paint>| match p {
        Some(Paint::Color(c)) => Some(Rgba::from(c)),
        _ => None,
    };
    assert!(close(
        color(c.fill).map(Hsla::from),
        rgb(208.0 / 255.0, 213.0 / 255.0, 221.0 / 255.0).unwrap()
    ));
    let (fill, _) = c.hover_paints.expect("hover paints");
    assert!(close(
        color(fill).map(Hsla::from),
        rgb(70.0 / 255.0, 95.0 / 255.0, 1.0).unwrap()
    ));
}

#[test]
fn see_through_boxes_with_shadows_are_filled_with_their_backdrop() {
    let css = ".bg { background-color: #f00 } .s { box-shadow: 0 1px 2px #0000000d; background-color: #0000ff80 }";
    let s = styles(css, "bg", "s", None, WIDE);
    let fill = fill_color(&s[&3].base.background).unwrap();
    // 50% blue over red, made opaque so gpui's under-the-box shadow stays hidden.
    assert!(
        close(
            Some(fill),
            Rgba {
                r: 0.5,
                g: 0.0,
                b: 0.5,
                a: 1.0
            }
            .into()
        ),
        "{fill:?}"
    );
}

#[test]
fn gradient_parents_give_shadowed_children_their_midpoint_backdrop() {
    let css = ".p { background: linear-gradient(to right, #f00, #00f) } .s { box-shadow: 0 1px 2px #0000000d }";
    let s = styles(css, "p", "s", None, WIDE);
    let fill = fill_color(&s[&3].base.background).unwrap();
    assert!(
        close(
            Some(fill),
            Rgba {
                r: 0.5,
                g: 0.0,
                b: 0.5,
                a: 1.0
            }
            .into()
        ),
        "{fill:?}"
    );
}

#[test]
fn outlines_paint_as_a_ring() {
    let c = inner(".o { color: #f00; outline: 2px solid }", "o");
    let shadows = c.base.box_shadow.unwrap();
    assert_eq!(shadows.len(), 1);
    assert_eq!(shadows[0].spread_radius, px(2.0));
    assert_eq!(
        Some(shadows[0].color),
        rgb(1.0, 0.0, 0.0),
        "currentColor by default"
    );
    let none = inner(".o { outline-color: red; outline-width: 4px }", "o");
    assert!(
        none.base.box_shadow.is_none(),
        "outline-style defaults to none"
    );
}

#[test]
fn clip_path_shapes_resolve_to_gpui_shapes() {
    let pxd = |v: f32| DefiniteLength::Absolute(AbsoluteLength::Pixels(px(v)));
    let c = inner(".x { clip-path: circle(40%) }", "x");
    assert_eq!(
        c.base.clip_path,
        Some(gpui::ClipPath::Circle {
            center: gpui::point(DefiniteLength::Fraction(0.5), DefiniteLength::Fraction(0.5)),
            radius: gpui::ClipRadius::Length(DefiniteLength::Fraction(0.4)),
        })
    );
    let e = inner(".x { clip-path: ellipse(50% 30% at 25% 75%) }", "x");
    assert_eq!(
        e.base.clip_path,
        Some(gpui::ClipPath::Ellipse {
            center: gpui::point(DefiniteLength::Fraction(0.25), DefiniteLength::Fraction(0.75)),
            radius_x: gpui::ClipRadius::Length(DefiniteLength::Fraction(0.5)),
            radius_y: gpui::ClipRadius::Length(DefiniteLength::Fraction(0.3)),
        })
    );
    let p = inner(".x { clip-path: polygon(50% 0, 100px 100%, 0 100%) }", "x");
    let gpui::ClipPath::Polygon { points, evenodd } = p.base.clip_path.clone().unwrap() else {
        panic!("polygon clip-path");
    };
    assert!(!evenodd);
    assert_eq!(points.len(), 3);
    assert_eq!(points[0], gpui::point(DefiniteLength::Fraction(0.5), pxd(0.0)));
    assert_eq!(points[1], gpui::point(pxd(100.0), DefiniteLength::Fraction(1.0)));
    // A px point is not a percentage polygon for the SVG-image baking path.
    assert_eq!(p.clip_polygon, None);
    let i = inner(".x { clip-path: inset(8px 16px round 10px) }", "x");
    assert_eq!(
        i.base.clip_path,
        Some(gpui::ClipPath::Inset {
            top: pxd(8.0),
            right: pxd(16.0),
            bottom: pxd(8.0),
            left: pxd(16.0),
            radii: [pxd(10.0); 4],
        })
    );
    // `none` stays set (as a full-box inset), so it can clear a base shape.
    assert!(inner(".x { clip-path: none }", "x").base.clip_path.is_some());
}

#[test]
fn mix_blend_mode_maps_to_gpui_blend() {
    for (css, want) in [
        ("multiply", gpui::BlendMode::Multiply),
        ("screen", gpui::BlendMode::Screen),
        ("overlay", gpui::BlendMode::Overlay),
        ("difference", gpui::BlendMode::Difference),
        ("normal", gpui::BlendMode::Normal),
    ] {
        let c = inner(&format!(".x {{ mix-blend-mode: {css} }}"), "x");
        assert_eq!(c.base.mix_blend_mode, Some(want), "{css}");
    }
}

#[test]
fn mask_image_linear_gradient_is_a_group_mask_not_an_icon() {
    let c = inner(
        ".x { background-color: #111827; mask-image: linear-gradient(to right, #000, transparent) }",
        "x",
    );
    // Not the icon path: the element's own background stays for the mask to fade.
    assert!(c.mask_image.is_none());
    assert!(c.base.background.is_some());
    let m = c.base.mask_gradient.clone().expect("gradient mask");
    assert_eq!(m.angle, 90.0);
    assert_eq!(m.stops.len(), 2);
    assert_eq!(m.stops[0].at, DefiniteLength::Fraction(0.0));
    assert_eq!(m.stops[1].at, DefiniteLength::Fraction(1.0));
    assert_eq!(m.stops[1].color.a, 0.0);
    assert!(!m.luminance);
    // The default direction is to the bottom, and `mask-mode` composes in either order.
    let c = inner(
        ".x { mask-mode: luminance; mask-image: linear-gradient(#000, #fff) }",
        "x",
    );
    let m = c.base.mask_gradient.clone().expect("gradient mask");
    assert_eq!(m.angle, 180.0);
    assert!(m.luminance);
    // `none` stays set (stop-less), so it can clear a base mask.
    let c = inner(".x { mask-image: none }", "x");
    assert!(c.base.mask_gradient.is_some_and(|m| m.stops.is_empty()));
}

#[test]
fn placeholder_cascade_carries_color_opacity_and_font() {
    use gpui::{FontStyle, FontWeight};
    // A rule setting color, opacity and font: all three reach the placeholder style, and the
    // font refinement carries only what the rule set.
    let out = styles(
        ".t { color: rgb(255, 0, 0) } .t::placeholder { color: rgb(0, 0, 255); opacity: .25; font-size: 20px; font-weight: bold; font-style: italic }",
        "",
        "t",
        None,
        WIDE,
    );
    let ph = out[&3].placeholder.clone().expect("a ::placeholder rule");
    assert_eq!(ph.color, rgb(0.0, 0.0, 1.0).unwrap());
    assert_eq!(ph.opacity, Some(0.25));
    let text = ph.text.expect("the rule sets font properties");
    assert_eq!(text.font_size, Some(AbsoluteLength::Pixels(px(20.0))));
    assert_eq!(text.font_weight, Some(FontWeight::BOLD));
    assert_eq!(text.font_style, Some(FontStyle::Italic));
    assert_eq!(text.color, Some(rgb(0.0, 0.0, 1.0).unwrap()));

    // A rule setting only a font: the color is the field's, dimmed to half opacity.
    let out = styles(".t { color: rgb(255, 0, 0) } .t::placeholder { font-size: 9px }", "", "t", None, WIDE);
    let ph = out[&3].placeholder.clone().expect("a ::placeholder rule");
    assert_eq!(ph.color, rgb(1.0, 0.0, 0.0).unwrap(), "inherits the field's color");
    assert_eq!(ph.opacity, Some(0.5), "dimmed by default, as browsers draw it");

    // A rule setting only opacity: that opacity over the field's color, no extra dimming.
    let out = styles(".t { color: rgb(255, 0, 0) } .t::placeholder { opacity: .1 }", "", "t", None, WIDE);
    let ph = out[&3].placeholder.clone().expect("a ::placeholder rule");
    assert_eq!((ph.color, ph.opacity), (rgb(1.0, 0.0, 0.0).unwrap(), Some(0.1)));

    // No rule: no placeholder style (the host's own default applies).
    let out = styles(".t { color: red }", "", "t", None, WIDE);
    assert_eq!(out[&3].placeholder, None);
}

#[test]
fn selection_colors_cascade_and_inherit() {
    let blue = rgb(0.0, 0.0, 1.0).unwrap();
    let red = rgb(1.0, 0.0, 0.0).unwrap();
    let green = rgb(0.0, 128.0 / 255.0, 0.0).unwrap();
    // A rule on the outer element: its own blue-on-red, inherited by a rule-less inner one.
    let css = ".t::selection { color: blue; background-color: rgb(255, 0, 0) }";
    let out = styles(css, "t", "", None, WIDE);
    assert_eq!(out[&2].selection, Some((Some(blue), Some(red))));
    assert_eq!(out[&3].selection, Some((Some(blue), Some(red))), "inherited");
    // No rule anywhere: the platform highlight.
    let out = styles("", "t", "u", None, WIDE);
    assert_eq!(out[&3].selection, None);
    // A background-only rule on the inner element: its background wins, and its text color
    // is its own (black here), not the ancestor rule's.
    let css = ".t::selection { color: blue; background-color: rgb(255, 0, 0) } .u::selection { background-color: rgb(0, 128, 0) }";
    let out = styles(css, "t", "u", None, WIDE);
    assert_eq!(out[&3].selection, Some((Some(gpui::black()), Some(green))));
    // An app-wide rule reaches every element.
    let out = styles("::selection { background-color: rgb(255, 0, 0) }", "", "", None, WIDE);
    assert_eq!(out[&3].selection, Some((Some(gpui::black()), Some(red))));
}

#[test]
fn hidden_border_sides_keep_the_drawn_sides_color() {
    // FullCalendar: gray borders, with the sides it hides reset by a shorthand (to currentColor).
    let css = ".c { color: #000; border: 1px solid #ddd } .h { border-left: 0 !important; border-right: 0 !important }";
    let c = inner(css, "c h");
    assert_eq!(
        c.base.border_color,
        rgb(
            0xdd as f32 / 255.0,
            0xdd as f32 / 255.0,
            0xdd as f32 / 255.0
        )
    );
    assert_eq!(
        c.base.border_widths.left,
        Some(AbsoluteLength::Pixels(px(0.0)))
    );
}

#[test]
fn svg_presentation_properties_pass_through_as_attributes() {
    let c = inner(".c { fill-opacity: 0.1; stroke-dasharray: 5 2; stroke-width: 2px }", "c");
    let get = |name| c.presentation.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str());
    assert_eq!(get("fill-opacity"), Some(".1"));
    assert_eq!(get("stroke-dasharray"), Some("5 2"));
    assert_eq!(get("stroke-width"), Some("2px"));
}

#[test]
fn box_shadow_none_overrides_an_earlier_shadow() {
    // MUI's contained button: its theme drops the hover shadow MUI gives it.
    let css = ":root { --s4: 0 4px 8px black }
        .b { box-shadow: 0 1px 2px red } .b:hover { box-shadow: var(--s4) }
        @media (hover: none) { .b:hover { box-shadow: 0 0 red } }
        .b:hover { background-image: none; box-shadow: none }";
    let c = inner(css, "b");
    assert_eq!(c.base.box_shadow.as_ref().map(Vec::len), Some(1));
    let hover = &c.hover.as_deref().expect("a hover style").style;
    assert_eq!(hover.box_shadow, Some(vec![]));
}

#[test]
fn inset_shadows_are_kept_apart_and_leave_see_through_boxes_alone() {
    // MUI's dashboard cards: two inset highlights and an outer shadow.
    let css = ".card { box-shadow: inset 0 1px 0 1px #fff9, inset 0 -1px 0 1px #ddd, 0 2px 4px #0003 }
        .flat { box-shadow: inset 0 1px 0 1px #fff9 }";
    let card = inner(css, "card");
    let inset = card.base.inset_shadow.clone().unwrap();
    assert_eq!(inset.len(), 2);
    assert_eq!((inset[0].offset.y, inset[0].spread_radius), (px(1.0), px(1.0)));
    assert_eq!(card.base.box_shadow.as_ref().map(Vec::len), Some(1));
    // Only an outer shadow needs the box filled to hide what gpui draws under it.
    let flat = inner(css, "flat");
    assert_eq!(flat.base.box_shadow, Some(vec![]));
    assert!(flat.base.background.is_none());
}

#[test]
fn object_fit_and_background_url_place_images() {
    use gpui::ObjectFit;
    let c = inner(".c { object-fit: cover; object-position: right 25% }", "c");
    assert_eq!((c.image.fit, c.image.at), (ObjectFit::Cover, (1.0, 0.25)));
    let c = inner("", "c");
    assert_eq!((c.image.fit, c.image.at), (ObjectFit::Fill, (0.5, 0.5)), "CSS's initial values");
    let c = inner(".c { background: red url(/images/a.png) center / contain no-repeat }", "c");
    let (url, at) = c.bg_image.unwrap();
    assert_eq!((url.as_str(), at.fit, at.at), ("/images/a.png", ObjectFit::Contain, (0.5, 0.5)));
    assert!(c.base.background.is_some(), "the color is still drawn under it");
    let c = inner(".c { background-image: url(a.png); background-image: linear-gradient(red, blue) }", "c");
    assert!(c.bg_image.is_none(), "a later background-image replaces the url");
    let c = inner(".c { background: url(a.png) 0 0 / 40px auto repeat }", "c");
    let (_, at) = c.bg_image.unwrap();
    assert_eq!(at.size, [Some(crate::css::props::Lp::Px(40.0)), None]);
    assert_eq!(at.repeat, [true, true]);
}

#[test]
fn background_clip_and_origin_keep_backgrounds_in_paint_layers() {
    use crate::css::props::{BgBox, BgShape};
    let c = inner(".c { padding: 10px; background-color: green; background-clip: content-box }", "c");
    assert_eq!((c.bg_origin, c.bg_clip), (BgBox::PaddingBox, BgBox::ContentBox));
    assert!(c.base.background.is_none(), "the unclipped element fill would cover the padding");
    assert!(matches!(c.bg_layers.last().map(|l| &l.shape), Some(BgShape::Solid(_))));
    let c = inner(
        ".c { background: linear-gradient(red, blue) no-repeat 0 0 / 20px 20px; background-origin: content-box }",
        "c",
    );
    assert_eq!(c.bg_origin, BgBox::ContentBox);
    assert_eq!(c.bg_layers.len(), 1, "the positioning box needs canvas painting");
    assert!(c.base.background.as_ref().is_none_or(|f| f.color().is_none_or(|c| c.is_transparent())), "{:?}", c.base.background);
}

#[test]
fn gradients_one_fill_cannot_draw_become_layers() {
    use crate::css::props::{BgShape, Lp};
    let c = inner(".c { background: linear-gradient(90deg, red, blue) }", "c");
    assert!(c.bg_layers.is_empty() && c.base.background.is_some(), "a plain gradient is the Fill");
    let c = inner(".c { background: radial-gradient(blue 2px, transparent 3px) 0 0 / 12px 12px, white }", "c");
    let [l] = &c.bg_layers[..] else { panic!("{:?}", c.bg_layers) };
    assert_eq!((l.size, l.repeat), ([Some(Lp::Px(12.0)), Some(Lp::Px(12.0))], [true, true]));
    assert_eq!(l.stops[0].1, Some(Lp::Px(2.0)));
    assert!(c.base.background.is_some(), "the color stays the Fill under the layer");
    let c = inner(".c { background: linear-gradient(white, transparent), conic-gradient(red, blue) }", "c");
    assert_eq!(c.bg_layers.len(), 2);
    assert!(matches!(c.bg_layers[1].shape, BgShape::Conic { .. }));
    let c = inner(".c { background: repeating-linear-gradient(45deg, #000 0 4px, #fff 4px 8px) }", "c");
    assert!(c.bg_layers[0].repeating);
}

#[test]
fn text_shadow_keeps_its_first_shadow() {
    let c = inner(".c { text-shadow: 2px 3px 0 #ff0000, 1px 1px blue }", "c");
    let (color, x, y) = c.text_shadow.flatten().unwrap();
    assert_eq!((x, y, color.to_rgb()), (2.0, 3.0, gpui::rgb(0xff0000).into()));
    assert_eq!(inner(".c { text-shadow: none }", "c").text_shadow, Some(None));
}

#[test]
fn border_sides_of_different_colors_are_split() {
    let c = inner(".c { border-style: solid; border-width: 5px 5px 0 5px; border-color: red transparent transparent transparent }", "c");
    let sides = c.border_sides.expect("a triangle's sides differ");
    assert_eq!(sides[0], gpui::red());
    assert!(sides[1].is_transparent() && sides[2].is_transparent());
    assert!(c.base.border_color.is_some_and(|c| c.is_transparent()), "the box's own border is clear");
    let c = inner(".c { border-bottom: 1px solid red }", "c");
    assert!(c.border_sides.is_none(), "one side, one color");
    let c = inner(".c { border: 2px solid; border-color: red blue; border-radius: 4px }", "c");
    assert!(c.border_sides.is_none(), "rounded boxes keep one color");
}

#[test]
fn outline_offset_leaves_a_gap_in_the_backdrop_color() {
    let c = inner(".c { outline: 2px solid red; outline-offset: 3px }", "c");
    let spreads: Vec<f32> = c.base.box_shadow.iter().flatten().map(|s| f32::from(s.spread_radius)).collect();
    assert_eq!(spreads, [5.0, 3.0], "the ring, then the gap painted over it");
    let gap = c.base.box_shadow.unwrap()[1].color;
    assert_eq!(gap, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }.into(), "the white page behind");
}

#[test]
fn gradient_stop_positions_are_filled_in_as_css_does() {
    use crate::css::props::fill_positions;
    let filled = |mut at: Vec<Option<f32>>| {
        fill_positions(&mut at);
        at.into_iter().map(Option::unwrap).collect::<Vec<_>>()
    };
    assert_eq!(filled(vec![None, None, None]), [0.0, 0.5, 1.0]);
    assert_eq!(filled(vec![None, Some(0.2), None, None, Some(0.8)]), [0.0, 0.2, 0.4, 0.6, 0.8]);
    assert_eq!(filled(vec![Some(0.5), Some(0.3), None]), [0.5, 0.5, 1.0], "never backwards");
}

#[test]
fn three_stop_and_radial_gradients_are_drawn() {
    let c = inner(".c { background-image: linear-gradient(to right, red, lime, blue) }", "c");
    let Some(gpui::Fill::Color(bg)) = c.base.background else { panic!("no gradient") };
    let [from, to] = bg.gradient_stops().unwrap();
    assert_eq!((from.percentage, to.percentage), (0.0, 1.0));
    let c = inner(".c { background-image: radial-gradient(circle, red, blue) }", "c");
    let Some(gpui::Fill::Color(bg)) = c.base.background else { panic!("no gradient") };
    assert!(bg.gradient_stops().is_some());
}

#[test]
fn a_gradient_hint_expands_to_stops_with_the_midpoint_at_the_hint() {
    use crate::css::props::{Lp, RawGradientItem, expand_hints};
    let red: Hsla = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }.into();
    let blue: Hsla = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 }.into();
    let stops = expand_hints(vec![
        RawGradientItem::Color(red, None),
        RawGradientItem::Hint(Some(Lp::Fraction(0.25))),
        RawGradientItem::Color(blue, None),
    ]);
    // Three sampled stops to the hint, three past it, plus the two written stops.
    assert_eq!(stops.len(), 7);
    assert_eq!(stops[0], (red, Some(Lp::Fraction(0.0))));
    assert_eq!(stops[6], (blue, Some(Lp::Fraction(1.0))));
    let at = |want: f32| {
        stops
            .iter()
            .find(|s| matches!(s.1, Some(Lp::Fraction(f)) if (f - want).abs() < 1e-6))
            .map(|s| Rgba::from(s.0))
    };
    let mid = at(0.25).expect("a stop at the hint");
    assert!((mid.r - 0.5).abs() < 1e-4 && (mid.g).abs() < 1e-4 && (mid.b - 0.5).abs() < 1e-4 && (mid.a - 1.0).abs() < 1e-4, "{mid:?}");
    // The curve reaches the midpoint early: by the hint the mix is half, before it less.
    assert!(at(0.25 / 3.0).unwrap().r > 0.5, "still reddish early");
    let mut last = f32::MIN;
    for s in &stops {
        let Some(Lp::Fraction(f)) = s.1 else { panic!("fraction stop") };
        assert!(f >= last, "stops stay in order");
        last = f;
    }
}

#[test]
fn hinted_and_ten_stop_gradients_are_drawn() {
    use crate::css::props::Lp;
    // Layers a `Fill` cannot draw (`conic`, repeating) keep theirs in `bg_layers`, expanded.
    let midpoint_at_hint = |c: &Computed| {
        c.bg_layers.first().is_some_and(|l| {
            l.stops.iter().any(|(color, at)| {
                *at == Some(Lp::Fraction(0.25)) && (Rgba::from(*color).r - 0.5).abs() < 0.01
            })
        })
    };
    let c = inner(".c { background-image: conic-gradient(red, 25%, blue) }", "c");
    assert!(midpoint_at_hint(&c), "conic hint: {:?}", c.bg_layers.first().map(|l| &l.stops));
    let c = inner(".c { background-image: repeating-linear-gradient(red, 25%, blue) }", "c");
    assert!(midpoint_at_hint(&c), "repeating hint: {:?}", c.bg_layers.first().map(|l| &l.stops));
    // A plain hinted linear gradient is one `Fill` (its expanded stops fit the sixteen).
    let c = inner(".c { background-image: linear-gradient(red, 25%, blue) }", "c");
    assert!(c.bg_layers.is_empty());
    let Some(gpui::Fill::Color(bg)) = c.base.background else { panic!("no gradient") };
    let [from, to] = bg.gradient_stops().unwrap();
    assert_eq!((from.percentage, to.percentage), (0.0, 1.0));
    // Ten stops are one `Fill` too, where eight was the limit.
    let c = inner(
        ".c { background-image: linear-gradient(90deg, red, orange, yellow, green, blue, purple, pink, brown, cyan, magenta) }",
        "c",
    );
    assert!(c.bg_layers.is_empty());
    assert!(matches!(c.base.background, Some(gpui::Fill::Color(_))));
}

#[test]
fn a_single_fill_gradient_composites_over_the_elements_own_background_color() {
    // Ten semi-transparent blue stops over the element's red: flattened over the red (what
    // `background-image` paints over), not over the parent backdrop (white here).
    let gradient = "linear-gradient(90deg, rgba(0,0,255,.5), rgba(0,0,255,.5), rgba(0,0,255,.5), rgba(0,0,255,.5), rgba(0,0,255,.5), rgba(0,0,255,.5), rgba(0,0,255,.5), rgba(0,0,255,.5), rgba(0,0,255,.5), rgba(0,0,255,.5))";
    for css in [
        format!(".c {{ background-color: red; background-image: {gradient} }}"),
        format!(".c {{ background-image: {gradient}; background-color: red }}"),
    ] {
        let c = inner(&css, "c");
        assert!(c.bg_layers.is_empty(), "one Fill: {css}");
        let Some(gpui::Fill::Color(bg)) = c.base.background else { panic!("no gradient: {css}") };
        let stops = bg.gradient_stop_list().expect("gradient stops");
        assert_eq!(stops.len(), 10, "{css}");
        assert!(
            stops.iter().all(|s| close(Some(s.color), Rgba { r: 0.5, g: 0.0, b: 0.5, a: 1.0 }.into())),
            "half-transparent blue over red, in both declaration orders: {stops:?}"
        );
    }
}

#[test]
fn more_than_sixteen_gradient_stops_resample_keeping_ends_and_hard_stops() {
    use gpui::{LinearColorStop, linear_color_stop, linear_gradient_stops};
    // The struct sizes the WGSL and Metal `Background`s must match (see color.rs in gpui).
    assert_eq!(std::mem::size_of::<LinearColorStop>(), 20);
    assert_eq!(std::mem::size_of::<gpui::Background>(), 356);
    let gray = |i: u32| {
        let v = i * 255 / 18;
        linear_color_stop(
            Rgba { r: v as f32 / 255.0, g: v as f32 / 255.0, b: v as f32 / 255.0, a: 1.0 },
            i as f32 / 18.0,
        )
    };
    let (red, blue) = (linear_color_stop(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, 0.5), linear_color_stop(Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 }, 0.5));
    let mut stops: Vec<_> = (0..=18).map(gray).collect();
    stops.insert(10, blue);
    stops.insert(10, red);
    // Ten stops are kept exactly; twenty-one are resampled to sixteen.
    assert_eq!(linear_gradient_stops(90.0, &stops[..10]).gradient_stop_list(), Some(&stops[..10]));
    let background = linear_gradient_stops(90.0, &stops);
    let kept = background.gradient_stop_list().unwrap();
    assert_eq!(kept.len(), gpui::MAX_GRADIENT_STOPS);
    assert_eq!(kept[0], stops[0]);
    assert_eq!(kept[kept.len() - 1], stops[stops.len() - 1]);
    assert!(kept.contains(&red) && kept.contains(&blue), "hard stop survives: {kept:?}");
}

#[test]
fn filters_compose_into_one_color_matrix() {
    use crate::css::props::compose;
    let f = |css: &str| inner(css, "c").base.filter.unwrap();
    // Tailwind v4's `grayscale`, through its list of `var()`s.
    let g = f(".c { --tw-grayscale: grayscale(100%); filter: var(--tw-blur,) var(--tw-grayscale,) }");
    assert!((g.matrix[0][0] - 0.2126).abs() < 1e-6 && (g.matrix[1][0] - 0.2126).abs() < 1e-6);
    let b = f(".c { filter: blur(4px) brightness(0.5) }");
    assert_eq!((b.blur, b.matrix[0][0], b.matrix[3][3]), (px(4.0), 0.5, 1.0));
    assert_eq!(f(".c { filter: blur(0) }"), gpui::Filter::IDENTITY, "kept, so it can override");
    // Applied in order: invert(1) then brightness(0.5) maps black to half gray.
    let i = f(".c { filter: invert(1) brightness(0.5) }");
    assert_eq!((i.matrix[0][0], i.matrix[0][4]), (-0.5, 0.5));
    assert_eq!(compose(&gpui::Filter::IDENTITY.matrix, &i.matrix), i.matrix);
}

/// The 404 page's `bg-clip-text text-transparent` gradient: the text shows, the box doesn't.
/// Opaque linear stops become a per-glyph text gradient; translucent ones (flattened opaque
/// here) too, while a background that is no linear gradient still falls to its middle color.
#[test]
fn text_clipped_to_a_linear_gradient_tints_per_glyph() {
    let c = inner(
        ".i { background-image: linear-gradient(90deg, red, blue); background-clip: text; color: transparent }",
        "i",
    );
    assert!(c.base.background.is_none());
    let g = c.base.text.as_ref().and_then(|t| t.text_gradient.clone()).expect("text gradient");
    assert_eq!(g.start, (0.0, 0.49999997));
    assert_eq!(g.end, (1.0, 0.5));
    assert_eq!(g.stops.len(), 2);
    assert_eq!(Some(g.stops[0].1), rgb(1.0, 0.0, 0.0));
    assert_eq!(Some(g.stops[1].1), rgb(0.0, 0.0, 1.0));

    // White over transparent flattens opaque: the gradient still applies, both stops white.
    let c = inner(
        ".i { background-image: linear-gradient(to bottom, white, transparent); background-clip: text; color: transparent }",
        "i",
    );
    assert!(c.base.background.is_none());
    let g = c.base.text.as_ref().and_then(|t| t.text_gradient.clone()).expect("text gradient");
    assert!(g.stops.iter().all(|(_, c)| Some(*c) == rgb(1.0, 1.0, 1.0)));

    // No linear gradient behind the text: the middle color shortcut, as before.
    let c = inner(
        ".i { background: green; background-clip: text; color: transparent }",
        "i",
    );
    assert!(c.base.background.is_none());
    assert!(c.base.text.as_ref().and_then(|t| t.text_gradient.clone()).is_none());
    assert_eq!(text_color(&c), rgb(0.0, 0.5019608, 0.0));
}

#[test]
fn the_ua_rule_gives_hr_a_visible_line() {
    let mut tree = crate::tree::Tree::default();
    tree.apply(crate::protocol::Op::El(2, "hr".into(), crate::protocol::Props::default()));
    tree.apply(crate::protocol::Op::Append(crate::tree::BODY, 2));
    let sheet = Stylesheet::parse("").unwrap();
    let s = compute(&tree, &sheet, &WIDE, &|_| Some(0.5));
    let c = &s[&2];
    assert_eq!(c.base.size.height, pxl(1.0));
    assert_eq!(c.base.background, Some(gpui::black().into()));
}
