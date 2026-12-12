use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    Hsla, Image, ImageFormat, ImageSource, Length, ObjectFit, Rgba, StyleRefinement, Styled,
    ImageObjectSize, StyledImage, img, point, px,
};

use crate::css::cascade::Computed;
use crate::css::warn_once;

/// A replaced element's natural size for what CSS leaves auto: both, or the other side at its ratio.
pub(super) fn natural_size(style: &mut StyleRefinement, (width, height): (f32, f32)) {
    let auto = |l: &Option<Length>| matches!(l, None | Some(Length::Auto));
    match (auto(&style.size.width), auto(&style.size.height)) {
        (true, true) => {
            style.size.width = Some(px(width).into());
            style.size.height = Some(px(height).into());
        }
        (false, false) => {}
        _ if height > 0.0 => style.aspect_ratio = Some(width / height),
        _ => {}
    }
}

/// A simple icon mask as a tinted image. This covers the common desktop/browser pattern of
/// painting an empty box with `background-color` and cutting an SVG glyph out of it with
/// `mask-image`; it is not general alpha compositing of the element's contents.
pub(super) fn mask_image(c: &Computed) -> Option<gpui::Img> {
    let (url, color) = c.mask_image.as_ref()?;
    let mut layer = img(css_mask_image(url, *color)?)
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .object_fit(ObjectFit::Contain)
        .object_position(point(0.5, 0.5));
    layer.style().corner_radii = c.base.corner_radii.clone();
    Some(layer)
}

/// A background image as a layer under the content, over the background color.
pub(super) fn bg_image(c: &Computed) -> Option<gpui::Img> {
    let (url, at) = c.bg_image.as_ref()?;
    let object_size = |axis: usize| match at.size[axis] {
        Some(crate::css::props::Lp::Px(v)) => ImageObjectSize::Px(px(v)),
        Some(crate::css::props::Lp::Fraction(f)) => ImageObjectSize::Fraction(f),
        None => ImageObjectSize::Auto,
    };
    let mut layer = img(css_image(url)?)
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .object_fit(at.fit)
        .object_position(point(at.at.0, at.at.1))
        .object_size([object_size(0), object_size(1)])
        .tiled(at.repeat);
    layer.style().corner_radii = c.base.corner_radii.clone();
    Some(layer)
}

/// A mask image, tinting inline SVG shapes with the element's background color. SVG fill is
/// inherited by paths that do not set their own, which matches the icon fonts/octicons masks this
/// is intended for.
fn css_mask_image(url: &str, color: Hsla) -> Option<ImageSource> {
    if !url.starts_with("data:image/svg+xml") {
        return css_image(url);
    }
    let (head, body) = url.strip_prefix("data:")?.split_once(',')?;
    let (base64, body) = match head.strip_suffix(";base64") {
        Some(_) => (true, body),
        None => (false, body),
    };
    let bytes = match base64 {
        true => decode_base64(body)?,
        false => percent_decode(body),
    };
    let mut svg = String::from_utf8(bytes).ok()?;
    let rgba = Rgba::from(color);
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut paint = format!(
        " fill=\"#{:02x}{:02x}{:02x}\"",
        channel(rgba.r),
        channel(rgba.g),
        channel(rgba.b)
    );
    if rgba.a < 1.0 {
        paint.push_str(&format!(" fill-opacity=\"{}\"", rgba.a));
    }
    if let Some(start) = svg.find("<svg")
        && let Some(end) = svg[start..].find('>')
    {
        svg.insert_str(start + end, &paint);
    }
    Some(ImageSource::from(Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        svg.into_bytes(),
    ))))
}

/// A local file URL as a filesystem path. JS passes `encodePathAsUrl()` values through unchanged
/// when they are already `file:` URLs, as Electron also accepts them.
pub(super) fn file_url_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let decoded = String::from_utf8(percent_decode(rest)).ok()?;
    #[cfg(windows)]
    {
        // A Windows file URL is `file:///C:/…`; its URL path's leading slash is not part of
        // the filesystem path. Forward slashes are valid Windows separators.
        let bytes = decoded.as_bytes();
        if bytes.len() >= 4
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
            && bytes[3] == b'/'
        {
            return Some(PathBuf::from(&decoded[1..]));
        }
    }
    Some(PathBuf::from(decoded))
}

