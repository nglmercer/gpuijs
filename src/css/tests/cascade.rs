use super::*;

/// Nodes that take a twin's style get exactly what styling them alone gives.
#[test]
fn shared_styles_match_styling_each_node() {
    let css = "
        .list .row { padding-top: 1px } .other .row { padding-top: 2px }
        .row.odd { margin-top: 3px } .row span { padding-left: 4px } .other span { padding-left: 5px }
        .group:hover .g { opacity: .5 } [data-x='1'] { margin-left: 6px } input:disabled { margin-right: 1px }
        .c { container-type: inline-size } @container (min-width: 1px) { .q { padding-right: 7px } }
        span:empty { margin-bottom: 2px }
    ";
    let sheet = Stylesheet::parse(css).unwrap();
    let mut alone = Stylesheet::parse(css).unwrap();
    alone.reads_siblings = true; // which turns sharing off
    let mut tree = Tree::default();
    let mut next = 2;
    let mut add = |tree: &mut Tree, parent: u64, tag: &str, class: &str, attrs: &[(&str, &str)]| {
        let id = next;
        next += 1;
        let props = Props {
            class: class.into(),
            attrs: attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            disabled: attrs.iter().any(|(k, _)| *k == "disabled"),
            ..Default::default()
        };
        tree.apply(Op::El(id, tag.into(), props));
        tree.apply(Op::Append(parent, id));
        id
    };
    for list in ["list", "other", "c"] {
        let l = add(&mut tree, BODY, "div", list, &[]);
        for i in 0..6 {
            let class = match i % 3 {
                0 => "row",
                1 => "row odd",
                _ => "row group q",
            };
            let attrs: &[(&str, &str)] = if i == 4 { &[("data-x", "1")] } else { &[] };
            let row = add(&mut tree, l, "div", class, attrs);
            let span = add(&mut tree, row, "span", "g", &[]);
            if i != 5 {
                tree.apply(Op::Txt(1000 + span, "t".into()));
                tree.apply(Op::Append(span, 1000 + span));
            }
            add(&mut tree, row, "input", "", if i == 3 { &[("disabled", "")] } else { &[] });
        }
    }
    let shared = compute(&tree, &sheet, &WIDE, &|_| Some(0.5));
    assert_eq!(shared, compute(&tree, &alone, &WIDE, &|_| Some(0.5)));
}

#[test]
fn specificity_then_source_order() {
    let c = inner(
        ".a { color: red } div.a { color: blue } .b { color: lime }",
        "a b",
    );
    assert_eq!(text_color(&c), rgb(0.0, 0.0, 1.0));
    let c = inner(".a { color: red } .b { color: lime }", "a b");
    assert_eq!(text_color(&c), rgb(0.0, 1.0, 0.0));
}

#[test]
fn layers_and_important() {
    let css = "
        @layer a, b;
        @layer b { .x { padding-left: 1px; padding-right: 2px !important } }
        @layer a { .x { padding-left: 2px; padding-right: 1px !important } }
        @layer a { .x { padding-top: 10px } }
        .x { padding-top: 5px }
    ";
    let c = inner(css, "x");
    assert_eq!(c.base.padding.left, pxd(1.0), "later layer wins");
    assert_eq!(
        c.base.padding.right,
        pxd(1.0),
        "!important: earlier layer wins"
    );
    assert_eq!(c.base.padding.top, pxd(5.0), "unlayered beats layers");
}

#[test]
fn injected_style_follows_the_app_sheet() {
    let app = Stylesheet::parse(".x { cursor: pointer }").unwrap();
    // react-resizable-panels while dragging: every element shows the resize cursor.
    let dragging = app
        .with_injected("*{cursor: ew-resize !important;}")
        .unwrap();
    let cursor = |sheet: &Stylesheet| {
        let mut c = compute(&tree("", "x", None), sheet, &WIDE, &|_| Some(0.5));
        (
            c.remove(&2).unwrap().base.mouse_cursor,
            c.remove(&3).unwrap().base.mouse_cursor,
        )
    };
    let resize = Some(CursorStyle::ResizeLeftRight);
    assert_eq!(cursor(&dragging), (resize, resize));
    assert_eq!(
        cursor(&app),
        (None, Some(CursorStyle::PointingHand)),
        "the app sheet is untouched"
    );
}

#[test]
fn hover_overflow_rollback_is_distinct_from_a_missing_declaration() {
    let c = inner(".x:hover { overflow-x: revert }", "x");
    assert!(!c.overflow_cascade.reverted);
    assert!(c.hover.expect("hover style").overflow.reverted);
}

#[test]
fn pressed_style_keeps_its_overflow_cascade() {
    let c = inner(".x:hover { overflow: visible } .x:active { overflow: hidden }", "x");
    use lightningcss::properties::overflow::OverflowKeyword::{Hidden, Visible};
    assert_eq!(c.hover.expect("hover style").overflow.axes, [Visible; 2]);
    assert_eq!(c.active.expect("pressed style").overflow.axes, [Hidden; 2]);
}

#[test]
fn important_focus_overflow_wins_during_press() {
    let c = inner(".x:active { overflow: hidden } .x:focus { overflow: visible !important }", "x");
    use lightningcss::properties::overflow::OverflowKeyword::{Hidden, Visible};
    assert_eq!(c.active.expect("pressed style").overflow.axes, [Hidden; 2]);
    assert_eq!(c.active_focus.expect("focused pressed style").overflow.axes, [Visible; 2]);
}

