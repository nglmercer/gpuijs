use super::*;

#[test]
fn tailwind_group_hover_keys_to_the_group() {
    // Tailwind v4's output; the group rule wins over `md:opacity-0` on specificity.
    let css = r".group-hover\/item\:opacity-100 { &:is(:where(.group\/item):hover *) {
        @media (hover: hover) { opacity: 100% } } }
        .md\:opacity-0 { @media (width >= 48rem) { opacity: 0% } }";
    let c = styles(
        css,
        "group/item",
        "group-hover/item:opacity-100 md:opacity-0",
        None,
        WIDE,
    )
    .remove(&3)
    .map(std::rc::Rc::unwrap_or_clone)
    .unwrap();
    assert_eq!(c.base.opacity, Some(0.0));
    let (group, style) = c.group.expect("group hover style");
    assert_eq!((group, style.style.opacity), (2, Some(1.0)));
    assert_eq!(c.hover.expect("hover style").style.opacity, Some(1.0));
}

#[test]
fn tailwind_shadcn_button() {
    let c = inner(TAILWIND, BUTTON);
    assert_eq!(c.disp, Disp::InlineFlex);
    assert_eq!(c.base.size.height, pxl(36.0));
    assert_eq!(
        c.base.padding.left,
        pxd(16.0),
        "px-4 via padding-inline + calc(var(--spacing) * 4)"
    );
    assert_eq!(c.base.padding.top, pxd(8.0));
    assert_eq!(
        c.base.corner_radii.top_left,
        Some(AbsoluteLength::Pixels(px(8.0))),
        "--radius - 2px"
    );
    // oklch(0.205 0 0) is sRGB #171717.
    let primary = Rgba {
        r: 23.0 / 255.0,
        g: 23.0 / 255.0,
        b: 23.0 / 255.0,
        a: 1.0,
    }
    .into();
    assert!(
        close(fill_color(&c.base.background), primary),
        "{:?}",
        c.base.background
    );
    let text = c.base.text.as_ref().unwrap();
    assert_eq!(text.font_size, Some(AbsoluteLength::Pixels(px(14.0))));
    assert_eq!(text.font_weight, Some(gpui::FontWeight(500.0)));
    let hover = c.hover.expect("hover:bg-primary/90").style;
    let faded = Hsla { a: 0.9, ..primary };
    assert!(
        close(fill_color(&hover.background), faded),
        "{:?}",
        hover.background
    );
}

#[test]
fn tailwind_shadcn_input_media_dark_and_shadow() {
    let wide = inner(TAILWIND, INPUT);
    let narrow = styles(
        TAILWIND,
        "",
        INPUT,
        None,
        Env {
            width: 500.0,
            ..WIDE
        },
    )
    .remove(&3)
    .unwrap();
    let size = |c: &Computed| c.base.text.as_ref().and_then(|t| t.font_size);
    assert_eq!(
        size(&wide),
        Some(AbsoluteLength::Pixels(px(14.0))),
        "md:text-sm at 1024px"
    );
    assert_eq!(
        size(&narrow),
        Some(AbsoluteLength::Pixels(px(16.0))),
        "text-base below md"
    );
    assert_eq!(
        wide.base.border_widths.top,
        Some(AbsoluteLength::Pixels(px(1.0)))
    );

    let visible = |c: &gpui::StyleRefinement| -> Vec<gpui::BoxShadow> {
        let all = c.box_shadow.clone().unwrap_or_default();
        assert_eq!(
            all.len(),
            5,
            "Tailwind's five shadow slots are kept so states line up for transitions"
        );
        all.into_iter().filter(|s| s.color.a > 0.0).collect()
    };
    let shadows = visible(&wide.base);
    assert_eq!(shadows.len(), 1, "{shadows:?}");
    assert!((shadows[0].color.a - 0.05).abs() < 0.01);

    // focus-visible:ring-[3px] ring-ring/50: a 3px spread ring at half opacity, plus the shadow.
    let focused = visible(&wide.focus_visible.as_ref().expect("focus-visible ring").style);
    let ring = focused
        .iter()
        .find(|s| s.spread_radius == px(3.0))
        .expect("ring");
    assert!((ring.color.a - 0.5).abs() < 0.01, "{ring:?}");
    assert_eq!(focused.len(), 2);

    // transition-[color,box-shadow] with Tailwind's default 150ms ease.
    let t = wide.transition.as_ref().expect("transition");
    assert_eq!(t.properties, ["color", "box-shadow"]);
    assert!((t.duration - 0.15).abs() < 1e-4);
    assert_eq!(
        t.easing,
        crate::transition::Easing::CubicBezier(0.4, 0.0, 0.2, 1.0)
    );
    // bg-transparent + shadow-xs: filled with the white page behind it so gpui's shadow stays outside.
    assert_eq!(fill_color(&wide.base.background), Some(white_hsla()));
}

