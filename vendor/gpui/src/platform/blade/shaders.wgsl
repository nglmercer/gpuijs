/* Functions useful for debugging:

// A heat map color for debugging (blue -> cyan -> green -> yellow -> red).
fn heat_map_color(value: f32, minValue: f32, maxValue: f32, position: vec2<f32>) -> vec4<f32> {
    // Normalize value to 0-1 range
    let t = clamp((value - minValue) / (maxValue - minValue), 0.0, 1.0);

    // Heat map color calculation
    let r = t * t;
    let g = 4.0 * t * (1.0 - t);
    let b = (1.0 - t) * (1.0 - t);
    let heat_color = vec3<f32>(r, g, b);

    // Create a checkerboard pattern (black and white)
    let sum = floor(position.x / 3) + floor(position.y / 3);
    let is_odd = fract(sum * 0.5); // 0.0 for even, 0.5 for odd
    let checker_value = is_odd * 2.0; // 0.0 for even, 1.0 for odd
    let checker_color = vec3<f32>(checker_value);

    // Determine if value is in range (1.0 if in range, 0.0 if out of range)
    let in_range = step(minValue, value) * step(value, maxValue);

    // Mix checkerboard and heat map based on whether value is in range
    let final_color = mix(checker_color, heat_color, in_range);

    return vec4<f32>(final_color, 1.0);
}

*/

fn color_brightness(color: vec3<f32>) -> f32 {
    // REC. 601 luminance coefficients for perceived brightness
    return dot(color, vec3<f32>(0.30, 0.59, 0.11));
}

fn light_on_dark_contrast(enhancedContrast: f32, color: vec3<f32>) -> f32 {
    let brightness = color_brightness(color);
    let multiplier = saturate(4.0 * (0.75 - brightness));
    return enhancedContrast * multiplier;
}

fn enhance_contrast(alpha: f32, k: f32) -> f32 {
    return alpha * (k + 1.0) / (alpha * k + 1.0);
}

fn apply_alpha_correction(a: f32, b: f32, g: vec4<f32>) -> f32 {
    let brightness_adjustment = g.x * b + g.y;
    let correction = brightness_adjustment * a + (g.z * b + g.w);
    return a + a * (1.0 - a) * correction;
}

fn apply_contrast_and_gamma_correction(sample: f32, color: vec3<f32>, enhanced_contrast_factor: f32, gamma_ratios: vec4<f32>) -> f32 {
    let enhanced_contrast = light_on_dark_contrast(enhanced_contrast_factor, color);
    let brightness = color_brightness(color);

    let contrasted = enhance_contrast(sample, enhanced_contrast);
    return apply_alpha_correction(contrasted, brightness, gamma_ratios);
}

struct GlobalParams {
    viewport_size: vec2<f32>,
    premultiplied_alpha: u32,
    pad: u32,
}

var<uniform> globals: GlobalParams;
var<uniform> gamma_ratios: vec4<f32>;
var<uniform> grayscale_enhanced_contrast: f32;
var t_sprite: texture_2d<f32>;
var s_sprite: sampler;

const M_PI_F: f32 = 3.1415926;
const GRAYSCALE_FACTORS: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

struct Bounds {
    origin: vec2<f32>,
    size: vec2<f32>,
}

struct Corners {
    top_left: f32,
    top_right: f32,
    bottom_right: f32,
    bottom_left: f32,
}

struct ContentMask {
    bounds: Bounds,
    corner_radii: Corners,
}

struct Edges {
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
}

struct Hsla {
    h: f32,
    s: f32,
    l: f32,
    a: f32,
}

struct LinearColorStop {
    color: Hsla,
    percentage: f32,
}

struct Background {
    // 0u is Solid
    // 1u is LinearGradient
    // 2u is PatternSlash
    tag: u32,
    // 0u is sRGB linear color
    // 1u is Oklab color
    color_space: u32,
    solid: Hsla,
    gradient_angle_or_pattern_height: f32,
    colors: array<LinearColorStop, 16>,
    stop_count: u32,
    repeat: f32,
}

struct AtlasTextureId {
    index: u32,
    kind: u32,
}

struct AtlasBounds {
    origin: vec2<i32>,
    size: vec2<i32>,
}

struct AtlasTile {
    texture_id: AtlasTextureId,
    tile_id: u32,
    padding: u32,
    bounds: AtlasBounds,
}

struct TransformationMatrix {
    rotation_scale: mat2x2<f32>,
    translation: vec2<f32>,
}

fn to_device_position_impl(position: vec2<f32>) -> vec4<f32> {
    let device_position = position / globals.viewport_size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    return vec4<f32>(device_position, 0.0, 1.0);
}

fn to_device_position(unit_vertex: vec2<f32>, bounds: Bounds) -> vec4<f32> {
    let position = unit_vertex * vec2<f32>(bounds.size) + bounds.origin;
    return to_device_position_impl(position);
}

fn to_device_position_transformed(unit_vertex: vec2<f32>, bounds: Bounds, transform: TransformationMatrix) -> vec4<f32> {
    let position = unit_vertex * vec2<f32>(bounds.size) + bounds.origin;
    //Note: Rust side stores it as row-major, so transposing here
    let transformed = transpose(transform.rotation_scale) * position + transform.translation;
    return to_device_position_impl(transformed);
}

fn to_tile_position(unit_vertex: vec2<f32>, tile: AtlasTile) -> vec2<f32> {
  let atlas_size = vec2<f32>(textureDimensions(t_sprite, 0));
  return (vec2<f32>(tile.bounds.origin) + unit_vertex * vec2<f32>(tile.bounds.size)) / atlas_size;
}

fn distance_from_clip_rect_impl(position: vec2<f32>, clip_bounds: Bounds) -> vec4<f32> {
    let tl = position - clip_bounds.origin;
    let br = clip_bounds.origin + clip_bounds.size - position;
    return vec4<f32>(tl.x, br.x, tl.y, br.y);
}

fn distance_from_clip_rect(unit_vertex: vec2<f32>, bounds: Bounds, clip_bounds: Bounds) -> vec4<f32> {
    let position = unit_vertex * vec2<f32>(bounds.size) + bounds.origin;
    return distance_from_clip_rect_impl(position, clip_bounds);
}

fn distance_from_clip_rect_transformed(unit_vertex: vec2<f32>, bounds: Bounds, clip_bounds: Bounds, transform: TransformationMatrix) -> vec4<f32> {
    let position = unit_vertex * vec2<f32>(bounds.size) + bounds.origin;
    let transformed = transpose(transform.rotation_scale) * position + transform.translation;
    return distance_from_clip_rect_impl(transformed, clip_bounds);
}

// https://gamedev.stackexchange.com/questions/92015/optimized-linear-to-srgb-glsl
fn srgb_to_linear(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    let lower = srgb / vec3<f32>(12.92);
    return select(higher, lower, cutoff);
}

fn srgb_to_linear_component(a: f32) -> f32 {
    let cutoff = a < 0.04045;
    let higher = pow((a + 0.055) / 1.055, 2.4);
    let lower = a / 12.92;
    return select(higher, lower, cutoff);
}