/// An SVG image with a CSS percentage polygon baked into its markup as an SVG `clipPath`. gpui's
/// scene graph clips only rectangles and rounded rectangles, so clipping a replaced SVG before it
/// is rasterized covers the common split-image swatch case without renderer-specific masking.
pub(super) fn clipped_svg_image(url: &str, points: &[(f32, f32)]) -> Option<ImageSource> {
    let image = if url.starts_with("data:") {
        data_image(url)?
    } else {
        let path = file_url_path(url).or_else(|| css_asset(url))?;
        let bytes = std::fs::read(path).ok()?;
        if !bytes.windows(4).any(|w| w == b"<svg") {
            return None;
        }
        Arc::new(Image::from_bytes(ImageFormat::Svg, bytes))
    };
    if image.format != ImageFormat::Svg {
        return None;
    }
    let svg = String::from_utf8(image.bytes.clone()).ok()?;
    let svg = clip_svg_markup(&svg, points)?;
    Some(ImageSource::from(Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        svg.into_bytes(),
    ))))
}

fn xml_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    for quote in ['"', '\''] {
        let key = format!("{name}={quote}");
        if let Some(start) = tag.find(&key) {
            let start = start + key.len();
            let end = tag[start..].find(quote)? + start;
            return Some(&tag[start..end]);
        }
    }
    None
}

fn svg_size(tag: &str) -> Option<(f32, f32)> {
    let number = |name: &str| {
        xml_attr(tag, name)?
            .trim()
            .trim_end_matches("px")
            .parse::<f32>()
            .ok()
    };
    if let (Some(w), Some(h)) = (number("width"), number("height")) {
        return Some((w, h));
    }
    let view_box = xml_attr(tag, "viewBox")?;
    let values: Vec<f32> = view_box
        .split([',', ' '])
        .filter(|v| !v.is_empty())
        .filter_map(|v| v.parse().ok())
        .collect();
    match values.as_slice() {
        [_, _, w, h] => Some((*w, *h)),
        _ => None,
    }
}

fn clip_number(n: f32) -> String {
    let mut s = format!("{n:.3}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

/// `svg` with `points` (fractions of the image box) applied as a user-space clip path.
fn clip_svg_markup(svg: &str, points: &[(f32, f32)]) -> Option<String> {
    if points.len() < 3 {
        return None;
    }
    let svg_start = svg.find("<svg")?;
    let open_end = svg[svg_start..].find('>')? + svg_start;
    let tag = &svg[svg_start..=open_end];
    let (width, height) = svg_size(tag)?;
    let point_text = points
        .iter()
        .map(|(x, y)| format!("{},{}", clip_number(x * width), clip_number(y * height)))
        .collect::<Vec<_>>()
        .join(" ");
    let close = svg.rfind("</svg>")?;
    let mut out = String::with_capacity(svg.len() + 220);
    out.push_str(&svg[..=open_end]);
    out.push_str("<defs><clipPath id=\"gpuijs-clip\"><polygon points=\"");
    out.push_str(&point_text);
    out.push_str("\"/></clipPath></defs><g clip-path=\"url(#gpuijs-clip)\">");
    out.push_str(&svg[open_end + 1..close]);
    out.push_str("</g>");
    out.push_str(&svg[close..]);
    Some(out)
}

/// A CSS `url()` image: a `data:` URL's, or a file's (see `css_asset`).
pub(super) fn css_image(url: &str) -> Option<ImageSource> {
    match url.starts_with("data:") {
        true => data_image(url).map(ImageSource::from),
        false => css_asset(url).map(ImageSource::from),
    }
}

/// A `data:` URL's image, percent-encoded or base64; `None` (warned about) if gpui can't decode it.
pub(super) fn data_image(url: &str) -> Option<Arc<Image>> {
    let (head, body) = url.strip_prefix("data:")?.split_once(',')?;
    let (head, base64) = match head.strip_suffix(";base64") {
        Some(head) => (head, true),
        None => (head, false),
    };
    let mime = head.split(';').next().unwrap_or("").trim();
    let Some(format) = ImageFormat::from_mime_type(mime) else {
        warn_once(&format!("data: URL of type {mime}"));
        return None;
    };
    let bytes = match base64 {
        true => decode_base64(body)?,
        false => percent_decode(body),
    };
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

pub(super) fn percent_decode(text: &str) -> Vec<u8> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| std::str::from_utf8(b.get(i + 1..i + 3)?).ok()).flatten();
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    out
}

pub(super) fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let digits: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').map(value).collect::<Option<_>>()?;
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    for chunk in digits.chunks(4) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &d)| n | (d as u32) << (18 - 6 * i));
        out.extend_from_slice(&n.to_be_bytes()[1..chunk.len()]);
    }
    Some(out)
}