#[test]
fn focus_visible_overflow_stays_in_the_pressed_cascade() {
    let c = inner(
        ".x { overflow: visible } .x:focus-visible { overflow: hidden } .x:active { box-shadow: 0 0 2px red }",
        "x",
    );
    use lightningcss::properties::overflow::OverflowKeyword::{Hidden, Visible};
    assert_eq!(c.active.expect("pressed style").overflow.axes, [Visible; 2]);
    assert_eq!(c.active_focus_visible.expect("visibly focused pressed style").overflow.axes, [Hidden; 2]);
}

#[test]
fn inline_style_vs_important() {
    let c = styles(
        ".x { padding-top: 1px; padding-left: 9px !important }",
        "",
        "x",
        Some("padding-top: 2px; padding-left: 3px"),
        WIDE,
    )
    .remove(&3)
    .unwrap();
    assert_eq!(c.base.padding.top, pxd(2.0));
    assert_eq!(c.base.padding.left, pxd(9.0));
}

#[test]
fn overflow_declaration_is_tracked_separately_from_its_initial_value() {
    assert!(!inner("", "x").overflow_cascade.declared);
    assert!(inner(".x { overflow: visible }", "x").overflow_cascade.declared);
    assert!(!inner(".x { overflow-x: hidden }", "x").overflow_cascade.declared);
    assert!(inner(".x { overflow-x: hidden; overflow-y: hidden }", "x").overflow_cascade.declared);
    let c = styles("", "", "x", Some("overflow: visible"), WIDE)
        .remove(&3)
        .unwrap();
    assert!(c.overflow_cascade.declared);

    let c = inner(":root { --svg-overflow: visible } .x { overflow: var(--svg-overflow) }", "x");
    assert!(c.overflow_cascade.declared);
    assert!(c.overflow.iter().all(|o| *o == lightningcss::properties::overflow::OverflowKeyword::Visible));

    assert!(!inner(".x { overflow: revert }", "x").overflow_cascade.declared);
    assert!(inner(":root { --svg-overflow: revert } .x { overflow: var(--svg-overflow) }", "x").overflow_cascade.declared);
    let c = inner(":root { --svg-overflow: revert } .x { overflow: var(--svg-overflow, visible) }", "x");
    assert!(c.overflow_cascade.declared);
    assert!(c.overflow.iter().all(|o| *o == lightningcss::properties::overflow::OverflowKeyword::Visible));
    assert!(!inner(".x { overflow: visible; overflow: revert }", "x").overflow_cascade.declared);
    assert!(inner(".x { overflow: revert; overflow: visible }", "x").overflow_cascade.declared);
    assert!(inner(".x { overflow: initial }", "x").overflow_cascade.declared);
    assert!(inner(".x { overflow: revert; all: initial }", "x").overflow_cascade.declared);
    assert!(!inner(".x { all: initial; overflow: revert }", "x").overflow_cascade.declared);
    assert!(!inner(".x { all: initial; overflow-x: revert }", "x").overflow_cascade.declared);

    for declaration in ["all: inherit", "overflow: inherit"] {
        let css = format!(".parent {{ overflow: hidden }} .child {{ {declaration} }}");
        let c = styles(&css, "parent", "child", None, WIDE).remove(&3).unwrap();
        assert!(c.overflow_cascade.declared, "{declaration}");
        assert!(
            c.overflow
                .iter()
                .all(|o| *o == lightningcss::properties::overflow::OverflowKeyword::Hidden),
            "{declaration}"
        );
    }
}

#[test]
fn vars_inherit_fallback_and_calc() {
    let css = ":root { --s: 0.25rem } .p { padding-bottom: calc(var(--s) * 4); margin-top: var(--missing, 3px) }";
    let c = inner(css, "p");
    assert_eq!(c.base.padding.bottom, pxd(16.0));
    assert_eq!(c.base.margin.top, pxl(3.0));
}

#[test]
fn registered_non_inherited_property_uses_initial() {
    let css = r#"
        @property --t { syntax: "*"; inherits: false; initial-value: 7px }
        .parent { --t: 20px; padding-top: var(--t) }
        .child { padding-top: var(--t) }
    "#;
    let s = styles(css, "parent", "child", None, WIDE);
    assert_eq!(s[&2].base.padding.top, pxd(20.0));
    assert_eq!(s[&3].base.padding.top, pxd(7.0));
}

#[test]
fn inherited_custom_properties_keep_their_declaring_elements_resolved_value() {
    // GitHub Desktop's app menu: the pane aliases `--background-color` to a variable whose own
    // resolution at `:root` already used the root `--background-color`. Re-resolving the inherited
    // chain in the pane makes a cycle and loses the menu background.
    let css = ":root { --background-color: white; --toolbar-active: var(--background-color); --menu-bg: var(--toolbar-active) } .menu { --background-color: var(--menu-bg); background: var(--background-color) }";
    let c = inner(css, "menu");
    assert_eq!(fill_color(&c.base.background), Some(gpui::white()));
}

#[test]
fn custom_properties_in_one_declaration_block_are_order_independent() {
    let c = inner(".x { background: var(--c); --c: white }", "x");
    assert_eq!(fill_color(&c.base.background), Some(gpui::white()));
}

#[test]
fn failed_custom_property_override_does_not_fall_back_to_the_parent_value() {
    let c = inner(":root { --x: red } .x { --x: var(--missing); background: var(--x, blue) }", "x");
    assert_eq!(fill_color(&c.base.background), rgb(0.0, 0.0, 1.0));
}

#[test]
fn custom_properties_resolve_forward_references_on_the_declaring_element() {
    let c = inner(".x { --a: var(--b); --b: white; background: var(--a) }", "x");
    assert_eq!(fill_color(&c.base.background), Some(gpui::white()));
}