fn linear_to_srgb(linear: vec3<f32>) -> vec3<f32> {
    let cutoff = linear < vec3<f32>(0.0031308);
    let higher = vec3<f32>(1.055) * pow(linear, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    let lower = linear * vec3<f32>(12.92);
    return select(higher, lower, cutoff);
}

/// Convert a linear color to sRGBA space.
fn linear_to_srgba(color: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(linear_to_srgb(color.rgb), color.a);
}

/// Convert a sRGBA color to linear space.
fn srgba_to_linear(color: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(srgb_to_linear(color.rgb), color.a);
}

/// Hsla to linear RGBA conversion.
fn hsla_to_rgba(hsla: Hsla) -> vec4<f32> {
    let h = hsla.h * 6.0; // Now, it's an angle but scaled in [0, 6) range
    let s = hsla.s;
    let l = hsla.l;
    let a = hsla.a;

    let c = (1.0 - abs(2.0 * l - 1.0)) * s;
    let x = c * (1.0 - abs(h % 2.0 - 1.0));
    let m = l - c / 2.0;
    var color = vec3<f32>(m);

    if (h >= 0.0 && h < 1.0) {
        color.r += c;
        color.g += x;
    } else if (h >= 1.0 && h < 2.0) {
        color.r += x;
        color.g += c;
    } else if (h >= 2.0 && h < 3.0) {
        color.g += c;
        color.b += x;
    } else if (h >= 3.0 && h < 4.0) {
        color.g += x;
        color.b += c;
    } else if (h >= 4.0 && h < 5.0) {
        color.r += x;
        color.b += c;
    } else {
        color.r += c;
        color.b += x;
    }

    return vec4<f32>(color, a);
}

/// Convert a linear sRGB to Oklab space.
/// Reference: https://bottosson.github.io/posts/oklab/#converting-from-linear-srgb-to-oklab
fn linear_srgb_to_oklab(color: vec4<f32>) -> vec4<f32> {
	let l = 0.4122214708 * color.r + 0.5363325363 * color.g + 0.0514459929 * color.b;
	let m = 0.2119034982 * color.r + 0.6806995451 * color.g + 0.1073969566 * color.b;
	let s = 0.0883024619 * color.r + 0.2817188376 * color.g + 0.6299787005 * color.b;

	let l_ = pow(l, 1.0 / 3.0);
	let m_ = pow(m, 1.0 / 3.0);
	let s_ = pow(s, 1.0 / 3.0);

	return vec4<f32>(
		0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
		1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
		0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
		color.a
	);
}

/// Convert an Oklab color to linear sRGB space.
fn oklab_to_linear_srgb(color: vec4<f32>) -> vec4<f32> {
	let l_ = color.r + 0.3963377774 * color.g + 0.2158037573 * color.b;
	let m_ = color.r - 0.1055613458 * color.g - 0.0638541728 * color.b;
	let s_ = color.r - 0.0894841775 * color.g - 1.2914855480 * color.b;

	let l = l_ * l_ * l_;
	let m = m_ * m_ * m_;
	let s = s_ * s_ * s_;

	return vec4<f32>(
		4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
		-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
		-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
		color.a
	);
}

/// Convert a linear sRGB color to Oklch (L, C, h in turns).
fn linear_srgb_to_oklch(color: vec4<f32>) -> vec4<f32> {
    let lab = linear_srgb_to_oklab(color);
    let chroma = max(sqrt(lab.g * lab.g + lab.b * lab.b), 0.0);
    var hue = 0.0;
    if (chroma > 1e-6) {
        hue = atan2(lab.b, lab.g) / (2.0 * M_PI_F);
        if (hue < 0.0) {
            hue += 1.0;
        }
    }
    return vec4<f32>(lab.r, chroma, hue, color.a);
}

/// Convert an Oklch color (L, C, h in turns) to linear sRGB.
fn oklch_to_linear_srgb(color: vec4<f32>) -> vec4<f32> {
    let theta = color.b * 2.0 * M_PI_F;
    let lab = vec4<f32>(color.r, cos(theta) * color.g, sin(theta) * color.g, color.a);
    return oklab_to_linear_srgb(lab);
}

/// CSS Oklch interpolation: shorter-path hue, and a powerless (zero-chroma) end
/// does not drag the other's hue through the gray axis.
fn mix_oklch(color_a: vec4<f32>, color_b: vec4<f32>, s: f32) -> vec4<f32> {
    var ah = color_a.b;
    var bh = color_b.b;
    if (color_a.g <= 1e-6) {
        ah = bh;
    }
    if (color_b.g <= 1e-6) {
        bh = ah;
    }
    var dh = bh - ah;
    dh -= floor(dh + 0.5);
    let hue = fract(ah + dh * s + 1.0);
    return vec4<f32>(
        mix(color_a.r, color_b.r, s),
        mix(color_a.g, color_b.g, s),
        hue,
        mix(color_a.a, color_b.a, s)
    );
}

fn over(below: vec4<f32>, above: vec4<f32>) -> vec4<f32> {
    let alpha = above.a + below.a * (1.0 - above.a);
    let color = (above.rgb * above.a + below.rgb * below.a * (1.0 - above.a)) / alpha;
    return vec4<f32>(color, alpha);
}

// A standard gaussian function, used for weighting samples
fn gaussian(x: f32, sigma: f32) -> f32{
    return exp(-(x * x) / (2.0 * sigma * sigma)) / (sqrt(2.0 * M_PI_F) * sigma);
}

// This approximates the error function, needed for the gaussian integral
fn erf(v: vec2<f32>) -> vec2<f32> {
    let s = sign(v);
    let a = abs(v);
    let r1 = 1.0 + (0.278393 + (0.230389 + (0.000972 + 0.078108 * a) * a) * a) * a;
    let r2 = r1 * r1;
    return s - s / (r2 * r2);
}

fn blur_along_x(x: f32, y: f32, sigma: f32, corner: f32, half_size: vec2<f32>) -> f32 {
  let delta = min(half_size.y - corner - abs(y), 0.0);
  let curved = half_size.x - corner + sqrt(max(0.0, corner * corner - delta * delta));
  let integral = 0.5 + 0.5 * erf((x + vec2<f32>(-curved, curved)) * (sqrt(0.5) / sigma));
  return integral.y - integral.x;
}

// Selects corner radius based on quadrant.
// gpuijs patch: the content mask's coverage at a fragment — 1 inside, fading over its rounded
// corners, as metal's `mask_alpha`. Clipping to the rectangle itself happens in the vertex
// shader's clip distances; this adds the corners.
fn mask_alpha(position: vec2<f32>, mask: ContentMask) -> f32 {
    if (mask.corner_radii.top_left == 0.0 && mask.corner_radii.top_right == 0.0 &&
        mask.corner_radii.bottom_right == 0.0 && mask.corner_radii.bottom_left == 0.0) {
        return 1.0;
    }
    return saturate(0.5 - quad_sdf(position, mask.bounds, mask.corner_radii));
}

// Coverage applied to a fragment's color: the alpha always, the rgb only when the blend is
// premultiplied — under straight alpha the blender applies the alpha again, darkening twice.
fn mask_color(color: vec4<f32>, coverage: f32) -> vec4<f32> {
    let rgb_scale = select(1.0, coverage, globals.premultiplied_alpha != 0u);
    return vec4<f32>(color.rgb * rgb_scale, color.a * coverage);
}

fn pick_corner_radius(center_to_point: vec2<f32>, radii: Corners) -> f32 {
    if (center_to_point.x < 0.0) {
        if (center_to_point.y < 0.0) {
            return radii.top_left;
        } else {
            return radii.bottom_left;
        }
    } else {
        if (center_to_point.y < 0.0) {
            return radii.top_right;
        } else {
            return radii.bottom_right;
        }
    }
}

// Signed distance of the point to the quad's border - positive outside the
// border, and negative inside.
//
// See comments on similar code using `quad_sdf_impl` in `fs_quad` for
// explanation.
fn quad_sdf(point: vec2<f32>, bounds: Bounds, corner_radii: Corners) -> f32 {
    let half_size = bounds.size / 2.0;
    let center = bounds.origin + half_size;
    let center_to_point = point - center;
    let corner_radius = pick_corner_radius(center_to_point, corner_radii);
    let corner_to_point = abs(center_to_point) - half_size;
    let corner_center_to_point = corner_to_point + corner_radius;
    return quad_sdf_impl(corner_center_to_point, corner_radius);
}

fn quad_sdf_impl(corner_center_to_point: vec2<f32>, corner_radius: f32) -> f32 {
    if (corner_radius == 0.0) {
        // Fast path for unrounded corners.
        return max(corner_center_to_point.x, corner_center_to_point.y);
    } else {
        // Signed distance of the point from a quad that is inset by corner_radius.
        // It is negative inside this quad, and positive outside.
        let signed_distance_to_inset_quad =
            // 0 inside the inset quad, and positive outside.
            length(max(vec2<f32>(0.0), corner_center_to_point)) +
            // 0 outside the inset quad, and negative inside.
            min(0.0, max(corner_center_to_point.x, corner_center_to_point.y));

        return signed_distance_to_inset_quad - corner_radius;
    }
}

// Abstract away the final color transformation based on the
// target alpha compositing mode.
fn blend_color(color: vec4<f32>, alpha_factor: f32) -> vec4<f32> {
    let alpha = color.a * alpha_factor;
    let multiplier = select(1.0, alpha, globals.premultiplied_alpha != 0u);
    return vec4<f32>(color.rgb * multiplier, alpha);
}


struct GradientColor {
    solid: vec4<f32>,
    color0: vec4<f32>,
    color1: vec4<f32>,
}

fn prepare_gradient_color(tag: u32, color_space: u32,
    solid: Hsla, colors: array<LinearColorStop, 2>) -> GradientColor {
    var result = GradientColor();

    if (tag == 0u || tag == 2u) {
        result.solid = hsla_to_rgba(solid);
    } else if (tag == 1u) {
        // The hsla_to_rgba is returns a linear sRGB color
        result.color0 = hsla_to_rgba(colors[0].color);
        result.color1 = hsla_to_rgba(colors[1].color);

        // Prepare color space in vertex for avoid conversion
        // in fragment shader for performance reasons
        if (color_space == 0u) {
            // sRGB
            result.color0 = linear_to_srgba(result.color0);
            result.color1 = linear_to_srgba(result.color1);
        } else if (color_space == 1u) {
            // Oklab
            result.color0 = linear_srgb_to_oklab(result.color0);
            result.color1 = linear_srgb_to_oklab(result.color1);
        }
    }

    return result;
}

// gpuijs patch: the color at `t` (0 at the start of the gradient line, 1 at its end) between the
// gradient's stops, interpolated in its color space. Mirrors `gradient_color_at` in the metal shader.
fn gradient_color_at(background: Background, t0: f32) -> vec4<f32> {
    var t = t0;
    let n = clamp(background.stop_count, 2u, 16u);
    if (background.repeat > 0.0) {
        t = fract(t / background.repeat);
    }
    var i = 0u;
    while (i + 2u < n && t > background.colors[i + 1u].percentage) {
        i++;
    }
    let a = background.colors[i];
    let b = background.colors[i + 1u];
    let s = clamp((t - a.percentage) / max(b.percentage - a.percentage, 1e-6), 0.0, 1.0);
    let color_a = hsla_to_rgba(a.color);
    let color_b = hsla_to_rgba(b.color);
    if (background.color_space == 1u) {
        // hsla_to_rgba is gamma sRGB; Oklab/Oklch interpolation is defined over linear sRGB.
        let mixed = mix(
            linear_srgb_to_oklab(srgba_to_linear(color_a)),
            linear_srgb_to_oklab(srgba_to_linear(color_b)),
            s
        );
        return linear_to_srgba(oklab_to_linear_srgb(mixed));
    }
    if (background.color_space == 2u) {
        let mixed = mix_oklch(
            linear_srgb_to_oklch(srgba_to_linear(color_a)),
            linear_srgb_to_oklch(srgba_to_linear(color_b)),
            s
        );
        return linear_to_srgba(oklch_to_linear_srgb(mixed));
    }
    // Mixed in gamma sRGB, as CSS interpolates, and returned unconverted: solid fills reach the
    // blend the same way, and converting only gradients painted them darker.
    return mix(color_a, color_b, s);
}

fn gradient_color(background: Background, position: vec2<f32>, bounds: Bounds,
    solid_color: vec4<f32>, color0: vec4<f32>, color1: vec4<f32>) -> vec4<f32> {
    var background_color = vec4<f32>(0.0);

    switch (background.tag) {
        default: {
            return solid_color;
        }
        case 1u: {
            // gpuijs patch: the CSS gradient line, through the center at the angle (clockwise from
            // the top), as long as the box's projection onto it, so its ends touch the corners.
            let angle = background.gradient_angle_or_pattern_height;
            let radians = angle * M_PI_F / 180.0;
            let direction = vec2<f32>(sin(radians), -cos(radians));
            let half_size = bounds.size / 2.0;
            let center = bounds.origin + half_size;
            let line = abs(bounds.size.x * direction.x) + abs(bounds.size.y * direction.y);
            let t = dot(position - center, direction) / max(line, 1e-6) + 0.5;
            background_color = gradient_color_at(background, t);
        }
        // gpuijs patch: a radial gradient about the center, reaching the farthest corner as a circle
        // or as an ellipse with the box's proportions.
        case 3u: {
            let half_size = bounds.size / 2.0;
            let center = bounds.origin + half_size;
            let d = position - center;
            var t: f32;
            if (background.gradient_angle_or_pattern_height > 0.5) {
                t = length(d) / length(half_size);
            } else {
                t = length(d / half_size) / 1.41421356;
            }
            background_color = gradient_color_at(background, t);
        }
        // gpuijs patch: a conic gradient about the center.
        case 4u: {
            let center = bounds.origin + bounds.size / 2.0;
            let d = position - center;
            let turn = atan2(d.x, -d.y) / (2.0 * M_PI_F);
            let t = fract(turn - background.gradient_angle_or_pattern_height / 360.0);
            background_color = gradient_color_at(background, t);
        }
        case 2u: {
            let gradient_angle_or_pattern_height = background.gradient_angle_or_pattern_height;
            let pattern_width = (gradient_angle_or_pattern_height / 65535.0f) / 255.0f;
            let pattern_interval = (gradient_angle_or_pattern_height % 65535.0f) / 255.0f;
            let pattern_height = pattern_width + pattern_interval;
            let stripe_angle = M_PI_F / 4.0;
            let pattern_period = pattern_height * sin(stripe_angle);
            let rotation = mat2x2<f32>(
                cos(stripe_angle), -sin(stripe_angle),
                sin(stripe_angle), cos(stripe_angle)
            );
            let relative_position = position - bounds.origin;
            let rotated_point = rotation * relative_position;
            let pattern = rotated_point.x % pattern_period;
            let distance = min(pattern, pattern_period - pattern) - pattern_period * (pattern_width / pattern_height) /  2.0f;
            background_color = solid_color;
            background_color.a *= saturate(0.5 - distance);
        }
    }

    return background_color;
}

// --- quads --- //

struct Quad {
    order: u32,
    border_style: u32,
    bounds: Bounds,
    content_mask: ContentMask,
    background: Background,
    border_color: Hsla,
    corner_radii: Corners,
    border_widths: Edges,
}
var<storage, read> b_quads: array<Quad>;

struct QuadVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) border_color: vec4<f32>,
    @location(1) @interpolate(flat) quad_id: u32,
    // TODO: use `clip_distance` once Naga supports it
    @location(2) clip_distances: vec4<f32>,
    @location(3) @interpolate(flat) background_solid: vec4<f32>,
    @location(4) @interpolate(flat) background_color0: vec4<f32>,
    @location(5) @interpolate(flat) background_color1: vec4<f32>,
}