/// A CSS `url()` as a local file, as JS's `assetPath` resolves `<img src>`: root-relative URLs are
/// under the app's public/ dir (beside the packaged app's executable once built).
// shortcut: remote and `data:` URLs aren't loaded; JS downloads only `<img src>`.
pub(super) fn css_asset(url: &str) -> Option<PathBuf> {
    if let Some(file) = file_url_path(url) {
        return file.exists().then_some(file);
    }
    if url.contains("://") {
        warn_once("url() that is remote");
        return None;
    }
    let public = std::env::var_os("GPUIJS_PUBLIC")
        .map(PathBuf::from)
        .or_else(|| Some(std::env::current_exe().ok()?.parent()?.parent()?.join("Resources/public")))?;
    let file = public.join(url.trim_start_matches('/'));
    match file.exists() {
        true => Some(file),
        false => Some(PathBuf::from(url)).filter(|f| f.exists()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_urls_decode() {
        assert_eq!(decode_base64("aGk/Pw==").unwrap(), b"hi??");
        assert_eq!(decode_base64("YWJj").unwrap(), b"abc");
        // @tailwindcss/forms' checkbox tick.
        let tick = data_image("data:image/svg+xml,%3csvg viewBox='0 0 16 16' fill='white'%3e%3c/svg%3e").unwrap();
        assert_eq!(tick.format, gpui::ImageFormat::Svg);
        assert_eq!(tick.bytes, b"<svg viewBox='0 0 16 16' fill='white'></svg>");
        let png = data_image("data:image/png;base64,YWJj").unwrap();
        assert_eq!((png.format, png.bytes.as_slice()), (gpui::ImageFormat::Png, &b"abc"[..]));
        assert!(data_image("data:text/plain,hi").is_none());
    }

    #[test]
    fn clip_path_polygon_is_baked_into_svg_markup() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="228" height="120"><rect width="228" height="120"/></svg>"#;
        let clipped = clip_svg_markup(svg, &[(0.5, 0.0), (1.0, 0.0), (1.0, 1.0), (0.5, 1.0)]).unwrap();
        assert!(clipped.contains(r#"<polygon points="114,0 228,0 228,120 114,120"/>"#));
        assert!(clipped.contains(r#"<g clip-path="url(#gpuijs-clip)"><rect"#));
        assert!(clipped.ends_with("</g></svg>"));
    }

    #[test]
    fn file_urls_decode_to_local_paths() {
        assert_eq!(file_url_path("file:///tmp/a%20b.svg"), Some(std::path::PathBuf::from("/tmp/a b.svg")));
        assert_eq!(file_url_path("https://example.test/x.svg"), None);
    }

    #[test]
    fn css_file_urls_resolve_as_local_assets() {
        let file = std::env::temp_dir().join(format!("gpuijs-css-file-{}.png", std::process::id()));
        std::fs::write(&file, b"png").unwrap();
        let url_path = file.display().to_string().replace('\\', "/");
        let url = if cfg!(windows) && !url_path.starts_with('/') {
            format!("file:///{url_path}")
        } else {
            format!("file://{url_path}")
        };
        assert_eq!(css_asset(&url), Some(std::path::PathBuf::from(url_path)));
        let _ = std::fs::remove_file(file);
    }
}