#[test]
fn media_queries_follow_the_window() {
    let css = "@media (width >= 48rem) { .m { display: flex } }";
    let wide = styles(css, "", "m", None, WIDE).remove(&3).unwrap();
    let narrow = styles(
        css,
        "",
        "m",
        None,
        Env {
            width: 500.0,
            ..WIDE
        },
    )
    .remove(&3)
    .unwrap();
    assert_eq!(wide.disp, Disp::Flex);
    assert_eq!(narrow.disp, Disp::Block);
    assert_eq!(narrow.base.display, Some(Display::Block));
}

#[test]
fn hover_rules_become_state_styles() {
    let c = inner(".h { color: blue } .h:hover { background-color: red }", "h");
    assert!(c.base.background.is_none());
    let hover = c.hover.expect("hover style").style;
    assert!(hover.background.is_some());
    assert_eq!(
        hover.text.as_ref().unwrap().color,
        rgb(0.0, 0.0, 1.0),
        "hover style keeps base declarations"
    );
    assert!(c.focus.is_none());
}

#[test]
fn sibling_hover_makes_a_group() {
    // `#a:hover + #b` and `#c:hover ~ #d`: the trigger is a preceding sibling, not an
    // ancestor. The subject's group style keys to the trigger; hovering the subject
    // itself must not fold the sibling's rule into its own hover style.
    let sibling_styles = |css: &str, classes: &[&str]| -> IdMap<std::rc::Rc<Computed>> {
        let sheet = Stylesheet::parse(css).unwrap();
        let mut tree = Tree::default();
        let el = |id, class: &str| {
            Op::El(
                id,
                "div".into(),
                Props {
                    class: class.into(),
                    ..Default::default()
                },
            )
        };
        let mut ops: Vec<Op> = classes
            .iter()
            .enumerate()
            .map(|(i, c)| el(2 + i as u64, c))
            .collect();
        for id in 2..2 + classes.len() as u64 {
            ops.push(Op::Append(BODY, id));
        }
        for op in ops {
            tree.apply(op);
        }
        compute(&tree, &sheet, &WIDE, &|_| Some(0.5))
    };
    let blue = rgb(0.0, 0.0, 1.0);
    let red = rgb(1.0, 0.0, 0.0);

    let styles = sibling_styles(".b { color: blue } .a:hover + .b { color: red }", &["a", "b"]);
    let c = styles.get(&3).unwrap();
    assert_eq!(
        c.base.text.as_ref().unwrap().color,
        blue,
        "base keeps its own declarations"
    );
    let (group, style) = c.group.as_ref().expect("sibling hover group style");
    assert_eq!(*group, 2, "the group is the preceding sibling");
    assert_eq!(style.style.text.as_ref().unwrap().color, red);
    assert!(c.hover.is_none(), "hovering the subject must not trigger the sibling rule");

    let styles = sibling_styles(
        ".trigger:hover ~ .b { color: red }",
        &["trigger", "spacer", "b"],
    );
    let c = styles.get(&4).unwrap();
    let (group, style) = c.group.as_ref().expect("general-sibling hover group style");
    assert_eq!(*group, 2);
    assert_eq!(style.style.text.as_ref().unwrap().color, red);
}

#[test]
fn undefined_var_unsets_instead_of_falling_through() {
    // `background: var(--undefined)` is invalid at computed-value time: it behaves as
    // `unset` and cancels the earlier background instead of letting it through
    // (Desktop's diff context rows rely on this: `--diff-background-color` is undefined,
    // so context rows are transparent, not painted like deleted rows).
    let c = styles(
        ".a .b { background: var(--undefined-var) } .b { background-color: red }",
        "a",
        "b",
        None,
        WIDE,
    )
    .remove(&3)
    .map(std::rc::Rc::unwrap_or_clone)
    .unwrap();
    assert!(c.base.background.is_none(), "undefined var unsets the background");
}

#[test]
fn resize_is_kept_for_textarea_chrome() {
    use lightningcss::properties::ui::Resize;
    assert_eq!(inner(".x { resize: horizontal }", "x").resize, Some(Resize::Horizontal));
    assert_eq!(inner(".x { resize: none }", "x").resize, Some(Resize::None));
    assert_eq!(inner(".x { color: red }", "x").resize, None);
}

#[test]
fn all_unset_cancels_prior_declarations_but_not_later_ones() {
    let c = inner(
        ".x { background: red; padding: 2px; all: unset; margin-left: 4px }",
        "x",
    );
    assert!(c.base.background.is_none());
    assert!(c.base.padding.top.is_none());
    assert_eq!(c.base.margin.left, pxl(4.0));
}

#[test]
fn nesting_and_shorthands() {
    let css = ".n { padding: 1px 2px; .outer & { margin: auto } }";
    let c = styles(css, "outer", "n", None, WIDE).remove(&3).unwrap();
    assert_eq!(c.base.padding.top, pxd(1.0));
    assert_eq!(c.base.padding.right, pxd(2.0));
    assert_eq!(c.base.margin.left, Some(Length::Auto));
}

#[test]
fn substitute_handles_nesting_fallbacks_and_cycles() {
    use crate::css::cascade::substitute;
    let vars: HashMap<&str, &str> = HashMap::from([
        ("--a", "1px"),
        ("--b", "var(--a)"),
        ("--loop", "var(--loop)"),
    ]);
    let lookup = |n: &str| vars.get(n).copied();
    assert_eq!(
        substitute("calc(var(--b) + var(--x, var(--a)))", &lookup, 0).as_deref(),
        Some("calc(1px + 1px)")
    );
    assert_eq!(substitute("var(--x,)", &lookup, 0).as_deref(), Some(""));
    assert_eq!(substitute("var(--x)", &lookup, 0), None);
    assert_eq!(substitute("var(--loop)", &lookup, 0), None);
}