@vertex
fn vs_quad(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> QuadVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let quad = b_quads[instance_id];

    var out = QuadVarying();
    out.position = to_device_position(unit_vertex, quad.bounds);

    let gradient = prepare_gradient_color(
        quad.background.tag,
        quad.background.color_space,
        quad.background.solid,
        array<LinearColorStop, 2>(quad.background.colors[0], quad.background.colors[1])
    );
    out.background_solid = gradient.solid;
    out.background_color0 = gradient.color0;
    out.background_color1 = gradient.color1;
    out.border_color = hsla_to_rgba(quad.border_color);
    out.quad_id = instance_id;
    out.clip_distances = distance_from_clip_rect(unit_vertex, quad.bounds, quad.content_mask.bounds);
    return out;
}

@fragment
fn fs_quad(input: QuadVarying) -> @location(0) vec4<f32> {
    let color = fs_quad_impl(input);
    return mask_color(color, mask_alpha(input.position.xy, b_quads[input.quad_id].content_mask));
}

fn fs_quad_impl(input: QuadVarying) -> vec4<f32> {
    // Alpha clip first, since we don't have `clip_distance`.
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    // gpuijs patch: keep the sixteen gradient stops out of the per-fragment
    // solid fill path. Software Vulkan otherwise copies them for every pixel
    // of each window-sized background and modal scrim.
    var background_color = input.background_solid;
    if (b_quads[input.quad_id].background.tag != 0u) {
        background_color = gradient_color(b_quads[input.quad_id].background,
            input.position.xy, b_quads[input.quad_id].bounds,
            input.background_solid, input.background_color0, input.background_color1);
    }

    let quad = b_quads[input.quad_id];

    let unrounded = quad.corner_radii.top_left == 0.0 &&
        quad.corner_radii.bottom_left == 0.0 &&
        quad.corner_radii.top_right == 0.0 &&
        quad.corner_radii.bottom_right == 0.0;

    // Fast path when the quad is not rounded and doesn't have any border
    if (quad.border_widths.top == 0.0 &&
            quad.border_widths.left == 0.0 &&
            quad.border_widths.right == 0.0 &&
            quad.border_widths.bottom == 0.0 &&
            unrounded) {
        return blend_color(background_color, 1.0);
    }

    let size = quad.bounds.size;
    let half_size = size / 2.0;
    let point = input.position.xy - quad.bounds.origin;
    let center_to_point = point - half_size;

    // Signed distance field threshold for inclusion of pixels. 0.5 is the
    // minimum distance between the center of the pixel and the edge.
    let antialias_threshold = 0.5;

    // Radius of the nearest corner
    let corner_radius = pick_corner_radius(center_to_point, quad.corner_radii);

    // Width of the nearest borders
    let border = vec2<f32>(
        select(
            quad.border_widths.right,
            quad.border_widths.left,
            center_to_point.x < 0.0),
        select(
            quad.border_widths.bottom,
            quad.border_widths.top,
            center_to_point.y < 0.0));

    // 0-width borders are reduced so that `inner_sdf >= antialias_threshold`.
    // The purpose of this is to not draw antialiasing pixels in this case.
    let reduced_border =
        vec2<f32>(select(border.x, -antialias_threshold, border.x == 0.0),
                  select(border.y, -antialias_threshold, border.y == 0.0));

    // Vector from the corner of the quad bounds to the point, after mirroring
    // the point into the bottom right quadrant. Both components are <= 0.
    let corner_to_point = abs(center_to_point) - half_size;

    // Vector from the point to the center of the rounded corner's circle, also
    // mirrored into bottom right quadrant.
    let corner_center_to_point = corner_to_point + corner_radius;

    // Whether the nearest point on the border is rounded
    let is_near_rounded_corner =
            corner_center_to_point.x >= 0 &&
            corner_center_to_point.y >= 0;

    // Vector from straight border inner corner to point.
    let straight_border_inner_corner_to_point = corner_to_point + reduced_border;

    // Whether the point is beyond the inner edge of the straight border.
    let is_beyond_inner_straight_border =
            straight_border_inner_corner_to_point.x > 0 ||
            straight_border_inner_corner_to_point.y > 0;

    // Whether the point is far enough inside the quad, such that the pixels are
    // not affected by the straight border.
    let is_within_inner_straight_border =
        straight_border_inner_corner_to_point.x < -antialias_threshold &&
        straight_border_inner_corner_to_point.y < -antialias_threshold;

    // Fast path for points that must be part of the background.
    //
    // This could be optimized further for large rounded corners by including
    // points in an inscribed rectangle, or some other quick linear check.
    // However, that might negatively impact performance in the case of
    // reasonable sizes for rounded corners.
    if (is_within_inner_straight_border && !is_near_rounded_corner) {
        return blend_color(background_color, 1.0);
    }

    // Signed distance of the point to the outside edge of the quad's border. It
    // is positive outside this edge, and negative inside.
    let outer_sdf = quad_sdf_impl(corner_center_to_point, corner_radius);

    // Approximate signed distance of the point to the inside edge of the quad's
    // border. It is negative outside this edge (within the border), and
    // positive inside.
    //
    // This is not always an accurate signed distance:
    // * The rounded portions with varying border width use an approximation of
    //   nearest-point-on-ellipse.
    // * When it is quickly known to be outside the edge, -1.0 is used.
    var inner_sdf = 0.0;
    if (corner_center_to_point.x <= 0 || corner_center_to_point.y <= 0) {
        // Fast paths for straight borders.
        inner_sdf = -max(straight_border_inner_corner_to_point.x,
                         straight_border_inner_corner_to_point.y);
    } else if (is_beyond_inner_straight_border) {
        // Fast path for points that must be outside the inner edge.
        inner_sdf = -1.0;
    } else if (reduced_border.x == reduced_border.y) {
        // Fast path for circular inner edge.
        inner_sdf = -(outer_sdf + reduced_border.x);
    } else {
        let ellipse_radii = max(vec2<f32>(0.0), corner_radius - reduced_border);
        inner_sdf = quarter_ellipse_sdf(corner_center_to_point, ellipse_radii);
    }

    // Negative when inside the border
    let border_sdf = max(inner_sdf, outer_sdf);

    var color = background_color;
    if (border_sdf < antialias_threshold) {
        var border_color = input.border_color;

        // Dashed border logic when border_style == 1
        if (quad.border_style == 1) {
            // Position along the perimeter in "dash space", where each dash
            // period has length 1
            var t = 0.0;

            // Total number of dash periods, so that the dash spacing can be
            // adjusted to evenly divide it
            var max_t = 0.0;

            // Border width is proportional to dash size. This is the behavior
            // used by browsers, but also avoids dashes from different segments
            // overlapping when dash size is smaller than the border width.
            //
            // Dash pattern: (2 * border width) dash, (1 * border width) gap
            let dash_length_per_width = 2.0;
            let dash_gap_per_width = 1.0;
            let dash_period_per_width = dash_length_per_width + dash_gap_per_width;

            // Since the dash size is determined by border width, the density of
            // dashes varies. Multiplying a pixel distance by this returns a
            // position in dash space - it has units (dash period / pixels). So
            // a dash velocity of (1 / 10) is 1 dash every 10 pixels.
            var dash_velocity = 0.0;

            // Dividing this by the border width gives the dash velocity
            let dv_numerator = 1.0 / dash_period_per_width;

            if (unrounded) {
                // When corners aren't rounded, the dashes are separately laid
                // out on each straight line, rather than around the whole
                // perimeter. This way each line starts and ends with a dash.
                let is_horizontal =
                        corner_center_to_point.x <
                        corner_center_to_point.y;

                // When applying dashed borders to just some, not all, the sides.
                // The way we chose border widths above sometimes comes with a 0 width value.
                // So we choose again to avoid division by zero.
                // TODO: A better solution exists taking a look at the whole file.
                // this does not fix single dashed borders at the corners
                let dashed_border = vec2<f32>(
                        max(
                            quad.border_widths.bottom,
                            quad.border_widths.top,
                        ),
                        max(
                            quad.border_widths.right,
                            quad.border_widths.left,
                        )
                   );

                let border_width = select(dashed_border.y, dashed_border.x, is_horizontal);
                dash_velocity = dv_numerator / border_width;
                t = select(point.y, point.x, is_horizontal) * dash_velocity;
                max_t = select(size.y, size.x, is_horizontal) * dash_velocity;
            } else {
                // When corners are rounded, the dashes are laid out clockwise
                // around the whole perimeter.

                let r_tr = quad.corner_radii.top_right;
                let r_br = quad.corner_radii.bottom_right;
                let r_bl = quad.corner_radii.bottom_left;
                let r_tl = quad.corner_radii.top_left;

                let w_t = quad.border_widths.top;
                let w_r = quad.border_widths.right;
                let w_b = quad.border_widths.bottom;
                let w_l = quad.border_widths.left;

                // Straight side dash velocities
                let dv_t = select(dv_numerator / w_t, 0.0, w_t <= 0.0);
                let dv_r = select(dv_numerator / w_r, 0.0, w_r <= 0.0);
                let dv_b = select(dv_numerator / w_b, 0.0, w_b <= 0.0);
                let dv_l = select(dv_numerator / w_l, 0.0, w_l <= 0.0);

                // Straight side lengths in dash space
                let s_t = (size.x - r_tl - r_tr) * dv_t;
                let s_r = (size.y - r_tr - r_br) * dv_r;
                let s_b = (size.x - r_br - r_bl) * dv_b;
                let s_l = (size.y - r_bl - r_tl) * dv_l;

                let corner_dash_velocity_tr = corner_dash_velocity(dv_t, dv_r);
                let corner_dash_velocity_br = corner_dash_velocity(dv_b, dv_r);
                let corner_dash_velocity_bl = corner_dash_velocity(dv_b, dv_l);
                let corner_dash_velocity_tl = corner_dash_velocity(dv_t, dv_l);

                // Corner lengths in dash space
                let c_tr = r_tr * (M_PI_F / 2.0) * corner_dash_velocity_tr;
                let c_br = r_br * (M_PI_F / 2.0) * corner_dash_velocity_br;
                let c_bl = r_bl * (M_PI_F / 2.0) * corner_dash_velocity_bl;
                let c_tl = r_tl * (M_PI_F / 2.0) * corner_dash_velocity_tl;

                // Cumulative dash space upto each segment
                let upto_tr = s_t;
                let upto_r = upto_tr + c_tr;
                let upto_br = upto_r + s_r;
                let upto_b = upto_br + c_br;
                let upto_bl = upto_b + s_b;
                let upto_l = upto_bl + c_bl;
                let upto_tl = upto_l + s_l;
                max_t = upto_tl + c_tl;

                if (is_near_rounded_corner) {
                    let radians = atan2(corner_center_to_point.y,
                                        corner_center_to_point.x);
                    let corner_t = radians * corner_radius;

                    if (center_to_point.x >= 0.0) {
                        if (center_to_point.y < 0.0) {
                            dash_velocity = corner_dash_velocity_tr;
                            // Subtracted because radians is pi/2 to 0 when
                            // going clockwise around the top right corner,
                            // since the y axis has been flipped
                            t = upto_r - corner_t * dash_velocity;
                        } else {
                            dash_velocity = corner_dash_velocity_br;
                            // Added because radians is 0 to pi/2 when going
                            // clockwise around the bottom-right corner
                            t = upto_br + corner_t * dash_velocity;
                        }
                    } else {
                        if (center_to_point.y >= 0.0) {
                            dash_velocity = corner_dash_velocity_bl;
                            // Subtracted because radians is pi/2 to 0 when
                            // going clockwise around the bottom-left corner,
                            // since the x axis has been flipped
                            t = upto_l - corner_t * dash_velocity;
                        } else {
                            dash_velocity = corner_dash_velocity_tl;
                            // Added because radians is 0 to pi/2 when going
                            // clockwise around the top-left corner, since both
                            // axis were flipped
                            t = upto_tl + corner_t * dash_velocity;
                        }
                    }
                } else {
                    // Straight borders
                    let is_horizontal =
                            corner_center_to_point.x <
                            corner_center_to_point.y;
                    if (is_horizontal) {
                        if (center_to_point.y < 0.0) {
                            dash_velocity = dv_t;
                            t = (point.x - r_tl) * dash_velocity;
                        } else {
                            dash_velocity = dv_b;
                            t = upto_bl - (point.x - r_bl) * dash_velocity;
                        }
                    } else {
                        if (center_to_point.x < 0.0) {
                            dash_velocity = dv_l;
                            t = upto_tl - (point.y - r_tl) * dash_velocity;
                        } else {
                            dash_velocity = dv_r;
                            t = upto_r + (point.y - r_tr) * dash_velocity;
                        }
                    }
                }
            }

            let dash_length = dash_length_per_width / dash_period_per_width;
            let desired_dash_gap = dash_gap_per_width / dash_period_per_width;

            // Straight borders should start and end with a dash, so max_t is
            // reduced to cause this.
            max_t -= select(0.0, dash_length, unrounded);
            if (max_t >= 1.0) {
                // Adjust dash gap to evenly divide max_t.
                let dash_count = floor(max_t);
                let dash_period = max_t / dash_count;
                border_color.a *= dash_alpha(
                    t,
                    dash_period,
                    dash_length,
                    dash_velocity,
                    antialias_threshold);
            } else if (unrounded) {
                // When there isn't enough space for the full gap between the
                // two start / end dashes of a straight border, reduce gap to
                // make them fit.
                let dash_gap = max_t - dash_length;
                if (dash_gap > 0.0) {
                    let dash_period = dash_length + dash_gap;
                    border_color.a *= dash_alpha(
                        t,
                        dash_period,
                        dash_length,
                        dash_velocity,
                        antialias_threshold);
                }
            }
        }

        // Blend the border on top of the background and then linearly interpolate
        // between the two as we slide inside the background.
        let blended_border = over(background_color, border_color);
        color = mix(background_color, blended_border,
                    saturate(antialias_threshold - inner_sdf));
    }

    return blend_color(color, saturate(antialias_threshold - outer_sdf));
}

