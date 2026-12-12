use gpui::{SharedString, TextOverflow, TextStyleRefinement};
use lightningcss::properties::font::{
    AbsoluteFontSize, FontFamily, FontSize, FontVariantCaps, GenericFontFamily, RelativeFontSize,
};
use lightningcss::stylesheet::PrinterOptions;
use lightningcss::traits::ToCss;
use lightningcss::values::percentage::DimensionPercentage;

use super::Builder;
use super::Lp;

/// `font-variant-caps` as the OpenType features it turns on; `normal` is none.
pub(super) fn caps_features(caps: &FontVariantCaps) -> Vec<(String, u32)> {
    let tags: &[&str] = match caps {
        FontVariantCaps::Normal => &[],
        FontVariantCaps::SmallCaps => &["smcp"],
        FontVariantCaps::AllSmallCaps => &["c2sc", "smcp"],
        FontVariantCaps::PetiteCaps => &["pcap"],
        FontVariantCaps::AllPetiteCaps => &["c2pc", "pcap"],
        FontVariantCaps::Unicase => &["unic"],
        FontVariantCaps::TitlingCaps => &["titl"],
    };
    tags.iter().map(|tag| ((*tag).to_owned(), 1)).collect()
}

/// `font-variant-numeric` keywords as the OpenType features they turn on; `normal` is none.
pub(super) fn numeric_features(value: &str) -> Vec<(String, u32)> {
    let tag = |k: &str| match k {
        "lining-nums" => Some("lnum"),
        "oldstyle-nums" => Some("onum"),
        "proportional-nums" => Some("pnum"),
        "tabular-nums" => Some("tnum"),
        "diagonal-fractions" => Some("frac"),
        "stacked-fractions" => Some("afrc"),
        "ordinal" => Some("ordn"),
        "slashed-zero" => Some("zero"),
        _ => None,
    };
    value.split_whitespace().filter_map(tag).map(|t| (t.to_owned(), 1)).collect()
}

/// `font-feature-settings: "tnum", "liga" 0, "ss01" on` as (tag, value) pairs.
pub(super) fn feature_settings(value: &str) -> Vec<(String, u32)> {
    value
        .split(',')
        .filter_map(|part| {
            let mut words = part.split_whitespace();
            let tag = words.next()?.trim_matches(['"', '\'']);
            // OpenType tags are four characters; `normal` and anything malformed sets nothing.
            if tag.len() != 4 {
                return None;
            }
            let value = match words.next() {
                None | Some("on") => 1,
                Some("off") => 0,
                Some(n) => n.parse().ok()?,
            };
            Some((tag.to_owned(), value))
        })
        .collect()
}

impl Builder<'_> {
    pub(super) fn text(&mut self) -> &mut TextStyleRefinement {
        self.s.text.get_or_insert_with(Default::default)
    }

    /// `font-size` and `color` must be known before anything resolves `em` or `currentColor`.
    pub(super) fn truncation(&self, suffix: &'static str) -> TextOverflow {
        let suffix = SharedString::new_static(suffix);
        match self.ctx.rtl {
            true => TextOverflow::TruncateStart(suffix),
            false => TextOverflow::Truncate(suffix),
        }
    }

    pub(super) fn font_size(&self, size: &FontSize) -> Option<f32> {
        let parent = self.ctx.parent_font_px;
        Some(match size {
            FontSize::Length(DimensionPercentage::Percentage(p)) => parent * p.0,
            FontSize::Length(DimensionPercentage::Dimension(v)) => self.length_value(v, parent)?,
            FontSize::Length(l) => match self.lp(l)? {
                Lp::Px(p) => p,
                Lp::Fraction(f) => parent * f,
            },
            FontSize::Absolute(a) => match a {
                AbsoluteFontSize::XXSmall => 9.0,
                AbsoluteFontSize::XSmall => 10.0,
                AbsoluteFontSize::Small => 13.0,
                AbsoluteFontSize::Medium => 16.0,
                AbsoluteFontSize::Large => 18.0,
                AbsoluteFontSize::XLarge => 24.0,
                AbsoluteFontSize::XXLarge => 32.0,
                AbsoluteFontSize::XXXLarge => 48.0,
            },
            FontSize::Relative(RelativeFontSize::Smaller) => parent / 1.2,
            FontSize::Relative(RelativeFontSize::Larger) => parent * 1.2,
        })
    }

    /// The first installed family, and its `1ch` as a fraction of its size.
    pub(super) fn font_family(&self, families: &[FontFamily]) -> Option<(SharedString, f32)> {
        for f in families {
            let name = match f {
                FontFamily::Generic(g) => match g {
                    GenericFontFamily::SansSerif
                    | GenericFontFamily::SystemUI
                    | GenericFontFamily::UISansSerif
                    | GenericFontFamily::UIRounded => ".SystemUIFont".into(),
                    GenericFontFamily::Monospace | GenericFontFamily::UIMonospace => {
                        if cfg!(target_os = "linux") {
                            "DejaVu Sans Mono".into()
                        } else if cfg!(windows) {
                            "Consolas".into()
                        } else {
                            "Menlo".into()
                        }
                    }
                    GenericFontFamily::Serif | GenericFontFamily::UISerif => {
                        "Times New Roman".into()
                    }
                    _ => continue,
                },
                FontFamily::FamilyName(n) => {
                    let quoted = n
                        .to_css_string(PrinterOptions::default())
                        .unwrap_or_default();
                    match quoted.trim_matches(['"', '\'']) {
                        // Browsers' names for the platform UI font, first in Tailwind's default stack.
                        "-apple-system" | "BlinkMacSystemFont" => ".SystemUIFont".into(),
                        name => name.to_owned(),
                    }
                }
            };
            if let Some(ch) = (self.fonts)(&name) {
                return Some((SharedString::from(name), ch));
            }
        }
        None
    }
}