#[test]
fn selectors_the_matcher_cannot_handle_are_skipped() {
    let c = inner(
        ".x:nth-child(1 of .x) { color: red } .p:has(.x) .x { color: red } .x { color: blue }",
        "x",
    );
    assert_eq!(text_color(&c), rgb(0.0, 0.0, 1.0));
}

#[test]
fn auto_repeated_tracks_are_mapped() {
    use gpui::GridTrack as T;
    let c = inner(".g { display: grid; grid-template-columns: repeat(auto-fill, minmax(30px, 1fr)) }", "g");
    let track = T::MinMax(Box::new(T::Length(AbsoluteLength::Pixels(px(30.0)))), Box::new(T::Fr(1.0)));
    assert_eq!(c.base.grid_template_columns, Some(vec![T::RepeatAuto(false, vec![track.clone()])]));
    let c = inner(".g { display: grid; grid-template-columns: repeat(auto-fit, minmax(30px, 1fr)) }", "g");
    assert_eq!(c.base.grid_template_columns, Some(vec![T::RepeatAuto(true, vec![track])]));
}

#[test]
fn has_matches_children_descendants_and_siblings() {
    let color_of = |css: &str| text_color(&styles(css, "p", "c", None, WIDE)[&2]);
    let red = rgb(1.0, 0.0, 0.0);
    assert_eq!(color_of(".p:has(> .c) { color: red }"), red);
    assert_eq!(
        color_of(".p:has(.nope, .c) { color: red }"),
        red,
        "any argument may match"
    );
    assert_eq!(color_of("div:has(*[class=c]) { color: red }"), red);
    assert_eq!(color_of(".p:has(.nope) { color: red }"), None);
    assert_eq!(
        color_of(".p:has(+ .c) { color: red }"),
        None,
        ".c is a child, not a sibling"
    );
    // Arguments with more combinators (MUI's `:has(> .select ~ .adornment)`) anchor at the subject.
    let body = |css: &str| text_color(&styles(css, "p", "c", None, WIDE)[&BODY]);
    assert_eq!(body("body:has(> .p > .c) { color: red }"), red);
    assert_eq!(body("body:has(.p .c) { color: red }"), red);
    assert_eq!(body("body:has(> .c > .p) { color: red }"), None);
    assert_eq!(color_of(".p:has(> .c ~ .nope) { color: red }"), None);
}

#[test]
fn container_properties_are_accepted_and_container_rules_apply() {
    let c = inner(
        ".c { container-type: inline-size; padding-top: 1px } @container (width > 1px) { .c { padding-top: 9px } }",
        "c",
    );
    // A container's own rules query its ancestors, and it has none.
    assert_eq!(c.base.padding.top, pxd(1.0));
    // Size containment: content can't widen an inline-size container (shadcn's `@container/content` inset).
    assert_eq!(c.base.min_size.width, pxl(0.0));
}

#[test]
fn container_queries_use_the_window_size_before_layout() {
    // Tailwind's `@container/content`, `@2xl/content:hidden` and `@max-3xl/content:hidden`.
    let css = ".content { container: content / inline-size } @container content (width >= 42rem) { .a { display: none } } @container content (width < 48rem) { .b { display: none } }";
    let disp = |class| {
        styles(css, "content", class, None, WIDE)
            .remove(&3)
            .unwrap()
            .disp
    };
    assert_eq!(disp("a"), Disp::None);
    assert_eq!(disp("b"), Disp::Block);
}