// Returns the dash velocity of a corner given the dash velocity of the two
// sides, by returning the slower velocity (larger dashes).
//
// Since 0 is used for dash velocity when the border width is 0 (instead of
// +inf), this returns the other dash velocity in that case.
//
// An alternative to this might be to appropriately interpolate the dash
// velocity around the corner, but that seems overcomplicated.
fn corner_dash_velocity(dv1: f32, dv2: f32) -> f32 {
    if (dv1 == 0.0) {
        return dv2;
    } else if (dv2 == 0.0) {
        return dv1;
    } else {
        return min(dv1, dv2);
    }
}

// Returns alpha used to render antialiased dashes.
// `t` is within the dash when `fmod(t, period) < length`.
fn dash_alpha(t: f32, period: f32, length: f32, dash_velocity: f32, antialias_threshold: f32) -> f32 {
    let half_period = period / 2;
    let half_length = length / 2;
    // Value in [-half_period, half_period].
    // The dash is in [-half_length, half_length].
    let centered = fmod(t + half_period - half_length, period) - half_period;
    // Signed distance for the dash, negative values are inside the dash.
    let signed_distance = abs(centered) - half_length;
    // Antialiased alpha based on the signed distance.
    return saturate(antialias_threshold - signed_distance / dash_velocity);
}

