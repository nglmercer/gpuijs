use super::*;

#[test]
fn zoom_scales_absolute_lengths_and_text_units() {
    let css = ".outer { zoom: 125%; width: 100px } .c { padding-left: 10px; margin-left: 1em }";
    let s = styles(css, "outer", "c", None, WIDE);
    assert_eq!(s[&2].base.size.width, pxl(125.0));
    assert_eq!(s[&3].base.padding.left, pxd(12.5));
    assert_eq!(s[&3].base.margin.left, Some(px(20.0).into()));
}

#[test]
fn hover_scale_becomes_a_state_style() {
    let c = inner(".t:hover { scale: 1.05 }", "t");
    assert_eq!(c.base.scale, None);
    assert_eq!(
        c.hover.expect("hover style").style.scale,
        Some(gpui::point(1.05, 1.05))
    );
}

#[test]
fn tailwind_hover_scale_in_a_fixed_translated_box() {
    let css = "@property --tw-scale-x { syntax: \"*\"; inherits: false; initial-value: 1 }
        @property --tw-scale-y { syntax: \"*\"; inherits: false; initial-value: 1 }
        .f { position: fixed; --tw-translate-x: -50%; translate: var(--tw-translate-x) var(--tw-translate-y); transition-property: all; transition-duration: 300ms; transition-delay: 100ms }
        @media (hover: hover) { .h:hover { --tw-scale-x: 105%; --tw-scale-y: 105%; scale: var(--tw-scale-x) var(--tw-scale-y) } }";
    let c = inner(css, "f h");
    assert_eq!(
        c.hover.expect("hover style").style.scale,
        Some(gpui::point(1.05, 1.05))
    );
}

#[test]
fn translate_from_property_and_transform() {
    let c = inner(".t { translate: -50% 4px }", "t");
    assert_eq!(
        c.base.translate,
        Some(gpui::point(
            DefiniteLength::Fraction(-0.5),
            pxd(4.0).unwrap()
        ))
    );
    let c = inner(
        ".t { transform: translateY(2px) translateX(1rem) translateY(3px) }",
        "t",
    );
    assert_eq!(
        c.base.translate,
        Some(gpui::point(pxd(16.0).unwrap(), pxd(5.0).unwrap()))
    );
}

#[test]
fn translate_after_rotate_moves_along_the_rotated_axes() {
    // sonner's spinner bars: the % translate needs the box size, so the renderer resolves it.
    let bar = inner(".b { transform: rotate(30deg) translate(146%) }", "b");
    assert!((bar.base.rotate.unwrap() - 30.0).abs() < 1e-4);
    assert_eq!(bar.base.translate, None);
    let after = bar.base.translate_after.expect("kept for the renderer");
    assert_eq!(
        (Some(after.x), Some(after.y)),
        (Some(DefiniteLength::Fraction(1.46)), pxd(0.0))
    );
    // In px it folds into the plain translate, rotated: 10px along a 90° turn points down.
    let px_after = inner(
        ".b { transform: translateX(2px) rotate(90deg) translateX(10px) }",
        "b",
    );
    let t = px_after.base.translate.expect("translate");
    assert_eq!(px_after.base.translate_after, None);
    let (
        DefiniteLength::Absolute(AbsoluteLength::Pixels(x)),
        DefiniteLength::Absolute(AbsoluteLength::Pixels(y)),
    ) = (t.x, t.y)
    else {
        panic!("px translate, got {t:?}");
    };
    assert!((f32::from(x) - 2.0).abs() < 1e-4 && (f32::from(y) - 10.0).abs() < 1e-4);
}

#[test]
fn matrix_transforms_decompose_to_the_renderer_transform() {
    let px_len = |l: DefiniteLength| match l {
        DefiniteLength::Absolute(AbsoluteLength::Pixels(p)) => f32::from(p),
        other => panic!("px length, got {other:?}"),
    };
    let t = inner(".m { transform: matrix(1, 0, 0, 1, 10, 20) }", "m");
    let translate = t.base.translate.expect("matrix translation");
    assert_eq!((px_len(translate.x), px_len(translate.y)), (10.0, 20.0));
    assert_eq!(t.base.translate_after, None);

    // rotate(30deg) and translate(10px, 0) as one matrix: the translation is the matrix's final
    // 10px offset, untransformed by its rotation.
    let r30 = 30.0_f32.to_radians();
    let (cos, sin) = (r30.cos(), r30.sin());
    let css = format!(".m {{ transform: matrix({cos}, {sin}, {}, {cos}, 10, 0) }}", -sin);
    let m = inner(&css, "m");
    assert!((m.base.rotate.unwrap() - 30.0).abs() < 1e-4);
    let translate = m.base.translate.expect("matrix translation");
    assert!((px_len(translate.x) - 10.0).abs() < 1e-4);
    assert!(px_len(translate.y).abs() < 1e-4);
    assert_eq!(m.base.translate_after, None);

    // Transform-list order decides whether a matrix's translation is scaled.
    let before = inner(".m { transform: matrix(1, 0, 0, 1, 10, 0) scale(2) }", "m");
    assert!((px_len(before.base.translate.unwrap().x) - 10.0).abs() < 1e-4);
    let after_scale = inner(".m { transform: scale(2) matrix(1, 0, 0, 1, 10, 0) }", "m");
    assert!((px_len(after_scale.base.translate.unwrap().x) - 20.0).abs() < 1e-4);

    // An arbitrary invertible matrix reconstructs its four linear coefficients from rotate,
    // skewX and scale in the renderer's order (rotate · skew · scale).
    let m = inner(".m { transform: matrix(2, 0.5, 1, 1.5, 0, 0) }", "m");
    let deg = m.base.rotate.unwrap().to_radians();
    let (sin, cos) = deg.sin_cos();
    let kx = m.base.skew.unwrap().x.to_radians().tan();
    let s = m.base.scale.unwrap();
    let a = [(cos) * s.x, (cos * kx - sin) * s.y, (sin) * s.x, (sin * kx + cos) * s.y];
    let want = [2.0, 1.0, 0.5, 1.5];
    for (got, want) in a.into_iter().zip(want) {
        assert!((got - want).abs() < 1e-4, "{got} != {want}");
    }
}

#[test]
fn a_keyframed_full_turn_keeps_its_winding() {
    let c = inner(
        "@keyframes spin { to { transform: rotate(360deg) } } .s { animation: spin 1s linear infinite }",
        "s",
    );
    let a = c.animation.expect("animation");
    let mut halfway = StyleRefinement::default();
    a.sample(&Look::of(&halfway), 0.5).unwrap().apply(&mut halfway);
    assert!((halfway.rotate.unwrap() - 180.0).abs() < 1e-3, "got {:?}", halfway.rotate);
}

#[test]
fn independent_rotation_turns_transform_translations() {
    let px_len = |l: DefiniteLength| match l {
        DefiniteLength::Absolute(AbsoluteLength::Pixels(p)) => f32::from(p),
        _ => f32::NAN,
    };
    for css in [
        ".a { rotate: 90deg; transform: translate(10px, 0) }",
        ".a { transform: translate(10px, 0); rotate: 90deg }",
    ] {
        let c = inner(css, "a");
        let t = c.base.translate.expect("translation");
        assert!(px_len(t.x).abs() < 1e-4, "x in {css}");
        assert!((px_len(t.y) - 10.0).abs() < 1e-4, "y in {css}");
    }

    // A percentage at the end stays in the rotated local axes for the renderer to resolve.
    let percent = inner(".a { rotate: 90deg; transform: translate(100%, 0) }", "a");
    assert_eq!(percent.base.translate, None);
    assert_eq!(
        percent.base.translate_after,
        Some(gpui::point(DefiniteLength::Fraction(1.0), pxd(0.0).unwrap()))
    );
}

#[test]
fn singular_independent_scale_collapses() {
    // scale: 0 must collapse the element even though the matrix has no exact decomposition.
    let zero = inner(".a { scale: 0 }", "a");
    assert_eq!(zero.base.scale, Some(gpui::point(0.0, 0.0)));
    let partial = inner(".a { rotate: 90deg; scale: 0 1 }", "a");
    assert_eq!(partial.base.scale, Some(gpui::point(0.0, 1.0)));
    assert!((partial.base.rotate.unwrap() - 90.0).abs() < 1e-4);
}

#[test]
fn independent_scale_folds_leading_percentage_translation() {
    // scale(2,1) before a leading translate(100%,0): the x percentage doubles exactly.
    let c = inner(".a { scale: 2 1; transform: translate(100%, 0) }", "a");
    assert_eq!(
        c.base.translate,
        Some(gpui::point(DefiniteLength::Fraction(2.0), pxd(0.0).unwrap()))
    );
    assert_eq!(c.base.translate_after, None);
}

#[test]
fn independent_full_turn_keeps_winding_with_scale() {
    // rotate: 360deg with a constant non-uniform scale must still spin halfway.
    let c = inner(
        "@keyframes rs { to { rotate: 360deg; scale: 2 1 } } .s { animation: rs 1s linear infinite }",
        "s",
    );
    let a = c.animation.expect("animation");
    let mut halfway = StyleRefinement::default();
    a.sample(&Look::of(&halfway), 0.5).unwrap().apply(&mut halfway);
    assert!(
        (halfway.rotate.unwrap_or(0.0) - 180.0).abs() < 1e-3,
        "got {:?}",
        halfway.rotate
    );
}

#[test]
fn negative_scale_reflects_over_the_right_axis() {
    // rotate: 30deg with scale: -1 1: recompose the renderer's rotate·skewX·scale and compare
    // with R30 · S(-1, 1); a wrongly restored angle reflects over the other axis.
    let c = inner(".a { rotate: 30deg; scale: -1 1 }", "a");
    let deg = c.base.rotate.unwrap_or(0.0).to_radians();
    let kx = c.base.skew.unwrap_or_default().x.to_radians().tan();
    let sc = c.base.scale.unwrap_or(gpui::point(1.0, 1.0));
    let (sin, cos) = deg.sin_cos();
    let got = [
        [cos * sc.x, (cos * kx - sin) * sc.y],
        [sin * sc.x, (sin * kx + cos) * sc.y],
    ];
    let r30 = 30f32.to_radians();
    let (s30, c30) = r30.sin_cos();
    let want = [[-c30, -s30], [-s30, c30]];
    for (got, want) in got.into_iter().flatten().zip(want.into_iter().flatten()) {
        assert!((got - want).abs() < 1e-4, "{got} != {want}");
    }
}

#[test]
fn keyframe_none_resets_rotation_and_scale() {
    // A translation-only matrix with `rotate: none; scale: none`: the frame overrides the base
    // transform's rotation and scale, interpolating them to zero and one.
    let c = inner(
        "@keyframes out { to { transform: matrix(1, 0, 0, 1, 10, 0); rotate: none; scale: none } } .a { transform: rotate(45deg) scale(2); animation: out 1s linear forwards }",
        "a",
    );
    let a = c.animation.expect("animation");
    let mut end = StyleRefinement::default();
    a.sample(&Look::of(&c.base), 1.0).unwrap().apply(&mut end);
    assert_eq!(end.rotate, Some(0.0));
    assert_eq!(end.scale, Some(gpui::point(1.0, 1.0)));
}

#[test]
fn rotate_and_scale_none_are_no_transform_at_all() {
    // `none` is the absence of a transform: no value, so no fixed containing block either.
    // A cascade overwriting a real value with `none` clears it, while an explicit zero or one
    // is a real (identity) transform.
    let none = inner(".a { rotate: none; scale: none }", "a");
    assert_eq!((none.base.rotate, none.base.scale), (None, None));
    let cleared = inner(".a { rotate: 30deg; rotate: none; scale: 2; scale: none }", "a");
    assert_eq!((cleared.base.rotate, cleared.base.scale), (None, None));
    let identity = inner(".a { rotate: 0deg; scale: 1 }", "a");
    assert_eq!(identity.base.rotate, Some(0.0));
    assert_eq!(identity.base.scale, Some(gpui::point(1.0, 1.0)));
}

#[test]
fn keyframes_can_return_rotate_and_scale_to_zero_and_one() {
    let c = inner(
        "@keyframes back { to { rotate: 0deg; scale: 1 } } .a { rotate: 45deg; scale: 2; animation: back 1s linear forwards }",
        "a",
    );
    let a = c.animation.expect("animation");
    let mut end = StyleRefinement::default();
    a.sample(&Look::of(&c.base), 1.0).unwrap().apply(&mut end);
    assert_eq!(end.rotate, Some(0.0));
    assert_eq!(end.scale, Some(gpui::point(1.0, 1.0)));
}

#[test]
fn winding_survives_a_nonuniform_transform_scale() {
    let c = inner(
        "@keyframes r { to { rotate: 360deg; transform: scale(2, 1) } } .s { animation: r 1s linear infinite }",
        "s",
    );
    let a = c.animation.expect("animation");
    let mut halfway = StyleRefinement::default();
    a.sample(&Look::of(&halfway), 0.5).unwrap().apply(&mut halfway);
    assert!(
        (halfway.rotate.unwrap_or(0.0) - 180.0).abs() < 1e-3,
        "got {:?}",
        halfway.rotate
    );
}

#[test]
fn independent_rotate_scale_and_transform_compose() {
    let scaled = inner(".a { transform: scale(2); scale: 3 }", "a");
    assert_eq!(scaled.base.scale, Some(gpui::point(6.0, 6.0)));
    let rotated = inner(".a { transform: rotate(20deg); rotate: 30deg }", "a");
    assert!((rotated.base.rotate.unwrap() - 50.0).abs() < 1e-4);

    // Composition is multiplicative, not last-wins, including when a matrix carries the transform's side.
    let matrix = inner(".a { scale: 3 2; transform: matrix(2, 0, 0, 4, 0, 0) }", "a");
    assert_eq!(matrix.base.scale, Some(gpui::point(6.0, 8.0)));

    // A full independent turn also keeps its winding for keyframes.
    let wound = inner(".a { rotate: 360deg }", "a");
    assert!((wound.base.rotate.unwrap() - 360.0).abs() < 1e-4);
}

#[test]
fn a_keyframe_can_animate_translate_to_zero() {
    let c = inner(
        "@keyframes out { to { translate: 0 0 } } .a { translate: 100px 0; animation: out 1s linear forwards }",
        "a",
    );
    let a = c.animation.expect("animation");
    let mut end = StyleRefinement::default();
    a.sample(&Look::of(&c.base), 1.0).unwrap().apply(&mut end);
    assert_eq!(
        end.translate,
        Some(gpui::point(pxd(0.0).unwrap(), pxd(0.0).unwrap()))
    );
}

#[test]
fn keyframe_transform_composes_with_the_translate_property() {
    // tw-animate-css's `enter` keyframe as `animate-in zoom-in-95 fade-in-0` plays it, over a
    // dialog centered by Tailwind v4's `translate` property (not by `transform`).
    let c = inner(
        "
        @keyframes enter { from { opacity: 0; transform: translate3d(0,0,0) scale3d(.95,.95,.95) rotate(0) } }
        .d { translate: -50% -50%; animation: enter .15s ease both; --tw-enter-opacity: 0; --tw-enter-scale: .95 }
        ",
        "d",
    );
    let a = c.animation.as_ref().expect("animation resolved");
    let look = |elapsed: f32| {
        let mut s = StyleRefinement::default();
        a.sample(&Look::of(&c.base), elapsed)
            .expect("runs at once")
            .apply(&mut s);
        s
    };
    let (from, to) = (look(0.0), look(1.0));
    let centered = gpui::point(
        DefiniteLength::Fraction(-0.5),
        DefiniteLength::Fraction(-0.5),
    );
    assert_eq!(
        from.translate,
        Some(centered),
        "the keyframe's zero translate must not replace the element's centering"
    );
    assert_eq!(from.scale, Some(gpui::point(0.95, 0.95)));
    assert_eq!(from.opacity, Some(0.0));
    assert_eq!(to.translate, Some(centered));
}

#[test]
fn keyframes_resolve_through_the_elements_variables() {
    // tw-animate-css: `.animate-in` runs `enter`, whose `from` reads variables set by other classes.
    let css = "
        @keyframes enter { from { opacity: var(--tw-enter-opacity, 1); transform: translate3d(0, var(--tw-enter-translate-y, 0), 0) scale3d(var(--tw-enter-scale, 1), var(--tw-enter-scale, 1), var(--tw-enter-scale, 1)) rotate(var(--tw-enter-rotate, 0)) } }
        .animate-in { animation: enter .2s ease-out 0s 1 normal both }
        .fade-in-0 { --tw-enter-opacity: 0 } .zoom-in-95 { --tw-enter-scale: .95 } .slide { --tw-enter-translate-y: -8px }
    ";
    let c = inner(css, "animate-in fade-in-0 zoom-in-95 slide");
    let a = c.animation.expect("animation");
    assert_eq!(
        (a.name.as_str(), a.duration, a.frames.len()),
        ("enter", 0.2, 1)
    );
    assert!(a.fill_backwards && a.fill_forwards);
    let mut start = StyleRefinement::default();
    a.sample(&Look::of(&start), 0.0).unwrap().apply(&mut start);
    assert_eq!(start.opacity, Some(0.0));
    assert_eq!(start.scale, Some(gpui::point(0.95, 0.95)));
    // `rotate(0)` and a zero translate are no-ops that compose with the element's own
    // `rotate`/`translate` properties, not values that replace them; a real translate stays.
    assert_eq!(start.rotate, None);
    assert_eq!(start.translate.map(|t| t.y), pxd(-8.0));
    assert!(
        inner(css, "fade-in-0").animation.is_none(),
        "no animation without animation-name"
    );
}

#[test]
fn rotate_scale_z_index_and_svg_paint() {
    let c = inner(
        ".r { rotate: 90deg; scale: .5 2; z-index: 50; fill: currentColor; stroke: none; color: #00f }",
        "r",
    );
    assert_eq!(c.base.rotate, Some(90.0));
    assert_eq!(c.base.scale, Some(gpui::point(0.5, 2.0)));
    assert_eq!(c.z_index, Some(50));
    assert_eq!(c.fill, Some(Paint::Color(rgb(0.0, 0.0, 1.0).unwrap())));
    assert_eq!(c.stroke, Some(Paint::None));
    let tick = ".t { background-image: url(data:image/png;base64,YWJj) }";
    assert!(inner(tick, "t").bg_image.is_some());
    // (Distinct selectors: lightningcss merges adjacent rules with the same one.)
    assert!(inner(&format!("{tick} div.t {{ appearance: none }}"), "t").bg_image.is_none());
    assert!(inner(&format!(".t {{ appearance: none }} div{tick}"), "t").bg_image.is_some());
    let link = inner(".u { text-underline-offset: 4px; text-decoration-line: underline }", "u");
    assert_eq!(link.base.text.and_then(|t| t.underline).and_then(|u| u.offset), Some(px(4.0)));
    let dense = inner(".d { grid-auto-flow: dense }", "d");
    assert_eq!(dense.base.grid_auto_flow, Some(gpui::GridAutoFlow::RowDense));
    let wrap = |v: &str| inner(&format!(".t {{ text-wrap: {v} }}"), "t").base.text.unwrap_or_default();
    assert_eq!((wrap("balance").balance, wrap("nowrap").white_space), (Some(true), Some(gpui::WhiteSpace::Nowrap)));
    let content = |v: &str| inner(&format!(".x::before {{ content: {v} }}"), "x").content;
    assert_eq!(content(r#""a" attr(data-x) " \\201C""#), None, "the element itself has no content");
    let css = r#".x::before { content: "(" counter(step, upper-roman) ") \201C" open-quote / "alt" }"#;
    let out = styles(css, "", "x", None, WIDE);
    let text = out[&crate::css::cascade::pseudo_id(3, crate::css::Pseudo::Before)].content.clone().unwrap();
    assert_eq!(text, "(\u{E000}counter step upper-roman\u{E001}) \u{201C}\u{201C}");
    let canvas = inner(".s { background-color: Canvas; color: CanvasText }", "s");
    assert_eq!((fill_color(&canvas.base.background), canvas.color), (Some(gpui::white()), gpui::black()));
    let k = inner(".k { transform: skew(10deg, 5deg) skewX(5deg) }", "k");
    // Combined skews don't add as angles: recompose the renderer's rotate·skewX·scale and
    // compare it with the two CSS skew matrices multiplied in transform-list order.
    let deg = k.base.rotate.unwrap_or(0.0).to_radians();
    let kx = k.base.skew.unwrap_or_default().x.to_radians().tan();
    let sc = k.base.scale.unwrap_or(gpui::point(1.0, 1.0));
    let (sin, cos) = deg.sin_cos();
    let got = [
        [cos * sc.x, (cos * kx - sin) * sc.y],
        [sin * sc.x, (sin * kx + cos) * sc.y],
    ];
    let (x1, y1, x2) = (10f32.to_radians().tan(), 5f32.to_radians().tan(), 5f32.to_radians().tan());
    let want = [[1.0, x1 + x2], [y1, y1 * x2 + 1.0]];
    for (got, want) in got.into_iter().flatten().zip(want.into_iter().flatten()) {
        assert!((got - want).abs() < 1e-4, "{got} != {want}");
    }
    let t = inner(".t { transform: rotate(45deg) scale(2) }", "t");
    assert!((t.base.rotate.unwrap() - 45.0).abs() < 1e-4);
    let scale = t.base.scale.unwrap();
    assert!((scale.x - 2.0).abs() < 1e-4 && (scale.y - 2.0).abs() < 1e-4);
}

#[test]
fn text_transform_inherits_and_line_clamp_applies() {
    use crate::css::props::TextCase;
    let s = styles(
        ".o { text-transform: capitalize } .c { -webkit-line-clamp: 2; display: -webkit-box }",
        "o",
        "c",
        None,
        WIDE,
    );
    assert_eq!(
        s[&3].case,
        TextCase::Capitalize,
        "inherited from the parent"
    );
    assert_eq!(
        TextCase::Capitalize.apply("hello  wide-world"),
        "Hello  Wide-world"
    );
    assert_eq!(s[&3].base.text.as_ref().and_then(|t| t.line_clamp), Some(2));
    assert!(s[&3].base.text.as_ref().is_some_and(|t| t.text_overflow.is_some()));
    assert_eq!(s[&3].disp, Disp::Block);
}

#[test]
fn tw_animate_css_minified_enter_animation() {
    // Verbatim from tw-animate-css as Tailwind emits it: `var()`s back to back, no spaces.
    let css = "
        .animate-in { animation: enter var(--tw-animation-duration,var(--tw-duration,.15s))var(--tw-ease,ease)var(--tw-animation-delay,0s)var(--tw-animation-iteration-count,1)var(--tw-animation-direction,normal)var(--tw-animation-fill-mode,none); }
        .fade-in-0 { --tw-enter-opacity: calc(0/100); --tw-enter-opacity: 0; }
        .zoom-in-95 { --tw-enter-scale: calc(95*1%); --tw-enter-scale: .95; }
        @keyframes enter { from {
            opacity: var(--tw-enter-opacity,1);
            transform: translate3d(var(--tw-enter-translate-x,0),var(--tw-enter-translate-y,0),0)scale3d(var(--tw-enter-scale,1),var(--tw-enter-scale,1),var(--tw-enter-scale,1))rotate(var(--tw-enter-rotate,0));
            filter: blur(var(--tw-enter-blur,0));
        } }
    ";
    let a = inner(css, "animate-in fade-in-0 zoom-in-95")
        .animation
        .expect("animation parses");
    assert_eq!((a.duration, a.iterations), (0.15, 1.0));
    let mut s = StyleRefinement::default();
    a.sample(&Look::of(&s), 0.0).unwrap().apply(&mut s);
    assert_eq!(
        (s.opacity, s.scale),
        (Some(0.0), Some(gpui::point(0.95, 0.95)))
    );
}

#[test]
fn translate_property_and_transform_translations_compose() {
    let both = inner(".a { translate: -50% 4px; transform: translateX(10px) translateY(2px) }", "a");
    assert_eq!(
        both.base.translate,
        Some(gpui::point(
            DefiniteLength::Calc(-0.5, px(10.0)),
            pxd(6.0).unwrap(),
        ))
    );
    assert_eq!(both.base.translate_px, None);

    // Declaration order does not matter: these are different properties, which CSS composes.
    let reverse = inner(".a { transform: translateX(10px) translateY(2px); translate: -50% 4px }", "a");
    assert_eq!(reverse.base.translate, both.base.translate);

    // A matrix's translation composes with the independent property too.
    let matrix = inner(".a { translate: 5px 6px; transform: matrix(1, 0, 0, 1, 10, 20) }", "a");
    assert_eq!(
        matrix.base.translate,
        Some(gpui::point(pxd(15.0).unwrap(), pxd(26.0).unwrap()))
    );

    // Cancelling parts are an explicit zero, which a keyframe can animate towards.
    let cancel = inner(".a { translate: 50% 10px; transform: translate(-50%, -10px) }", "a");
    assert_eq!(
        cancel.base.translate,
        Some(gpui::point(pxd(0.0).unwrap(), pxd(0.0).unwrap()))
    );

    // A rotated percentage translation remains separate: it is along the rotated axes, while the
    // independent translate stays final and axis-aligned.
    let rotated = inner(".a { translate: -50% 4px; transform: rotate(30deg) translate(146%) }", "a");
    assert_eq!(
        rotated.base.translate,
        Some(gpui::point(DefiniteLength::Fraction(-0.5), pxd(4.0).unwrap()))
    );
    assert_eq!(
        rotated.base.translate_after,
        Some(gpui::point(DefiniteLength::Fraction(1.46), pxd(0.0).unwrap()))
    );
}

#[test]
fn mixed_calc_translate_keeps_both_parts() {
    // shadcn's tooltip arrow: `translate-y-[calc(-50%-2px)]`.
    let c = inner(".a { translate: 0 calc(-50% - 2px) }", "a");
    assert_eq!(
        c.base.translate,
        Some(gpui::point(
            pxd(0.0).unwrap(),
            DefiniteLength::Calc(-0.5, px(-2.0)),
        ))
    );
    assert_eq!(c.base.translate_px, None);
    let plain = inner(".a { translate: 4px 50% }", "a");
    assert_eq!(plain.base.translate_px, None);
}

#[test]
fn transform_origin_keywords_lengths_and_percentages() {
    let origin = |v: &str| {
        inner(&format!(".a {{ transform-origin: {v} }}"), "a")
            .base
            .transform_origin
    };
    let f = DefiniteLength::Fraction;
    assert_eq!(
        origin("0 0"),
        Some(gpui::point(pxd(0.0).unwrap(), pxd(0.0).unwrap()))
    );
    assert_eq!(
        origin("100% 0"),
        Some(gpui::point(f(1.0), pxd(0.0).unwrap()))
    );
    assert_eq!(
        origin("center 0"),
        Some(gpui::point(f(0.5), pxd(0.0).unwrap()))
    );
    assert_eq!(origin("right bottom"), Some(gpui::point(f(1.0), f(1.0))));
    assert_eq!(origin("center"), None, "the default");
}