/// After any change, the incremental restyle must equal a restyle from scratch.
#[test]
fn incremental_restyle_matches_full_restyle() {
    use crate::css::cascade::{Changes, StyleCache, restyle};
    let css = "
        .a { color: red } .a.on { color: blue }
        [data-open] .b { padding-top: 3px }
        .c:last-child { padding-left: 5px }
        .on + .c { padding-bottom: 2px }
        .p:has(.on) { margin-top: 7px }
        .p:has(.on) > .c { margin-right: 4px }
        .v { --x: 9px } .u { padding-right: var(--x) }
        .x { margin-left: 1px }
    ";
    let sheet = Stylesheet::parse(css).unwrap();
    let el = |id, class: &str| {
        Op::El(
            id,
            "div".into(),
            Props {
                class: class.into(),
                ..Default::default()
            },
        )
    };
    let mut tree = Tree::default();
    // body > p#2 > (a#3 > b#4, c#5, c#6), v#7 > u#8
    for op in [
        el(2, "p"),
        el(3, "a"),
        el(4, "b"),
        el(5, "c"),
        el(6, "c"),
        el(7, "v"),
        el(8, "u"),
    ] {
        tree.apply(op);
    }
    for (parent, child) in [(BODY, 2), (2, 3), (3, 4), (2, 5), (2, 6), (BODY, 7), (7, 8)] {
        tree.apply(Op::Append(parent, child));
    }
    let cache = StyleCache::default();
    let all = Changes {
        all: true,
        ..Default::default()
    };
    let mut styles = restyle(
        &tree,
        &sheet,
        &WIDE,
        &|_| Some(0.5),
        &cache,
        &IdMap::default(),
        IdMap::default(),
        &all,
    );
    let set = |class: &str, attrs: &[(&str, &str)]| Props {
        class: class.into(),
        attrs: attrs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        ..Default::default()
    };
    let steps: Vec<(Vec<Op>, Changes)> = vec![
        // A grandchild's class reaches its grandparent's other children through `.p:has(.on) > .c`.
        (
            vec![Op::Set(4, set("b on", &[]))],
            Changes {
                props: vec![4],
                ..Default::default()
            },
        ),
        (
            vec![Op::Set(4, set("b", &[]))],
            Changes {
                props: vec![4],
                ..Default::default()
            },
        ),
        // Own class: .a.on, and the ancestor's :has(.on).
        (
            vec![Op::Set(3, set("a on", &[]))],
            Changes {
                props: vec![3],
                ..Default::default()
            },
        ),
        // An ancestor attribute changes a descendant's match.
        (
            vec![Op::Set(2, set("p", &[("data-open", "")]))],
            Changes {
                props: vec![2],
                ..Default::default()
            },
        ),
        // A sibling's class reaches the next sibling (`+`); repeated ids, as a bulk commit sends.
        (
            vec![Op::Set(5, set("c on", &[]))],
            Changes {
                props: vec![5, 5],
                children: [2, 2].into_iter().collect(),
                ..Default::default()
            },
        ),
        // Removing the last child makes its sibling the last child.
        (
            vec![Op::Remove(2, 6)],
            Changes {
                children: [2].into_iter().collect(),
                gone: vec![6],
                ..Default::default()
            },
        ),
        // A subtree leaves, changes while out of the document, and comes back.
        (
            vec![Op::Detach(BODY, 7)],
            Changes {
                children: [BODY].into_iter().collect(),
                gone: vec![7, 8],
                ..Default::default()
            },
        ),
        (
            vec![Op::Set(8, set("u x", &[]))],
            Changes {
                props: vec![8],
                ..Default::default()
            },
        ),
        (
            vec![Op::Append(BODY, 7)],
            Changes {
                children: [BODY].into_iter().collect(),
                ..Default::default()
            },
        ),
        // A variable from an ancestor reaches a descendant through inheritance.
        (
            vec![Op::Set(7, set("", &[]))],
            Changes {
                props: vec![7],
                ..Default::default()
            },
        ),
    ];
    for (ops, changes) in steps {
        for op in ops {
            tree.apply(op);
        }
        styles = restyle(
            &tree,
            &sheet,
            &WIDE,
            &|_| Some(0.5),
            &cache,
            &IdMap::default(),
            styles,
            &changes,
        );
        let full = compute(&tree, &sheet, &WIDE, &|_| Some(0.5));
        assert_eq!(styles, full);
    }
}

/// Without sibling selectors only changed and attached nodes restyle; a node moved under another
/// ancestor still rematches descendant selectors below it.
#[test]
fn incremental_restyle_without_sibling_selectors() {
    use crate::css::cascade::{Changes, StyleCache, restyle};
    let sheet = Stylesheet::parse(".a .b { padding-top: 3px } .p > .b { margin-top: 1px }").unwrap();
    assert!(!sheet.reads_siblings);
    let el = |id, class: &str| {
        Op::El(
            id,
            "div".into(),
            Props {
                class: class.into(),
                ..Default::default()
            },
        )
    };
    let mut tree = Tree::default();
    // body > a#2 > x#3 > b#4, p#5 > b#6
    for op in [el(2, "a"), el(3, "x"), el(4, "b"), el(5, "p"), el(6, "b")] {
        tree.apply(op);
    }
    for (parent, child) in [(BODY, 2), (2, 3), (3, 4), (BODY, 5), (5, 6)] {
        tree.apply(Op::Append(parent, child));
    }
    let cache = StyleCache::default();
    let all = Changes {
        all: true,
        ..Default::default()
    };
    let mut styles = restyle(&tree, &sheet, &WIDE, &|_| Some(0.5), &cache, &IdMap::default(), IdMap::default(), &all);
    let steps: Vec<(Op, Changes)> = vec![
        // x (with b inside) moves from under .a to under .p: b loses `.a .b`.
        (
            Op::Append(5, 3),
            Changes {
                children: [5].into_iter().collect(),
                attached: vec![3],
                ..Default::default()
            },
        ),
        // A new b straight under .p.
        (el(7, "b"), Changes::default()),
        (
            Op::Insert(5, 7, 6),
            Changes {
                children: [5].into_iter().collect(),
                attached: vec![7],
                ..Default::default()
            },
        ),
        // Removing a sibling restyles nothing else.
        (
            Op::Remove(5, 6),
            Changes {
                children: [5].into_iter().collect(),
                gone: vec![6],
                ..Default::default()
            },
        ),
    ];
    for (op, changes) in steps {
        tree.apply(op);
        styles = restyle(&tree, &sheet, &WIDE, &|_| Some(0.5), &cache, &IdMap::default(), styles, &changes);
        assert_eq!(styles, compute(&tree, &sheet, &WIDE, &|_| Some(0.5)));
    }
}

#[test]
fn sr_only_clip_hides() {
    let c = inner(".sr-only { clip-path: inset(50%) }", "sr-only");
    assert_eq!(c.base.visibility, Some(gpui::Visibility::Hidden));
    assert_eq!(inner(".v { clip-path: none }", "v").base.visibility, None);
}