// This approximates distance to the nearest point to a quarter ellipse in a way
// that is sufficient for anti-aliasing when the ellipse is not very eccentric.
// The components of `point` are expected to be positive.
//
// Negative on the outside and positive on the inside.
fn quarter_ellipse_sdf(point: vec2<f32>, radii: vec2<f32>) -> f32 {
    // Scale the space to treat the ellipse like a unit circle.
    let circle_vec = point / radii;
    let unit_circle_sdf = length(circle_vec) - 1.0;
    // Approximate up-scaling of the length by using the average of the radii.
    //
    // TODO: A better solution would be to use the gradient of the implicit
    // function for an ellipse to approximate a scaling factor.
    return unit_circle_sdf * (radii.x + radii.y) * -0.5;
}

// Modulus that has the same sign as `a`.
fn fmod(a: f32, b: f32) -> f32 {
    return a - b * trunc(a / b);
}

// --- shadows --- //

struct Shadow {
    order: u32,
    blur_radius: f32,
    bounds: Bounds,
    corner_radii: Corners,
    content_mask: ContentMask,
    color: Hsla,
    inset: u32,
    clip_bounds: Bounds,
    clip_radii: Corners,
}
var<storage, read> b_shadows: array<Shadow>;

struct ShadowVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) shadow_id: u32,
    //TODO: use `clip_distance` once Naga supports it
    @location(3) clip_distances: vec4<f32>,
}

@vertex
fn vs_shadow(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> ShadowVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    var shadow = b_shadows[instance_id];

    let margin = 3.0 * shadow.blur_radius;
    if (shadow.inset != 0u) {
        // An inset shadow shades the clip box around the blurred hole: the primitive must cover
        // the clip box, not the hole (with blur 0 the hole is all of it, and nothing would draw).
        shadow.bounds = shadow.clip_bounds;
    } else {
        // Set the bounds of the shadow and adjust its size based on the shadow's
        // spread radius to achieve the spreading effect
        shadow.bounds.origin -= vec2<f32>(margin);
        shadow.bounds.size += 2.0 * vec2<f32>(margin);
    }

    var out = ShadowVarying();
    out.position = to_device_position(unit_vertex, shadow.bounds);
    out.color = hsla_to_rgba(shadow.color);
    out.shadow_id = instance_id;
    out.clip_distances = distance_from_clip_rect(unit_vertex, shadow.bounds, shadow.content_mask.bounds);
    return out;
}

@fragment
fn fs_shadow(input: ShadowVarying) -> @location(0) vec4<f32> {
    let color = fs_shadow_impl(input);
    return mask_color(color, mask_alpha(input.position.xy, b_shadows[input.shadow_id].content_mask));
}

fn fs_shadow_impl(input: ShadowVarying) -> vec4<f32> {
    // Alpha clip first, since we don't have `clip_distance`.
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let shadow = b_shadows[input.shadow_id];
    let half_size = shadow.bounds.size / 2.0;
    let center = shadow.bounds.origin + half_size;
    let center_to_point = input.position.xy - center;

    let corner_radius = pick_corner_radius(center_to_point, shadow.corner_radii);

    var alpha: f32;
    if (shadow.blur_radius == 0.0) {
        // gpuijs patch: an unblurred shadow is a crisp copy of the box (the gaussian loop is
        // degenerate at sigma 0).
        let distance = quad_sdf(input.position.xy, shadow.bounds, shadow.corner_radii);
        alpha = saturate(0.5 - distance);
    } else {
        // The signal is only non-zero in a limited range, so don't waste samples
        let low = center_to_point.y - half_size.y;
        let high = center_to_point.y + half_size.y;
        let start = clamp(-3.0 * shadow.blur_radius, low, high);
        let end = clamp(3.0 * shadow.blur_radius, low, high);

        // Accumulate samples (we can get away with surprisingly few samples)
        let step = (end - start) / 4.0;
        var y = start + step * 0.5;
        alpha = 0.0;
        for (var i = 0; i < 4; i += 1) {
            let blur = blur_along_x(center_to_point.x, center_to_point.y - y,
                shadow.blur_radius, corner_radius, half_size);
            alpha +=  blur * gaussian(y, shadow.blur_radius) * step;
            y += step;
        }
    }

    // gpuijs patch: inset, the padding box is shaded wherever the blurred hole doesn't cover.
    if (shadow.inset != 0u) {
        let clip_distance = quad_sdf(input.position.xy, shadow.clip_bounds, shadow.clip_radii);
        alpha = saturate(0.5 - clip_distance) * (1.0 - alpha);
    }

    return blend_color(input.color, alpha);
}

// --- path rasterization --- //

struct PathRasterizationVertex {
    xy_position: vec2<f32>,
    st_position: vec2<f32>,
    color: Background,
    bounds: Bounds,
}

var<storage, read> b_path_vertices: array<PathRasterizationVertex>;

struct PathRasterizationVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) st_position: vec2<f32>,
    @location(1) vertex_id: u32,
    //TODO: use `clip_distance` once Naga supports it
    @location(3) clip_distances: vec4<f32>,
}

@vertex
fn vs_path_rasterization(@builtin(vertex_index) vertex_id: u32) -> PathRasterizationVarying {
    let v = b_path_vertices[vertex_id];

    var out = PathRasterizationVarying();
    out.position = to_device_position_impl(v.xy_position);
    out.st_position = v.st_position;
    out.vertex_id = vertex_id;
    out.clip_distances = distance_from_clip_rect_impl(v.xy_position, v.bounds);
    return out;
}

@fragment
fn fs_path_rasterization(input: PathRasterizationVarying) -> @location(0) vec4<f32> {
    let dx = dpdx(input.st_position);
    let dy = dpdy(input.st_position);
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let v = b_path_vertices[input.vertex_id];
    let background = v.color;
    let bounds = v.bounds;

    var alpha: f32;
    if (length(vec2<f32>(dx.x, dy.x)) < 0.001) {
        // If the gradient is too small, return a solid color.
        alpha = 1.0;
    } else {
        let gradient = 2.0 * input.st_position.xx * vec2<f32>(dx.x, dy.x) - vec2<f32>(dx.y, dy.y);
        let f = input.st_position.x * input.st_position.x - input.st_position.y;
        let distance = f / length(gradient);
        alpha = saturate(0.5 - distance);
    }
    let gradient_color = prepare_gradient_color(
        background.tag,
        background.color_space,
        background.solid,
        array<LinearColorStop, 2>(background.colors[0], background.colors[1]),
    );
    let color = gradient_color(background, input.position.xy, bounds,
        gradient_color.solid, gradient_color.color0, gradient_color.color1);
    return vec4<f32>(color.rgb * color.a * alpha, color.a * alpha);
}

// --- paths --- //

struct PathSprite {
    bounds: Bounds,
}
var<storage, read> b_path_sprites: array<PathSprite>;

struct PathVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) texture_coords: vec2<f32>,
}

@vertex
fn vs_path(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> PathVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let sprite = b_path_sprites[instance_id];
    // Don't apply content mask because it was already accounted for when rasterizing the path.
    let device_position = to_device_position(unit_vertex, sprite.bounds);
    // For screen-space intermediate texture, convert screen position to texture coordinates
    let screen_position = sprite.bounds.origin + unit_vertex * sprite.bounds.size;
    let texture_coords = screen_position / globals.viewport_size;

    var out = PathVarying();
    out.position = device_position;
    out.texture_coords = texture_coords;

    return out;
}

@fragment
fn fs_path(input: PathVarying) -> @location(0) vec4<f32> {
    let sample = textureSample(t_sprite, s_sprite, input.texture_coords);
    return sample;
}

// --- underlines --- //

struct Underline {
    order: u32,
    pad: u32,
    bounds: Bounds,
    content_mask: ContentMask,
    color: Hsla,
    thickness: f32,
    wavy: u32,
}
var<storage, read> b_underlines: array<Underline>;

struct UnderlineVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) underline_id: u32,
    //TODO: use `clip_distance` once Naga supports it
    @location(3) clip_distances: vec4<f32>,
}

@vertex
fn vs_underline(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> UnderlineVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let underline = b_underlines[instance_id];

    var out = UnderlineVarying();
    out.position = to_device_position(unit_vertex, underline.bounds);
    out.color = hsla_to_rgba(underline.color);
    out.underline_id = instance_id;
    out.clip_distances = distance_from_clip_rect(unit_vertex, underline.bounds, underline.content_mask.bounds);
    return out;
}

@fragment
fn fs_underline(input: UnderlineVarying) -> @location(0) vec4<f32> {
    let color = fs_underline_impl(input);
    return mask_color(color, mask_alpha(input.position.xy, b_underlines[input.underline_id].content_mask));
}