#[test]
fn tailwind_dark_variant_follows_root_class() {
    let mut tree = Tree::default();
    tree.apply(Op::Set(
        crate::tree::HTML,
        Props {
            class: "dark".into(),
            ..Default::default()
        },
    ));
    tree.apply(Op::El(
        2,
        "input".into(),
        Props {
            class: INPUT.into(),
            ..Default::default()
        },
    ));
    tree.apply(Op::Append(BODY, 2));
    let sheet = Stylesheet::parse(TAILWIND).unwrap();
    let s = compute(&tree, &sheet, &WIDE, &|_| Some(0.5));
    // .dark --input is oklch(1 0 0 / 15%); dark:bg-input/30 makes it 4.5% white, composited over the
    // #0a0a0a page because the input has a shadow.
    let bg = fill_color(&s[&2].base.background).expect("dark background");
    assert!(bg.a == 1.0 && (bg.l - 0.081).abs() < 0.005, "{bg:?}");
    // body picks up bg-background from the .dark variables.
    let body = fill_color(&s[&BODY].base.background).unwrap();
    assert!(
        close(
            Some(body),
            Rgba {
                r: 10.0 / 255.0,
                g: 10.0 / 255.0,
                b: 10.0 / 255.0,
                a: 1.0
            }
            .into()
        ),
        "{body:?}"
    );
}

#[test]
fn tailwind_card_header_grid_with_action() {
    use gpui::GridTrack as T;
    let header = "@container/card-header grid auto-rows-min grid-rows-[auto_auto] items-start gap-2 px-6 has-data-[slot=card-action]:grid-cols-[1fr_auto] [.border-b]:pb-6";
    let action = "col-start-2 row-span-2 row-start-1 self-start justify-self-end";
    let mut tree = Tree::default();
    tree.apply(Op::El(
        2,
        "div".into(),
        Props {
            class: header.into(),
            ..Default::default()
        },
    ));
    let mut attrs = HashMap::new();
    attrs.insert("data-slot".to_string(), "card-action".to_string());
    tree.apply(Op::El(
        3,
        "div".into(),
        Props {
            class: action.into(),
            attrs,
            ..Default::default()
        },
    ));
    tree.apply(Op::Append(BODY, 2));
    tree.apply(Op::Append(2, 3));
    let s = compute(&tree, &Stylesheet::parse(TAILWIND).unwrap(), &WIDE, &|_| Some(0.5));
    assert_eq!(
        s[&2].base.grid_template_columns,
        Some(vec![T::Fr(1.0), T::Auto]),
        "has-data-[slot=card-action]"
    );
    assert_eq!(s[&2].base.grid_template_rows, Some(vec![T::Auto, T::Auto]));
    assert_eq!(s[&2].base.grid_auto_rows, Some(vec![T::MinContent]));
    assert_eq!(
        s[&3].base.justify_self,
        Some(gpui::AlignItems::FlexEnd),
        "Tailwind emits flex-end"
    );
}

#[test]
fn tailwind_gradients_survive_their_interpolation_color_space() {
    // Tailwind v4's `bg-gradient-to-t from-primary/5 to-card`, as compiled.
    let css = r#"
      :root { --primary: oklch(0.205 0 0); --card: oklch(1 0 0); }
      .g { --tw-gradient-position: to top in oklab; background-image: linear-gradient(var(--tw-gradient-stops)); }
      .f { --tw-gradient-from: var(--primary);
           @supports (color: color-mix(in lab, red, red)) { --tw-gradient-from: color-mix(in oklab, var(--primary) 5%, transparent); }
           --tw-gradient-stops: var(--tw-gradient-via-stops, var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-to) var(--tw-gradient-to-position)); }
      .t { --tw-gradient-to: var(--card); }
      @property --tw-gradient-from-position { syntax: "<length-percentage>"; inherits: false; initial-value: 0%; }
      @property --tw-gradient-to-position { syntax: "<length-percentage>"; inherits: false; initial-value: 100%; }
    "#;
    let bg = format!("{:?}", inner(css, "g f t").base.background);
    assert!(bg.contains("LinearGradient(0,") && bg.contains("Oklab"), "{bg}");
    let plain = format!("{:?}", inner(".g { background-image: linear-gradient(red, blue) }", "g").base.background);
    assert!(plain.contains("sRGB"), "{plain}");
    // Primary at 5% over the white behind it: opaque, so gpui's straight-alpha blend matches a browser's.
    assert!(bg.contains("l: 0.953") && bg.contains("a: 1.0"), "{bg}");
    let radial = inner(".g { background-image: radial-gradient(in oklab, red, blue) }", "g");
    assert!(format!("{:?}", radial.base.background).contains("RadialGradient"));
    let oklch = inner(".g { background-image: linear-gradient(90deg in oklch, red, blue) }", "g");
    assert!(format!("{:?}", oklch.base.background).contains("Oklch"), "{:?}", oklch.base.background);
    let inline = styles("", "", "", Some("background: linear-gradient(90deg in oklch, red, blue)"), WIDE).remove(&3).unwrap();
    assert!(format!("{:?}", inline.base.background).contains("Oklch"), "inline: {:?}", inline.base.background);
}

#[test]
fn backdrop_blur_from_tailwind() {
    // Tailwind v4's `backdrop-blur-[32px]`, unset siblings and the -webkit- copy included.
    let css = ".b { --tw-backdrop-blur: blur(32px); -webkit-backdrop-filter: var(--tw-backdrop-blur,) var(--tw-backdrop-brightness,); backdrop-filter: var(--tw-backdrop-blur,) var(--tw-backdrop-brightness,) } .n { backdrop-filter: none }";
    assert_eq!(inner(css, "b").base.backdrop_blur, Some(px(32.0).into()));
    assert_eq!(inner(css, "n").base.backdrop_blur, None);
}