#[test]
fn container_queries_read_the_named_containers_size() {
    // Tailwind v4's `@container/main` and `@xl/main:grid-cols-2`.
    let css = r#"
      .main { container-type: inline-size; container-name: main; }
      @container main (width >= 36rem) { .x { color: red } }
      @container card (width >= 1px) { .x { background-color: red } }
    "#;
    let sheet = Stylesheet::parse(css).unwrap();
    let tree = tree("main", "x", None);
    let all = Changes {
        all: true,
        ..Default::default()
    };
    let at = |width: Option<f32>| {
        let sizes: IdMap<(f32, f32)> = width.map(|w| (2, (w, 100.0))).into_iter().collect();
        let cache = StyleCache::default();
        let out = restyle(
            &tree,
            &sheet,
            &WIDE,
            &|_| Some(0.5),
            &cache,
            &sizes,
            IdMap::default(),
            &all,
        );
        assert!(out[&2].container);
        // No container named `card`: that query never matches.
        assert!(out[&3].base.background.is_none());
        text_color(&out[&3])
    };
    assert_eq!(at(Some(600.0)), rgb(1.0, 0.0, 0.0));
    assert_ne!(at(Some(500.0)), rgb(1.0, 0.0, 0.0));
    // Before the first layout, the window (1024px) stands in.
    assert_eq!(at(None), rgb(1.0, 0.0, 0.0));
}

#[test]
fn checked_inputs_style_their_siblings() {
    let css = ".r:checked ~ span { color: #f00 }";
    let red = |checked: bool| {
        let mut tree = Tree::default();
        let attrs = if checked {
            HashMap::from([("checked".to_string(), String::new())])
        } else {
            HashMap::new()
        };
        let input = Props {
            class: "r".into(),
            attrs,
            ..Default::default()
        };
        for op in [
            Op::El(2, "input".into(), input),
            Op::El(3, "span".into(), Props::default()),
            Op::Append(BODY, 2),
            Op::Append(BODY, 3),
        ] {
            tree.apply(op);
        }
        let s = compute(&tree, &Stylesheet::parse(css).unwrap(), &WIDE, &|_| Some(0.5));
        text_color(&s[&3]) == rgb(1.0, 0.0, 0.0)
    };
    assert!(red(true));
    assert!(!red(false));
}

#[test]
fn indeterminate_controls_match_their_group_or_value_state() {
    let css = "input:indeterminate, progress:indeterminate { opacity: .5 }";
    let sheet = Stylesheet::parse(css).unwrap();
    assert!(sheet.has_indeterminate);
    let mut tree = Tree::default();
    let attrs = |entries: &[(&str, &str)]| entries.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let input = |entries: &[(&str, &str)]| Props { attrs: attrs(entries), ..Default::default() };
    tree.apply(Op::El(2, "form".into(), Props::default()));
    tree.apply(Op::Append(BODY, 2));
    tree.apply(Op::El(3, "input".into(), input(&[("type", "checkbox"), ("indeterminate", "")])));
    tree.apply(Op::Append(2, 3));
    tree.apply(Op::El(4, "input".into(), input(&[("type", "radio"), ("name", "unit-group")])));
    tree.apply(Op::Append(2, 4));
    tree.apply(Op::El(5, "input".into(), input(&[("type", "radio"), ("name", "unit-group")])));
    tree.apply(Op::Append(2, 5));
    tree.apply(Op::El(6, "input".into(), input(&[("type", "radio"), ("name", "checked-group"), ("checked", "")])));
    tree.apply(Op::Append(2, 6));
    tree.apply(Op::El(7, "input".into(), input(&[("type", "radio"), ("name", "checked-group")])));
    tree.apply(Op::Append(2, 7));
    tree.apply(Op::El(8, "progress".into(), Props::default()));
    tree.apply(Op::Append(2, 8));
    tree.apply(Op::El(9, "progress".into(), Props { value: Some("0.5".into()), ..Default::default() }));
    tree.apply(Op::Append(2, 9));

    let out = compute(&tree, &sheet, &WIDE, &|_| Some(0.5));
    let opacity = |id: u64| out[&id].base.opacity;
    assert_eq!(opacity(3), Some(0.5), "checkbox property state serialized by JS");
    assert_eq!(opacity(4), Some(0.5), "unchecked radio group");
    assert_eq!(opacity(5), Some(0.5), "unchecked radio group peer");
    assert_eq!(opacity(6), None, "a checked radio is not indeterminate");
    assert_eq!(opacity(7), None, "a radio group with a checked member is not indeterminate");
    assert_eq!(opacity(8), Some(0.5), "progress without a value attribute");
    assert_eq!(opacity(9), None, "progress with a value");
}

#[test]
fn pointer_events_none_inherits_and_auto_restores() {
    let s = styles(".o { pointer-events: none }", "o", "", None, WIDE);
    assert!(s[&2].no_pointer && s[&3].no_pointer, "inherited from the parent");
    let s = styles(".o { pointer-events: none } .c { pointer-events: auto }", "o", "c", None, WIDE);
    assert!(!s[&3].no_pointer);
}

#[test]
fn focus_visible_rules_apply_only_to_the_visible_focus_style() {
    let s = styles(".c:focus { opacity: .5 } .c:focus-visible { margin-left: 3px }", "", "c", None, WIDE);
    let c = &s[&3];
    let focus = &c.focus.as_deref().expect("a :focus style").style;
    assert_eq!(focus.opacity, Some(0.5));
    assert_eq!(focus.margin.left, None, ":focus-visible isn't plain focus");
    let visible = &c.focus_visible.as_deref().expect("a :focus-visible style").style;
    assert_eq!(visible.opacity, Some(0.5), "plain :focus rules hold too");
    assert!(visible.margin.left.is_some());
}