fn fs_underline_impl(input: UnderlineVarying) -> vec4<f32> {
    const WAVE_FREQUENCY: f32 = 2.0;
    const WAVE_HEIGHT_RATIO: f32 = 0.8;

    // Alpha clip first, since we don't have `clip_distance`.
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let underline = b_underlines[input.underline_id];
    if ((underline.wavy & 0xFFu) == 0u)
    {
        return blend_color(input.color, input.color.a);
    }

    let half_thickness = underline.thickness * 0.5;

    let st = (input.position.xy - underline.bounds.origin) / underline.bounds.size.y - vec2<f32>(0.0, 0.5);
    let frequency = M_PI_F * WAVE_FREQUENCY * underline.thickness / underline.bounds.size.y;
    let amplitude = (underline.thickness * WAVE_HEIGHT_RATIO) / underline.bounds.size.y;

    let sine = sin(st.x * frequency) * amplitude;
    let dSine = cos(st.x * frequency) * amplitude * frequency;
    let distance = (st.y - sine) / sqrt(1.0 + dSine * dSine);
    let distance_in_pixels = distance * underline.bounds.size.y;
    let distance_from_top_border = distance_in_pixels - half_thickness;
    let distance_from_bottom_border = distance_in_pixels + half_thickness;
    let alpha = saturate(0.5 - max(-distance_from_bottom_border, distance_from_top_border));
    return blend_color(input.color, alpha * input.color.a);
}

// --- monochrome sprites --- //

struct MonochromeSprite {
    order: u32,
    pad: u32,
    bounds: Bounds,
    content_mask: ContentMask,
    color: Hsla,
    tile: AtlasTile,
    transformation: TransformationMatrix,
}
var<storage, read> b_mono_sprites: array<MonochromeSprite>;

struct MonoSpriteVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) tile_position: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) sprite_id: u32,
    @location(3) clip_distances: vec4<f32>,
}

@vertex
fn vs_mono_sprite(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> MonoSpriteVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let sprite = b_mono_sprites[instance_id];

    var out = MonoSpriteVarying();
    out.position = to_device_position_transformed(unit_vertex, sprite.bounds, sprite.transformation);

    out.tile_position = to_tile_position(unit_vertex, sprite.tile);
    out.color = hsla_to_rgba(sprite.color);
    out.sprite_id = instance_id;
    out.clip_distances = distance_from_clip_rect_transformed(unit_vertex, sprite.bounds, sprite.content_mask.bounds, sprite.transformation);
    return out;
}

@fragment
fn fs_mono_sprite(input: MonoSpriteVarying) -> @location(0) vec4<f32> {
    let color = fs_mono_sprite_impl(input);
    return mask_color(color, mask_alpha(input.position.xy, b_mono_sprites[input.sprite_id].content_mask));
}

fn fs_mono_sprite_impl(input: MonoSpriteVarying) -> vec4<f32> {
    let sample = textureSample(t_sprite, s_sprite, input.tile_position).r;
    let alpha_corrected = apply_contrast_and_gamma_correction(sample, input.color.rgb, grayscale_enhanced_contrast, gamma_ratios);

    // Alpha clip after using the derivatives.
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    // convert to srgb space as the rest of the code (output swapchain) expects that
    return blend_color(input.color, alpha_corrected);
}

// --- polychrome sprites --- //

struct PolychromeSprite {
    order: u32,
    pad: u32,
    grayscale: u32,
    opacity: f32,
    bounds: Bounds,
    content_mask: ContentMask,
    corner_radii: Corners,
    tile: AtlasTile,
}
var<storage, read> b_poly_sprites: array<PolychromeSprite>;

struct PolySpriteVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) tile_position: vec2<f32>,
    @location(1) @interpolate(flat) sprite_id: u32,
    @location(3) clip_distances: vec4<f32>,
}

@vertex
fn vs_poly_sprite(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) instance_id: u32) -> PolySpriteVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let sprite = b_poly_sprites[instance_id];

    var out = PolySpriteVarying();
    out.position = to_device_position(unit_vertex, sprite.bounds);
    out.tile_position = to_tile_position(unit_vertex, sprite.tile);
    out.sprite_id = instance_id;
    out.clip_distances = distance_from_clip_rect(unit_vertex, sprite.bounds, sprite.content_mask.bounds);
    return out;
}

@fragment
fn fs_poly_sprite(input: PolySpriteVarying) -> @location(0) vec4<f32> {
    let color = fs_poly_sprite_impl(input);
    return mask_color(color, mask_alpha(input.position.xy, b_poly_sprites[input.sprite_id].content_mask));
}

fn fs_poly_sprite_impl(input: PolySpriteVarying) -> vec4<f32> {
    let sample = textureSample(t_sprite, s_sprite, input.tile_position);
    // Alpha clip after using the derivatives.
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let sprite = b_poly_sprites[input.sprite_id];
    let distance = quad_sdf(input.position.xy, sprite.bounds, sprite.corner_radii);

    var color = sample;
    if ((sprite.grayscale & 0xFFu) != 0u) {
        let grayscale = dot(color.rgb, GRAYSCALE_FACTORS);
        color = vec4<f32>(vec3<f32>(grayscale), sample.a);
    }
    return blend_color(color, sprite.opacity * saturate(0.5 - distance));
}

// --- surfaces --- //

struct SurfaceParams {
    bounds: Bounds,
    content_mask: Bounds,
}

var<uniform> surface_locals: SurfaceParams;
var t_y: texture_2d<f32>;
var t_cb_cr: texture_2d<f32>;
var s_surface: sampler;

const ycbcr_to_RGB = mat4x4<f32>(
    vec4<f32>( 1.0000f,  1.0000f,  1.0000f, 0.0),
    vec4<f32>( 0.0000f, -0.3441f,  1.7720f, 0.0),
    vec4<f32>( 1.4020f, -0.7141f,  0.0000f, 0.0),
    vec4<f32>(-0.7010f,  0.5291f, -0.8860f, 1.0),
);

struct SurfaceVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) texture_position: vec2<f32>,
    @location(3) clip_distances: vec4<f32>,
}

@vertex
fn vs_surface(@builtin(vertex_index) vertex_id: u32) -> SurfaceVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));

    var out = SurfaceVarying();
    out.position = to_device_position(unit_vertex, surface_locals.bounds);
    out.texture_position = unit_vertex;
    out.clip_distances = distance_from_clip_rect(unit_vertex, surface_locals.bounds, surface_locals.content_mask);
    return out;
}

@fragment
fn fs_surface(input: SurfaceVarying) -> @location(0) vec4<f32> {
    // Alpha clip after using the derivatives.
    if (any(input.clip_distances < vec4<f32>(0.0))) {
        return vec4<f32>(0.0);
    }

    let y_cb_cr = vec4<f32>(
        textureSampleLevel(t_y, s_surface, input.texture_position, 0.0).r,
        textureSampleLevel(t_cb_cr, s_surface, input.texture_position, 0.0).rg,
        1.0);

    return ycbcr_to_RGB * y_cb_cr;
}

// --- group compositing (gpuijs patch) --- //

// gpuijs patch: where a blended group reads what is below it (a copy of the target made
// before compositing; the plain group pipeline binds the group texture itself, unused).
var t_dst: texture_2d<f32>;
var s_dst: sampler;

// A group's pixels, drawn offscreen, are composited once with the group's effect: the
// transform places them, the color matrix applies CSS `filter`, and the opacity scales alpha.
// All fields vec4-sized so the Rust and uniform layouts agree.
struct GroupSpriteParams {
    // rotation_scale row-major: (m00, m01, m10, m11)
    rotation_scale: vec4<f32>,
    // translation x, y, then the group's opacity in z
    translation_opacity: vec4<f32>,
    // the filter color matrix, a row each
    rows: array<vec4<f32>, 4>,
    offset: vec4<f32>,
    // the clip active where the group was pushed, in the target's pixels: origin/size,
    // then corner radii (top left, top right, bottom right, bottom left)
    mask_origin_size: vec4<f32>,
    mask_radii: vec4<f32>,
    // gpuijs patch: CSS `clip-path`/`mix-blend-mode`: shape kind (0 none, 1 ellipse,
    // 2 polygon, 3 inset), polygon point count, evenodd flag, blend id (0 normal, else
    // BlendMode's order in style.rs).
    clip_kind: vec4<f32>,
    // Ellipse: center xy, radii xy. Inset: bounds origin xy, size xy.
    clip_center: vec4<f32>,
    // Inset: corner radii (top left, top right, bottom right, bottom left).
    clip_radii: vec4<f32>,
    // Polygon vertices xy.
    polygon: array<vec4<f32>, 32>,
    // gpuijs patch: CSS `mask-image` gradient: bounds origin xy, size xy (0 = no mask).
    mask_bounds: vec4<f32>,
    // Direction xy, stop count z, luminance flag w.
    mask_dir: vec4<f32>,
    // Stop colors rgba (unpremultiplied), positions in mask_positions[i].x.
    mask_stops: array<vec4<f32>, 8>,
    mask_positions: array<vec4<f32>, 8>,
}
var<uniform> group_locals: GroupSpriteParams;

struct GroupSpriteVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) texture_coords: vec2<f32>,
}

@vertex
fn vs_group_sprite(@builtin(vertex_index) vertex_id: u32) -> GroupSpriteVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    var viewport: Bounds;
    viewport.origin = vec2<f32>(0.0, 0.0);
    viewport.size = globals.viewport_size;
    let rs = group_locals.rotation_scale;
    let transform = TransformationMatrix(
        mat2x2<f32>(vec2<f32>(rs.x, rs.y), vec2<f32>(rs.z, rs.w)),
        group_locals.translation_opacity.xy,
    );
    var out = GroupSpriteVarying();
    out.position = to_device_position_transformed(unit_vertex, viewport, transform);
    out.texture_coords = unit_vertex;
    return out;
}