#[test]
fn only_hover_on_an_ancestor_can_make_a_group() {
    let css = r".a:hover { color: red } .group:hover .b { color: red } .c:is(:where(.group):hover *) { color: red }";
    let sheet = Stylesheet::parse(css).unwrap();
    // After the UA stylesheet's.
    let flags: Vec<(bool, bool)> = sheet.entries[sheet.entries.len() - 3..]
        .iter()
        .map(|e| (e.states != 0, e.ancestor_states != 0))
        .collect();
    assert_eq!(flags, [(true, false), (true, true), (true, true)]);
}

#[test]
fn app_region_marks_title_bar_parts() {
    // Electron's `-webkit-app-region` too; not inherited: the press decides by the innermost box.
    let css = ".bar { app-region: drag } .btn { -webkit-app-region: no-drag }";
    let s = styles(css, "bar", "btn", None, WIDE);
    assert_eq!(s[&2].app_region, Some(AppRegion::Drag));
    assert_eq!(s[&3].app_region, Some(AppRegion::NoDrag));
    let s = styles(css, "bar", "", None, WIDE);
    assert_eq!(s[&3].app_region, None);
}

#[test]
fn a_px_stop_elsewhere_does_not_drop_a_percent_hint() {
    use crate::css::props::{Lp, RawGradientItem, expand_hints};
    let red: Hsla = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }.into();
    let blue: Hsla = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 }.into();
    let lime: Hsla = Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 }.into();
    // The hint sits between two percent stops; the px stops after them must not drop it.
    // (Off the segment's midpoint, where the curve needs no sampled stops.)
    let stops = expand_hints(vec![
        RawGradientItem::Color(red, Some(Lp::Fraction(0.0))),
        RawGradientItem::Hint(Some(Lp::Fraction(0.125))),
        RawGradientItem::Color(blue, Some(Lp::Fraction(0.5))),
        RawGradientItem::Color(lime, Some(Lp::Px(100.0))),
        RawGradientItem::Color(red, Some(Lp::Px(200.0))),
    ]);
    // Five stops sampled into the hinted segment, plus the written stops around it.
    assert_eq!(stops.len(), 4 + 5, "{stops:?}");
    assert!(
        stops.iter().any(|s| s.1 == Some(Lp::Fraction(0.125))),
        "the midpoint lands at the hint: {stops:?}"
    );
    assert_eq!(stops[7].1, Some(Lp::Px(100.0)), "px stops keep their unit");
    assert_eq!(stops[8].1, Some(Lp::Px(200.0)));
    // And the mirror: a px hint between px stops survives a percent stop elsewhere.
    let stops = expand_hints(vec![
        RawGradientItem::Color(red, Some(Lp::Fraction(0.0))),
        RawGradientItem::Color(blue, Some(Lp::Px(0.0))),
        RawGradientItem::Hint(Some(Lp::Px(25.0))),
        RawGradientItem::Color(lime, Some(Lp::Px(100.0))),
    ]);
    assert_eq!(stops.len(), 3 + 5, "{stops:?}");
    assert!(stops.iter().any(|s| s.1 == Some(Lp::Px(25.0))), "the midpoint lands at the hint: {stops:?}");
}

#[test]
fn a_hint_between_stops_of_different_units_is_dropped() {
    use crate::css::props::{Lp, RawGradientItem, expand_hints};
    let red: Hsla = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }.into();
    let blue: Hsla = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 }.into();
    // The hint's midpoint needs the line's length to place between a percent and a px stop.
    let stops = expand_hints(vec![
        RawGradientItem::Color(red, Some(Lp::Fraction(0.0))),
        RawGradientItem::Hint(Some(Lp::Fraction(0.25))),
        RawGradientItem::Color(blue, Some(Lp::Px(100.0))),
    ]);
    assert_eq!(stops, vec![(red, Some(Lp::Fraction(0.0))), (blue, Some(Lp::Px(100.0)))]);
}

/// Tailwind's `supports-backdrop-filter:` variant asks with a `var()`, valid for a known property.
#[test]
fn supports_a_var_value_of_a_known_property() {
    let css = "@supports (backdrop-filter: var(--tw)) { .i { opacity: .5 } }
               @supports (not-a-property: var(--tw)) { .i { opacity: .25 } }";
    assert_eq!(inner(css, "i").base.opacity, Some(0.5));
}

/// `:has()` away from the subject compound: on an ancestor (shadcn's `has-[>x]:[&>input]:pt-3`),
/// inside `:is()` (Tailwind's `group-has-*`), and under `:not()` (the last of a button group).
#[test]
fn has_matches_on_ancestors_and_inside_other_pseudo_classes() {
    let inner_color = |css: &str| text_color(&styles(css, "p", "c", None, WIDE)[&3]);
    let red = rgb(1.0, 0.0, 0.0);
    assert_eq!(inner_color(".p:has(> .c) > .c { color: red }"), red);
    assert_eq!(inner_color(".p:has(> .nope) > .c { color: red }"), None);
    assert_eq!(inner_color(".c:is(:where(.p):has(.c) *) { color: red }"), red);
    assert_eq!(inner_color(".c:is(:where(.p):has(.nope) *) { color: red }"), None);
    assert_eq!(inner_color(".p > .c:not(:has(~ *)) { color: red }"), red, "no later sibling");
    assert_eq!(inner_color(".p > .c:not(:has(*)) { color: red }"), red, "no children");
}