// gpuijs patch: coverage (0..1, antialiased at the edge) of the group's `clip-path` shape
// at `position`, in the group's own (pre-transform) pixels.
fn group_clip_coverage(position: vec2<f32>) -> f32 {
    let kind = u32(group_locals.clip_kind.x + 0.5);
    if (kind == 0u) {
        return 1.0;
    }
    if (kind == 1u) {
        // Ellipse: the boundary is exact; the distance is scaled by the mean radius, as
        // `quarter_ellipse_sdf` does, so only the antialias width is approximate.
        let radii = group_locals.clip_center.zw;
        if (radii.x <= 0.0 || radii.y <= 0.0) {
            return 0.0;
        }
        let q = (position - group_locals.clip_center.xy) / radii;
        let sdf = (length(q) - 1.0) * (radii.x + radii.y) * 0.5;
        return saturate(0.5 - sdf);
    }
    if (kind == 3u) {
        var bounds: Bounds;
        bounds.origin = group_locals.clip_center.xy;
        bounds.size = group_locals.clip_center.zw;
        var radii: Corners;
        radii.top_left = group_locals.clip_radii.x;
        radii.top_right = group_locals.clip_radii.y;
        radii.bottom_right = group_locals.clip_radii.z;
        radii.bottom_left = group_locals.clip_radii.w;
        return saturate(0.5 - quad_sdf(position, bounds, radii));
    }
    // Polygon: inside by winding (or even-odd crossings), signed distance to the nearest
    // edge antialiases the boundary.
    let n = u32(group_locals.clip_kind.y + 0.5);
    var winding = 0;
    var crossings = 0;
    var min_dist = 1e9;
    for (var i = 0u; i < 32u; i++) {
        if (i >= n) {
            break;
        }
        let a = group_locals.polygon[i].xy;
        let b = group_locals.polygon[(i + 1u) % n].xy;
        let ab = b - a;
        let t = clamp(dot(position - a, ab) / max(dot(ab, ab), 1e-9), 0.0, 1.0);
        min_dist = min(min_dist, length(position - (a + ab * t)));
        let is_left = (b.x - a.x) * (position.y - a.y) - (position.x - a.x) * (b.y - a.y);
        if (a.y <= position.y) {
            if (b.y > position.y && is_left > 0.0) {
                winding++;
            }
        } else {
            if (b.y <= position.y && is_left < 0.0) {
                winding--;
            }
        }
        if ((a.y > position.y) != (b.y > position.y)) {
            let x_intersect = a.x + (position.y - a.y) * (b.x - a.x) / (b.y - a.y);
            if (position.x < x_intersect) {
                crossings++;
            }
        }
    }
    let inside = select(winding != 0, (crossings % 2) == 1, group_locals.clip_kind.z > 0.5);
    let signed_dist = select(min_dist, -min_dist, inside);
    return saturate(0.5 - signed_dist);
}

// gpuijs patch: one mask stop's value: its alpha, or luminance times alpha.
fn group_mask_stop_value(i: u32) -> f32 {
    let c = group_locals.mask_stops[i];
    let luminance = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    return select(c.a, c.a * luminance, group_locals.mask_dir.w > 0.5);
}

// gpuijs patch: the `mask-image` gradient's alpha at `position`, in the group's own pixels.
fn group_mask_alpha(position: vec2<f32>) -> f32 {
    let bounds_size = group_locals.mask_bounds.zw;
    if (bounds_size.x <= 0.0 || bounds_size.y <= 0.0) {
        return 1.0;
    }
    let n = u32(group_locals.mask_dir.z + 0.5);
    if (n < 2u) {
        return 1.0;
    }
    let direction = group_locals.mask_dir.xy;
    let line = abs(bounds_size.x * direction.x) + abs(bounds_size.y * direction.y);
    let center = group_locals.mask_bounds.xy + bounds_size * 0.5;
    let t = clamp(dot(position - center, direction) / max(line, 1e-6) + 0.5,
        group_locals.mask_positions[0].x, group_locals.mask_positions[n - 1u].x);
    var i = 0u;
    while (i + 1u < n && t > group_locals.mask_positions[i + 1u].x) {
        i++;
    }
    if (i + 1u >= n) {
        return group_mask_stop_value(n - 1u);
    }
    let a = group_locals.mask_positions[i].x;
    let b = group_locals.mask_positions[i + 1u].x;
    let s = clamp((t - a) / max(b - a, 1e-6), 0.0, 1.0);
    return mix(group_mask_stop_value(i), group_mask_stop_value(i + 1u), s);
}

// gpuijs patch: W3C compositing separable blend on one channel.
fn group_blend_channel(mode: u32, cb: f32, cs: f32) -> f32 {
    switch (mode) {
        case 1u: { return cb * cs; }
        case 2u: { return 1.0 - (1.0 - cb) * (1.0 - cs); }
        case 3u: {
            if (cb <= 0.5) { return 2.0 * cb * cs; }
            return 1.0 - 2.0 * (1.0 - cb) * (1.0 - cs);
        }
        case 4u: { return min(cb, cs); }
        case 5u: { return max(cb, cs); }
        case 6u: { return select(min(1.0, cb / max(1.0 - cs, 1e-6)), 1.0, cs >= 1.0); }
        case 7u: { return select(1.0 - min(1.0, (1.0 - cb) / max(cs, 1e-6)), 0.0, cb <= 0.0); }
        case 8u: {
            if (cs <= 0.5) { return 2.0 * cs * cb; }
            return 1.0 - 2.0 * (1.0 - cs) * (1.0 - cb);
        }
        case 9u: {
            if (cs <= 0.5) { return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb); }
            let d = select(sqrt(cb), ((16.0 * cb - 12.0) * cb + 4.0) * cb, cb <= 0.25);
            return cb + (2.0 * cs - 1.0) * (d - cb);
        }
        case 10u: { return abs(cb - cs); }
        default: { return cb + cs - 2.0 * cb * cs; }
    }
}

fn group_lum(c: vec3<f32>) -> f32 {
    return 0.3 * c.r + 0.59 * c.g + 0.11 * c.b;
}

fn group_clip_color(c_in: vec3<f32>) -> vec3<f32> {
    var c = c_in;
    let l = group_lum(c);
    let n = min(c.r, min(c.g, c.b));
    let x = max(c.r, max(c.g, c.b));
    if (n < 0.0) {
        c = l + (c - l) * (l / (l - n));
    }
    if (x > 1.0) {
        c = l + (c - l) * ((1.0 - l) / (x - l));
    }
    return c;
}

fn group_set_lum(c_in: vec3<f32>, l: f32) -> vec3<f32> {
    let d = l - group_lum(c_in);
    return group_clip_color(c_in + vec3<f32>(d));
}

fn group_set_sat(c_in: vec3<f32>, s: f32) -> vec3<f32> {
    let mx = max(c_in.r, max(c_in.g, c_in.b));
    let mn = min(c_in.r, min(c_in.g, c_in.b));
    if (mx <= mn) {
        return vec3<f32>(0.0);
    }
    let mid = ((c_in.r + c_in.g + c_in.b) - mx - mn) * s / (mx - mn);
    var c = vec3<f32>(0.0);
    if (c_in.r >= mx) { c.r = s; } else if (c_in.r <= mn) { c.r = 0.0; } else { c.r = mid; }
    if (c_in.g >= mx) { c.g = s; } else if (c_in.g <= mn) { c.g = 0.0; } else { c.g = mid; }
    if (c_in.b >= mx) { c.b = s; } else if (c_in.b <= mn) { c.b = 0.0; } else { c.b = mid; }
    return c;
}

// gpuijs patch: CSS `mix-blend-mode` on unpremultiplied backdrop/source colors.
fn group_blend(mode: u32, cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    if (mode >= 12u) {
        switch (mode) {
            case 12u: { return group_set_lum(group_set_sat(cs, max(cb.r, max(cb.g, cb.b)) - min(cb.r, min(cb.g, cb.b))), group_lum(cb)); }
            case 13u: { return group_set_lum(group_set_sat(cb, max(cs.r, max(cs.g, cs.b)) - min(cs.r, min(cs.g, cs.b))), group_lum(cb)); }
            case 14u: { return group_set_lum(cs, group_lum(cb)); }
            default: { return group_set_lum(cb, group_lum(cs)); }
        }
    }
    return vec3<f32>(
        group_blend_channel(mode, cb.r, cs.r),
        group_blend_channel(mode, cb.g, cs.g),
        group_blend_channel(mode, cb.b, cs.b),
    );
}