#[test]
fn min_max_and_clamp_mix_percentages_and_lengths() {
    let width = |decl: &str| match inner(&format!(".w {{ width: {decl} }}"), "w").base.size.width {
        Some(Length::Definite(DefiniteLength::Expr(e))) => e,
        other => panic!("{decl}: {other:?}"),
    };
    let min = width("min(100%, 200px)");
    assert_eq!((min.eval(300.0), min.eval(100.0)), (200.0, 100.0));
    let clamp = width("clamp(10px, 50%, 200px)");
    assert_eq!((clamp.eval(10.0), clamp.eval(100.0), clamp.eval(1000.0)), (10.0, 50.0, 200.0));
    // Sums and factors distribute over them; a negative factor turns min into max.
    let sum = width("calc(min(100%, 200px) - 2rem)");
    assert_eq!((sum.eval(1000.0), sum.eval(100.0)), (168.0, 68.0));
    let grid = inner(".g { grid-template-columns: repeat(auto-fit, minmax(min(100%, 200px), 1fr)) }", "g");
    assert!(format!("{:?}", grid.base.grid_template_columns).contains("MinMax(Calc(calc["), "{:?}", grid.base.grid_template_columns);
    let neg = width("calc(100% - 2 * max(10%, 20px))");
    assert_eq!((neg.eval(100.0), neg.eval(1000.0)), (60.0, 800.0));
}

#[test]
fn form_fields_match_required_and_read_only() {
    let css = "input:required { margin-top: 1px } input:optional { margin-top: 2px } input:read-only { margin-left: 3px } input:read-write { margin-left: 4px }";
    let sheet = Stylesheet::parse(css).unwrap();
    let mut tree = Tree::default();
    for (id, attrs) in [(2, vec![("required", "true")]), (3, vec![("readonly", "true")])] {
        let attrs = attrs.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        tree.apply(Op::El(id, "input".into(), Props { attrs, ..Default::default() }));
        tree.apply(Op::Append(BODY, id));
    }
    let out = compute(&tree, &sheet, &WIDE, &|_| Some(0.5));
    let m = |id: u64| {
        let s = &out[&id].base.margin;
        (s.top, s.left)
    };
    let l = |p: f32| Some(Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(p)))));
    assert_eq!(m(2), (l(1.0), l(4.0)));
    assert_eq!(m(3), (l(2.0), l(3.0)));
}

#[test]
fn modal_dialogs_stay_fixed_when_an_author_class_positions_them() {
    let mut tree = Tree::default();
    let attrs = [("open".to_owned(), String::new())].into();
    tree.apply(Op::El(
        2,
        "dialog".into(),
        Props {
            class: "tooltip-host".into(),
            modal: true,
            attrs,
            ..Default::default()
        },
    ));
    tree.apply(Op::Append(BODY, 2));
    let sheet = Stylesheet::parse(".tooltip-host { position: relative }").unwrap();
    let out = compute(&tree, &sheet, &WIDE, &|_| Some(0.5));
    assert!(out[&2].fixed);
    assert_eq!(out[&2].base.position, Some(gpui::Position::Absolute));
}

#[test]
fn modal_dialogs_match_modal_and_carry_their_backdrop() {
    let mut tree = Tree::default();
    let dialog = |id, modal| {
        let attrs = [("open".to_owned(), String::new())].into();
        Op::El(id, "dialog".into(), Props { modal, attrs, ..Default::default() })
    };
    for op in [dialog(2, true), dialog(3, false), Op::Append(BODY, 2), Op::Append(BODY, 3)] {
        tree.apply(op);
    }
    let css = "dialog:modal { z-index: 5 } dialog:open { order: 2 } dialog::backdrop { background: blue }";
    let sheet = Stylesheet::parse(css).unwrap();
    let out = compute(&tree, &sheet, &WIDE, &|_| Some(0.5));
    assert_eq!((out[&2].z_index, out[&3].z_index), (Some(5), None));
    assert_eq!((out[&2].order, out[&3].order), (2, 2));
    let backdrop = out[&2].backdrop_box.as_ref().expect("::backdrop");
    assert_eq!(fill_color(&backdrop.base.background), rgb(0.0, 0.0, 1.0));
}

#[test]
fn webkit_scrollbar_styles_are_read_per_part() {
    let css = r#"
        .scroller::-webkit-scrollbar { width: 8px; height: 12px }
        .scroller::-webkit-scrollbar-thumb { background: #f00; border-radius: 4px }
        .scroller::-webkit-scrollbar-track { background-color: rgb(0, 255, 0) }
    "#;
    let c = inner(css, "scroller");
    let ws = c.webkit_scrollbar.as_deref().expect("webkit_scrollbar");
    assert_eq!(ws.width, Some(8.0));
    assert_eq!(ws.height, Some(12.0));
    assert_eq!(ws.thumb_radius, Some(4.0));
    let red: Rgba = ws.thumb.expect("thumb color").into();
    assert!(red.r > 0.9 && red.g < 0.1 && red.b < 0.1, "red thumb, got {red:?}");
    let green: Rgba = ws.track.expect("track color").into();
    assert!(green.g > 0.9 && green.r < 0.1 && green.b < 0.1, "green track, got {green:?}");
}

#[test]
fn webkit_scrollbar_is_per_element_and_absent_without_rules() {
    let css = r#".a::-webkit-scrollbar { width: 4px }"#;
    let a = inner(css, "a");
    assert_eq!(a.webkit_scrollbar.as_deref().unwrap().width, Some(4.0));
    assert_eq!(a.webkit_scrollbar.as_deref().unwrap().thumb, None);
    // No rule matched: no overrides at all.
    let none = inner(css, "b");
    assert!(none.webkit_scrollbar.is_none());
}