// The group's premultiplied pixels, recolored by CSS `filter`'s color matrix (which works on
// unpremultiplied color) and scaled by the group's opacity.
@fragment
fn fs_group_sprite(input: GroupSpriteVarying) -> @location(0) vec4<f32> {
    // Transformed pixels stop at the clip active when the group was pushed.
    var mask: Bounds;
    mask.origin = group_locals.mask_origin_size.xy;
    mask.size = group_locals.mask_origin_size.zw;
    var mask_radii: Corners;
    mask_radii.top_left = group_locals.mask_radii.x;
    mask_radii.top_right = group_locals.mask_radii.y;
    mask_radii.bottom_right = group_locals.mask_radii.z;
    mask_radii.bottom_left = group_locals.mask_radii.w;
    if (quad_sdf(input.position.xy, mask, mask_radii) > 0.0) {
        discard;
    }
    let pixel = textureSample(t_sprite, s_sprite, input.texture_coords);
    var color = vec4<f32>(0.0);
    if (pixel.a > 0.0) {
        color = vec4<f32>(pixel.rgb / pixel.a, pixel.a);
    }
    let recolored = vec4<f32>(
        dot(group_locals.rows[0], color),
        dot(group_locals.rows[1], color),
        dot(group_locals.rows[2], color),
        dot(group_locals.rows[3], color),
    ) + group_locals.offset;
    let clamped = saturate(recolored);
    // gpuijs patch: `clip-path` and `mask-image` are evaluated in the group's own pixels
    // (its texture space), so a transform moves the clipped result with the group.
    let local = input.texture_coords * globals.viewport_size;
    let coverage = group_clip_coverage(local) * group_mask_alpha(local);
    // The blend multiplies rgb by alpha itself unless the surface is premultiplied, as
    // `mask_color` does: scaling here too would apply the alpha twice.
    let alpha = clamped.a * group_locals.translation_opacity.z * coverage;
    let blend_id = u32(group_locals.clip_kind.w + 0.5);
    if (blend_id == 0u) {
        let rgb_scale = select(1.0, alpha, globals.premultiplied_alpha != 0u);
        return vec4<f32>(clamped.rgb * rgb_scale, alpha);
    }
    // gpuijs patch: `mix-blend-mode`: blend with what is below the group (copied into
    // `t_dst` before compositing), written back with a replacing pipeline as the W3C
    // formula over unpremultiplied colors.
    let premultiplied = globals.premultiplied_alpha != 0u;
    let dst = textureSample(t_dst, s_dst, input.position.xy / globals.viewport_size);
    var cb = dst.rgb;
    if (premultiplied && dst.a > 0.0) {
        cb = dst.rgb / dst.a;
    }
    let blended = group_blend(blend_id, cb, clamped.rgb);
    let co = alpha * (1.0 - dst.a) * clamped.rgb + alpha * dst.a * blended
        + (1.0 - alpha) * dst.a * cb;
    let ao = alpha + dst.a * (1.0 - alpha);
    if (premultiplied) {
        return vec4<f32>(co, ao);
    }
    return vec4<f32>(select(vec3<f32>(0.0), co / max(ao, 1e-6), ao > 0.0), ao);
}

// gpuijs patch: replacement-blended transparent clear for the region a group used.
// Reusing the group vertex shader keeps this pipeline layout identical to compositing.
@fragment
fn fs_group_clear(_input: GroupSpriteVarying) -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

// --- backdrop blur (gpuijs patch) --- //

// CSS `backdrop-filter`/`filter: blur()`. Each pass draws the rectangle `dst_*` of its target
// from the rectangle `src_*` of a source texture, reading only inside it (edge texels repeat
// beyond it), so scratch textures need no clearing. Mirrors `BackdropPass` in
// blade_renderer.rs: only vec2s and floats, so both layouts agree.
struct BackdropPass {
    dst_origin: vec2<f32>,
    dst_size: vec2<f32>,
    target_size: vec2<f32>,
    src_origin: vec2<f32>,
    src_size: vec2<f32>,
    src_texture_size: vec2<f32>,
    // Source texels per target pixel.
    scale: vec2<f32>,
    // Blur: one texel along the axis blurred.
    direction: vec2<f32>,
    // Composite: the box, its corner radii (top left, top right) and (bottom right, bottom left).
    bounds_origin: vec2<f32>,
    bounds_size: vec2<f32>,
    radii_top: vec2<f32>,
    radii_bottom: vec2<f32>,
    // Composite: the clip mask — the nearest clipping ancestor — its corner radii packed like
    // the box's, so the blur stays inside a rounded `overflow: hidden` parent too.
    mask_origin: vec2<f32>,
    mask_size: vec2<f32>,
    mask_radii_top: vec2<f32>,
    mask_radii_bottom: vec2<f32>,
    // Composite in shadow mode (sigma_opacity.x > 0.5): the drop shadow's color, channels
    // packed two a field.
    shadow_rg: vec2<f32>,
    shadow_ba: vec2<f32>,
    // Blur: the standard deviation in x, in source texels.
    // Composite: shadow mode in x (0 plain, 1 drop shadow), the box's opacity in y.
    sigma_opacity: vec2<f32>,
}
var<uniform> backdrop_locals: BackdropPass;

struct BackdropVarying {
    @builtin(position) position: vec4<f32>,
}

@vertex
fn vs_backdrop(@builtin(vertex_index) vertex_id: u32) -> BackdropVarying {
    let unit_vertex = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let position = backdrop_locals.dst_origin + unit_vertex * backdrop_locals.dst_size;
    let clip = position / backdrop_locals.target_size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    var out = BackdropVarying();
    out.position = vec4<f32>(clip, 0.0, 1.0);
    return out;
}

// A point in source texels, kept inside the source rectangle, as texture coordinates.
fn backdrop_coords(texel: vec2<f32>) -> vec2<f32> {
    let low = backdrop_locals.src_origin + vec2<f32>(0.5, 0.5);
    let high = max(low, backdrop_locals.src_origin + backdrop_locals.src_size - vec2<f32>(0.5, 0.5));
    return clamp(texel, low, high) / backdrop_locals.src_texture_size;
}

// Half the size: one bilinear tap between four texels averages them.
@fragment
fn fs_backdrop_downsample(input: BackdropVarying) -> @location(0) vec4<f32> {
    let texel = backdrop_locals.src_origin + (input.position.xy - backdrop_locals.dst_origin) * backdrop_locals.scale;
    return textureSample(t_sprite, s_sprite, backdrop_coords(texel));
}

// One axis of a Gaussian out to 3 sigma. Each tap pair is read with one bilinear sample at
// their weighted midpoint, halving the reads.
@fragment
fn fs_backdrop_blur(input: BackdropVarying) -> @location(0) vec4<f32> {
    let center = backdrop_locals.src_origin + (input.position.xy - backdrop_locals.dst_origin);
    let sigma = backdrop_locals.sigma_opacity.x;
    let k = -0.5 / (sigma * sigma);
    let radius = i32(ceil(sigma * 3.0));
    var sum = textureSample(t_sprite, s_sprite, backdrop_coords(center));
    var total = 1.0;
    for (var i = 1; i <= radius; i += 2) {
        let w1 = exp(k * f32(i * i));
        var w2 = 0.0;
        if (i < radius) {
            w2 = exp(k * f32((i + 1) * (i + 1)));
        }
        let w = w1 + w2;
        let offset = backdrop_locals.direction * ((f32(i) * w1 + f32(i + 1) * w2) / w);
        sum += (textureSample(t_sprite, s_sprite, backdrop_coords(center + offset)) +
                textureSample(t_sprite, s_sprite, backdrop_coords(center - offset))) * w;
        total += 2.0 * w;
    }
    return sum / total;
}

// The blurred texels stretched back over the box, inside its rounded corners, scaled by the
// box's opacity for the premultiplied blend.
@fragment
fn fs_backdrop_composite(input: BackdropVarying) -> @location(0) vec4<f32> {
    var bounds: Bounds;
    bounds.origin = backdrop_locals.bounds_origin;
    bounds.size = backdrop_locals.bounds_size;
    var radii: Corners;
    radii.top_left = backdrop_locals.radii_top.x;
    radii.top_right = backdrop_locals.radii_top.y;
    radii.bottom_right = backdrop_locals.radii_bottom.x;
    radii.bottom_left = backdrop_locals.radii_bottom.y;
    if (quad_sdf(input.position.xy, bounds, radii) > 0.0) {
        discard;
    }
    var mask: Bounds;
    mask.origin = backdrop_locals.mask_origin;
    mask.size = backdrop_locals.mask_size;
    var mask_radii: Corners;
    mask_radii.top_left = backdrop_locals.mask_radii_top.x;
    mask_radii.top_right = backdrop_locals.mask_radii_top.y;
    mask_radii.bottom_right = backdrop_locals.mask_radii_bottom.x;
    mask_radii.bottom_left = backdrop_locals.mask_radii_bottom.y;
    if (quad_sdf(input.position.xy, mask, mask_radii) > 0.0) {
        discard;
    }
    let texel = backdrop_locals.src_origin + (input.position.xy - backdrop_locals.dst_origin) * backdrop_locals.scale;
    let sample = textureSample(t_sprite, s_sprite, backdrop_coords(texel));
    let opacity = backdrop_locals.sigma_opacity.y;
    let premultiplied = globals.premultiplied_alpha != 0u;
    // The blend multiplies rgb by alpha itself unless the surface is premultiplied, as the
    // group composite does: scaling here too would apply the alpha twice.
    if (backdrop_locals.sigma_opacity.x > 0.5) {
        // `filter: drop-shadow()`: the source's alpha silhouette in the shadow's color.
        let alpha = sample.a * backdrop_locals.shadow_ba.y * opacity;
        let rgb_scale = select(1.0, alpha, premultiplied);
        return vec4<f32>(vec3<f32>(backdrop_locals.shadow_rg.x, backdrop_locals.shadow_rg.y, backdrop_locals.shadow_ba.x) * rgb_scale, alpha);
    }
    let alpha = sample.a * opacity;
    let unpremultiplied = sample.rgb / max(sample.a, 0.0001);
    let rgb = select(unpremultiplied, sample.rgb * opacity, premultiplied);
    return vec4<f32>(rgb, alpha);
}
