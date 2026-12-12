use crate::{
    App, Bounds, Half, Hsla, LineLayout, Pixels, Point, Result, SharedString, StrikethroughStyle,
    TextAlign, UnderlineStyle, Window, WrapBoundary, WrappedLineLayout, black, fill, point, px,
    size,
};
use derive_more::{Deref, DerefMut};
use smallvec::SmallVec;
use std::ops::Range;
use std::sync::Arc;

/// Set the text decoration for a run of text.
#[derive(Debug, Clone)]
pub struct DecorationRun {
    /// The length of the run in utf-8 bytes.
    pub len: u32,

    /// The color for this run
    pub color: Hsla,

    /// The background color for this run
    pub background_color: Option<Hsla>,

    /// The underline style for this run
    pub underline: Option<UnderlineStyle>,

    /// The strikethrough style for this run
    pub strikethrough: Option<StrikethroughStyle>,
}

/// A line of text that has been shaped and decorated.
#[derive(Clone, Default, Debug, Deref, DerefMut)]
pub struct ShapedLine {
    #[deref]
    #[deref_mut]
    pub(crate) layout: Arc<LineLayout>,
    /// The text that was shaped for this line.
    pub text: SharedString,
    pub(crate) decoration_runs: SmallVec<[DecorationRun; 2]>,
}

impl ShapedLine {
    /// The length of the line in utf-8 bytes.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.layout.len
    }

    /// Override the len, useful if you're rendering text a
    /// as text b (e.g. rendering invisibles).
    pub fn with_len(mut self, len: usize) -> Self {
        let layout = self.layout.as_ref();
        self.layout = Arc::new(LineLayout {
            font_size: layout.font_size,
            width: layout.width,
            ascent: layout.ascent,
            descent: layout.descent,
            runs: layout.runs.clone(),
            len,
        });
        self
    }

    /// Paint the line of text to the window.
    pub fn paint(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        paint_line(
            origin,
            &self.layout,
            line_height,
            TextAlign::default(),
            None,
            &self.decoration_runs,
            &[],
            px(0.),
            None,
            None,
            window,
            cx,
        )?;

        Ok(())
    }

    /// Paint the background of the line to the window.
    pub fn paint_background(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        paint_line_background(
            origin,
            &self.layout,
            line_height,
            TextAlign::default(),
            None,
            &self.decoration_runs,
            &[],
            px(0.),
            window,
            cx,
        )?;

        Ok(())
    }
}

/// A line of text that has been shaped, decorated, and wrapped by the text layout system.
#[derive(Clone, Default, Debug, Deref, DerefMut)]
pub struct WrappedLine {
    #[deref]
    #[deref_mut]
    pub(crate) layout: Arc<WrappedLineLayout>,
    /// The text that was shaped for this line.
    pub text: SharedString,
    pub(crate) decoration_runs: SmallVec<[DecorationRun; 2]>,
}

impl WrappedLine {
    /// The closest insertion boundary on a visual row, using the same alignment as painting.
    /// The distance is zero over the text and positive in the surrounding inline space.
    pub(crate) fn caret_at(
        &self,
        position: Point<Pixels>,
        width: Pixels,
        line_height: Pixels,
        align: TextAlign,
    ) -> Option<(usize, Pixels)> {
        let row = (position.y / line_height) as usize;
        let layout = &self.layout.unwrapped_layout;
        let wraps = &self.layout.wrap_boundaries;
        let start = row.checked_sub(1).and_then(|i| wraps.get(i));
        let end = wraps.get(row);
        let first_run = start.map_or(0, |b| b.run_ix);
        let first_glyph = start.map_or(0, |b| b.glyph_ix);
        let row_x = start.map_or(px(0.0), |b| {
            layout.runs[b.run_ix].glyphs[b.glyph_ix].position.x
        });
        let right = end.map_or(layout.width, |b| {
            layout.runs[b.run_ix].glyphs[b.glyph_ix].position.x
        });
        let mut x = position.x
            - aligned_origin_x(Point::default(), width, row_x, &align, layout, end.as_ref())
            + row_x;
        if row == 0 {
            x -= self.layout.first_line_indent;
        }
        let distance = (row_x - x).max(x - right).max(px(0.0));
        let row_glyphs = layout.runs[first_run..]
            .iter()
            .enumerate()
            .flat_map(|(i, run)| {
                let from = if i == 0 { first_glyph } else { 0 };
                let to = match end {
                    Some(b) if first_run + i == b.run_ix => b.glyph_ix,
                    Some(b) if first_run + i > b.run_ix => 0,
                    _ => run.glyphs.len(),
                };
                run.glyphs.get(from..to).into_iter().flatten()
            })
            .collect::<Vec<_>>();
        let has_rtl = row_glyphs.iter().any(|glyph| glyph.is_rtl);

        if has_rtl {
            let mut glyphs = row_glyphs;
            glyphs.sort_by(|a, b| f32::from(a.position.x).total_cmp(&f32::from(b.position.x)));
            glyphs.dedup_by_key(|glyph| glyph.index);
            for (glyph_ix, glyph) in glyphs.iter().enumerate() {
                let left = glyph.position.x;
                let right = glyph.advance.map(|advance| left + advance).unwrap_or_else(|| {
                    glyphs
                        .get(glyph_ix + 1)
                        .map_or(right, |next| next.position.x)
                });
                if x <= right || glyph_ix + 1 == glyphs.len() {
                    let logical_end = layout
                        .runs
                        .iter()
                        .flat_map(|run| &run.glyphs)
                        .map(|g| g.index)
                        .filter(|&index| index > glyph.index)
                        .min()
                        .unwrap_or(layout.len);
                    let left_half = x - left <= right - x;
                    return Some((
                        if left_half == glyph.is_rtl {
                            logical_end
                        } else {
                            glyph.index
                        },
                        distance,
                    ));
                }
            }
            return None;
        }

        let mut glyphs = row_glyphs.into_iter().peekable();
        let mut prior = None;
        while let Some(glyph) = glyphs.next() {
            while glyphs.peek().is_some_and(|next| next.index == glyph.index) {
                glyphs.next();
            }
            let next = glyphs.peek();
            let right = next.map_or(right, |next| next.position.x);
            if x <= right || next.is_none() {
                let rtl = next.is_some_and(|next| next.index < glyph.index)
                    || prior.is_some_and(|previous| previous > glyph.index);
                let logical_end = layout
                    .runs
                    .iter()
                    .flat_map(|run| &run.glyphs)
                    .map(|g| g.index)
                    .filter(|&index| index > glyph.index)
                    .min()
                    .unwrap_or(layout.len);
                let left_half = x - glyph.position.x <= right - x;
                return Some((
                    if left_half == rtl {
                        logical_end
                    } else {
                        glyph.index
                    },
                    distance,
                ));
            }
            prior = Some(glyph.index);
        }
        None
    }

    /// Adds rectangles using the same row boundaries and alignment as painting.
    pub(crate) fn range_rects(
        &self,
        range: Range<usize>,
        origin: Point<Pixels>,
        align_width: Pixels,
        line_height: Pixels,
        align: TextAlign,
        rects: &mut Vec<Bounds<Pixels>>,
    ) {
        let layout = &self.layout.unwrapped_layout;
        if !layout.runs.iter().flat_map(|run| &run.glyphs).map(|g| g.index).is_sorted() {
            self.visual_range_rects(range, origin, align_width, line_height, align, rects);
            return;
        }
        let height = layout.ascent + layout.descent;
        let mut row_start = 0;
        let mut row_x = px(0.0);
        for (row, boundary) in self.wrap_boundaries.iter().map(Some).chain([None]).enumerate() {
            let glyph = boundary.map(|b| &layout.runs[b.run_ix].glyphs[b.glyph_ix]);
            let (row_end, row_end_x) = glyph.map_or((layout.len, layout.width), |g| (g.index, g.position.x));
            let from = range.start.max(row_start);
            let to = range.end.min(row_end);
            if from < to || (from == to && range.is_empty()) {
                let x = aligned_origin_x(origin, align_width, row_x, &align, layout, boundary.as_ref());
                let x = x + if row == 0 { self.layout.first_line_indent } else { px(0.0) };
                let a = layout.x_for_index(from).clamp(row_x, row_end_x);
                let b = layout.x_for_index(to).clamp(row_x, row_end_x);
                let y = origin.y + line_height * row + (line_height - height) / 2.0;
                rects.push(Bounds::new(point(x + a.min(b) - row_x, y), size((b - a).abs(), height)));
            }
            if range.end <= row_end {
                break;
            }
            row_start = row_end;
            row_x = row_end_x;
        }
    }

    fn visual_range_rects(
        &self,
        range: Range<usize>,
        origin: Point<Pixels>,
        align_width: Pixels,
        line_height: Pixels,
        align: TextAlign,
        rects: &mut Vec<Bounds<Pixels>>,
    ) {
        let layout = &self.layout.unwrapped_layout;
        let glyphs: Vec<_> = layout.runs.iter().flat_map(|run| &run.glyphs).collect();
        let mut logical: Vec<_> = glyphs.iter().map(|g| g.index).chain([layout.len]).collect();
        logical.sort_unstable();
        logical.dedup();
        let mut run_starts = Vec::with_capacity(layout.runs.len());
        let mut count = 0;
        for run in &layout.runs {
            run_starts.push(count);
            count += run.glyphs.len();
        }
        let height = layout.ascent + layout.descent;
        let mut row_start = 0;
        for (row, boundary) in self.wrap_boundaries.iter().map(Some).chain([None]).enumerate() {
            let end = boundary.map_or(glyphs.len(), |b| run_starts[b.run_ix] + b.glyph_ix);
            if row_start == end {
                continue;
            }
            let row_x = if row == 0 { px(0.0) } else { glyphs[row_start].position.x };
            let x = aligned_origin_x(origin, align_width, row_x, &align, layout, boundary.as_ref());
            let x = x + if row == 0 { self.layout.first_line_indent } else { px(0.0) };
            let y = origin.y + line_height * row + (line_height - height) / 2.0;
            let mut cursor = row_start;
            let mut selected = None::<(Pixels, Pixels)>;
            while cursor < end {
                let glyph = glyphs[cursor];
                let logical_end = logical.get(logical.partition_point(|&at| at <= glyph.index))
                    .copied().unwrap_or(layout.len);
                let mut next = cursor + 1;
                while next < end && glyphs[next].index == glyph.index {
                    next += 1;
                }
                let a = x + glyph.position.x - row_x;
                let b = x + glyphs.get(next).map_or(layout.width, |g| g.position.x) - row_x;
                if range.is_empty() {
                    if (glyph.index..logical_end).contains(&range.start)
                        || (range.start == layout.len && logical_end == layout.len)
                    {
                        let rtl = glyphs.get(next).filter(|_| next < end).map_or_else(
                            || cursor > row_start && glyphs[cursor - 1].index > glyph.index,
                            |g| g.index < glyph.index,
                        );
                        let at = if rtl == (range.start < layout.len) { b } else { a };
                        rects.push(Bounds::new(point(at, y), size(px(0.0), height)));
                        return;
                    }
                } else if range.start < logical_end && glyph.index < range.end {
                    let entry = selected.get_or_insert((a, b));
                    entry.1 = b;
                } else if let Some((a, b)) = selected.take() {
                    rects.push(Bounds::new(point(a, y), size(b - a, height)));
                }
                cursor = next;
            }
            if let Some((a, b)) = selected {
                rects.push(Bounds::new(point(a, y), size(b - a, height)));
            }
            row_start = end;
        }
    }

    /// The length of the underlying, unwrapped layout, in utf-8 bytes.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.layout.len()
    }

    /// Paint this line of text to the window.
    pub fn paint(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        bounds: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        let align_width = match bounds {
            Some(bounds) => Some(bounds.size.width),
            None => self.layout.wrap_width,
        };

        paint_line(
            origin,
            &self.layout.unwrapped_layout,
            line_height,
            align,
            align_width,
            &self.decoration_runs,
            &self.wrap_boundaries,
            self.layout.first_line_indent,
            None,
            None,
            window,
            cx,
        )?;

        Ok(())
    }

    /// gpuijs patch: paint with the element's box and text style at hand, so a
    /// `background-clip: text` gradient tints each glyph by its position along the line.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_with_style(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        bounds: Option<Bounds<Pixels>>,
        gradient: Option<&crate::TextGradient>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        let align_width = match bounds {
            Some(bounds) => Some(bounds.size.width),
            None => self.layout.wrap_width,
        };
        paint_line(
            origin,
            &self.layout.unwrapped_layout,
            line_height,
            align,
            align_width,
            &self.decoration_runs,
            &self.wrap_boundaries,
            self.layout.first_line_indent,
            gradient,
            bounds,
            window,
            cx,
        )?;

        Ok(())
    }

    /// Paint the background of line of text to the window.
    pub fn paint_background(
        &self,
        origin: Point<Pixels>,
        line_height: Pixels,
        align: TextAlign,
        bounds: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        let align_width = match bounds {
            Some(bounds) => Some(bounds.size.width),
            None => self.layout.wrap_width,
        };

        paint_line_background(
            origin,
            &self.layout.unwrapped_layout,
            line_height,
            align,
            align_width,
            &self.decoration_runs,
            &self.wrap_boundaries,
            self.layout.first_line_indent,
            window,
            cx,
        )?;

        Ok(())
    }
}

/// gpuijs patch: the gradient's color where `at` (a glyph origin, in window space) projects
/// onto the gradient line, whose endpoints are fractions of the element's box.
fn gradient_color(g: &crate::TextGradient, at: Point<Pixels>, b: Bounds<Pixels>) -> Option<Hsla> {
    let end = |f: (f32, f32)| point(b.origin.x + b.size.width * f.0, b.origin.y + b.size.height * f.1);
    let (s, e) = (end(g.start), end(g.end));
    let dir = e - s;
    let len2 = f32::from(dir.x) * f32::from(dir.x) + f32::from(dir.y) * f32::from(dir.y);
    if len2 <= f32::EPSILON {
        return g.stops.last().map(|(_, c)| *c);
    }
    let rel = at - s;
    let t = ((f32::from(rel.x) * f32::from(dir.x) + f32::from(rel.y) * f32::from(dir.y)) / len2).clamp(0., 1.);
    let mut stops = g.stops.iter().peekable();
    let mut prev = stops.next()?;
    if t <= prev.0 {
        return Some(prev.1);
    }
    for stop in stops {
        if t <= stop.0 {
            let span = stop.0 - prev.0;
            let f = if span > 0. { (t - prev.0) / span } else { 1. };
            let mix = |a: f32, b_: f32| a + (b_ - a) * f;
            // shortcut: stops mix in linear rgb, close enough for the gradients used as text.
            let (ca, cb) = (prev.1.to_rgb(), stop.1.to_rgb());
            return Some(crate::rgba(
                ((mix(ca.r, cb.r) * 255.) as u32) << 24
                    | ((mix(ca.g, cb.g) * 255.) as u32) << 16
                    | ((mix(ca.b, cb.b) * 255.) as u32) << 8
                    | (mix(ca.a, cb.a) * 255.) as u32,
            )
            .into());
        }
        prev = stop;
    }
    g.stops.last().map(|(_, c)| *c)
}

#[allow(clippy::too_many_arguments)]
fn paint_line(
    origin: Point<Pixels>,
    layout: &LineLayout,
    line_height: Pixels,
    align: TextAlign,
    align_width: Option<Pixels>,
    decoration_runs: &[DecorationRun],
    wrap_boundaries: &[WrapBoundary],
    first_line_indent: Pixels,
    gradient: Option<&crate::TextGradient>,
    gradient_box: Option<Bounds<Pixels>>,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let line_bounds = Bounds::new(
        origin,
        size(
            layout.width,
            line_height * (wrap_boundaries.len() as f32 + 1.),
        ),
    );
    window.paint_layer(line_bounds, |window| {
        let padding_top = (line_height - layout.ascent - layout.descent) / 2.;
        let baseline_offset = point(px(0.), padding_top + layout.ascent);
        let mut decoration_runs = decoration_runs.iter();
        let mut wraps = wrap_boundaries.iter().peekable();
        let mut run_end = 0;
        let mut color = black();
        let mut current_underline: Option<(Point<Pixels>, UnderlineStyle)> = None;
        let mut current_strikethrough: Option<(Point<Pixels>, StrikethroughStyle)> = None;
        let text_system = cx.text_system().clone();
        let mut glyph_origin = point(
            aligned_origin_x(
                origin,
                align_width.unwrap_or(layout.width),
                px(0.0),
                &align,
                layout,
                wraps.peek(),
            ) + first_line_indent,
            origin.y,
        );
        let mut prev_glyph_position = Point::default();
        let mut max_glyph_size = size(px(0.), px(0.));
        let mut first_glyph_x = origin.x + first_line_indent;
        for (run_ix, run) in layout.runs.iter().enumerate() {
            max_glyph_size = text_system.bounding_box(run.font_id, layout.font_size).size;

            for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
                glyph_origin.x += glyph.position.x - prev_glyph_position.x;
                if glyph_ix == 0 && run_ix == 0 {
                    first_glyph_x = glyph_origin.x;
                }

                if wraps.peek() == Some(&&WrapBoundary { run_ix, glyph_ix }) {
                    wraps.next();
                    if let Some((underline_origin, underline_style)) = current_underline.as_mut() {
                        if glyph_origin.x == underline_origin.x {
                            underline_origin.x -= max_glyph_size.width.half();
                        };
                        window.paint_underline(
                            *underline_origin,
                            glyph_origin.x - underline_origin.x,
                            underline_style,
                        );
                        underline_origin.x = origin.x;
                        underline_origin.y += line_height;
                    }
                    if let Some((strikethrough_origin, strikethrough_style)) =
                        current_strikethrough.as_mut()
                    {
                        if glyph_origin.x == strikethrough_origin.x {
                            strikethrough_origin.x -= max_glyph_size.width.half();
                        };
                        window.paint_strikethrough(
                            *strikethrough_origin,
                            glyph_origin.x - strikethrough_origin.x,
                            strikethrough_style,
                        );
                        strikethrough_origin.x = origin.x;
                        strikethrough_origin.y += line_height;
                    }

                    glyph_origin.x = aligned_origin_x(
                        origin,
                        align_width.unwrap_or(layout.width),
                        glyph.position.x,
                        &align,
                        layout,
                        wraps.peek(),
                    );
                    glyph_origin.y += line_height;
                }
                prev_glyph_position = glyph.position;

                let mut finished_underline: Option<(Point<Pixels>, UnderlineStyle)> = None;
                let mut finished_strikethrough: Option<(Point<Pixels>, StrikethroughStyle)> = None;
                if glyph.index >= run_end {
                    let mut style_run = decoration_runs.next();

                    // ignore style runs that apply to a partial glyph
                    while let Some(run) = style_run {
                        if glyph.index < run_end + (run.len as usize) {
                            break;
                        }
                        run_end += run.len as usize;
                        style_run = decoration_runs.next();
                    }

                    if let Some(style_run) = style_run {
                        if let Some((_, underline_style)) = &mut current_underline
                            && style_run.underline.as_ref() != Some(underline_style)
                        {
                            finished_underline = current_underline.take();
                        }
                        if let Some(run_underline) = style_run.underline.as_ref() {
                            // An overline sits at the top of the line box. `text-underline-offset`
                            // is an underline concept in CSS, so ignore it there.
                            let default_offset = if run_underline.overline {
                                -baseline_offset.y
                            } else {
                                layout.descent * 0.618
                            };
                            current_underline.get_or_insert((
                                point(
                                    glyph_origin.x,
                                    glyph_origin.y
                                        + baseline_offset.y
                                        + run_underline.offset.filter(|_| !run_underline.overline).unwrap_or(default_offset),
                                ),
                                UnderlineStyle {
                                    color: Some(run_underline.color.unwrap_or(style_run.color)),
                                    thickness: run_underline.thickness,
                                    wavy: run_underline.wavy,
                                    line_style: run_underline.line_style,
                                    overline: run_underline.overline,
                                    offset: run_underline.offset,
                                },
                            ));
                        }
                        if let Some((_, strikethrough_style)) = &mut current_strikethrough
                            && style_run.strikethrough.as_ref() != Some(strikethrough_style)
                        {
                            finished_strikethrough = current_strikethrough.take();
                        }
                        if let Some(run_strikethrough) = style_run.strikethrough.as_ref() {
                            current_strikethrough.get_or_insert((
                                point(
                                    glyph_origin.x,
                                    glyph_origin.y
                                        + (((layout.ascent * 0.5) + baseline_offset.y) * 0.5),
                                ),
                                StrikethroughStyle {
                                    color: Some(run_strikethrough.color.unwrap_or(style_run.color)),
                                    thickness: run_strikethrough.thickness,
                                },
                            ));
                        }

                        run_end += style_run.len as usize;
                        color = style_run.color;
                    } else {
                        run_end = layout.len;
                        finished_underline = current_underline.take();
                        finished_strikethrough = current_strikethrough.take();
                    }
                }

                if let Some((mut underline_origin, underline_style)) = finished_underline {
                    if underline_origin.x == glyph_origin.x {
                        underline_origin.x -= max_glyph_size.width.half();
                    };
                    window.paint_underline(
                        underline_origin,
                        glyph_origin.x - underline_origin.x,
                        &underline_style,
                    );
                }

                if let Some((mut strikethrough_origin, strikethrough_style)) =
                    finished_strikethrough
                {
                    if strikethrough_origin.x == glyph_origin.x {
                        strikethrough_origin.x -= max_glyph_size.width.half();
                    };
                    window.paint_strikethrough(
                        strikethrough_origin,
                        glyph_origin.x - strikethrough_origin.x,
                        &strikethrough_style,
                    );
                }

                let max_glyph_bounds = Bounds {
                    origin: glyph_origin,
                    size: max_glyph_size,
                };

                let content_mask = window.content_mask();
                if max_glyph_bounds.intersects(&content_mask.bounds) {
                    if glyph.is_emoji {
                        window.paint_emoji(
                            glyph_origin + baseline_offset,
                            run.font_id,
                            glyph.id,
                            layout.font_size,
                        )?;
                    } else {
                        // gpuijs patch: a `background-clip: text` gradient tints each glyph by
                        // where its origin projects onto the gradient line, in the element's
                        // box. Intra-glyph color variation is not resolved — glyphs are small
                        // enough for the tint to read as the gradient.
                        let color = match (gradient, gradient_box) {
                            (Some(g), Some(b)) => gradient_color(g, glyph_origin, b).unwrap_or(color),
                            _ => color,
                        };
                        window.paint_glyph(
                            glyph_origin + baseline_offset,
                            run.font_id,
                            glyph.id,
                            layout.font_size,
                            color,
                        )?;
                    }
                }
            }
        }

        let mut last_line_end_x = first_glyph_x + layout.width;
        if let Some(boundary) = wrap_boundaries.last() {
            let run = &layout.runs[boundary.run_ix];
            let glyph = &run.glyphs[boundary.glyph_ix];
            last_line_end_x -= glyph.position.x;
        }

        if let Some((mut underline_start, underline_style)) = current_underline.take() {
            if last_line_end_x == underline_start.x {
                underline_start.x -= max_glyph_size.width.half()
            };
            window.paint_underline(
                underline_start,
                last_line_end_x - underline_start.x,
                &underline_style,
            );
        }

        if let Some((mut strikethrough_start, strikethrough_style)) = current_strikethrough.take() {
            if last_line_end_x == strikethrough_start.x {
                strikethrough_start.x -= max_glyph_size.width.half()
            };
            window.paint_strikethrough(
                strikethrough_start,
                last_line_end_x - strikethrough_start.x,
                &strikethrough_style,
            );
        }

        Ok(())
    })
}

fn paint_line_background(
    origin: Point<Pixels>,
    layout: &LineLayout,
    line_height: Pixels,
    align: TextAlign,
    align_width: Option<Pixels>,
    decoration_runs: &[DecorationRun],
    wrap_boundaries: &[WrapBoundary],
    first_line_indent: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let line_bounds = Bounds::new(
        origin,
        size(
            layout.width,
            line_height * (wrap_boundaries.len() as f32 + 1.),
        ),
    );
    window.paint_layer(line_bounds, |window| {
        let mut decoration_runs = decoration_runs.iter();
        let mut wraps = wrap_boundaries.iter().peekable();
        let mut run_end = 0;
        let mut current_background: Option<(Point<Pixels>, Hsla)> = None;
        let text_system = cx.text_system().clone();
        let mut glyph_origin = point(
            aligned_origin_x(
                origin,
                align_width.unwrap_or(layout.width),
                px(0.0),
                &align,
                layout,
                wraps.peek(),
            ) + first_line_indent,
            origin.y,
        );
        let mut prev_glyph_position = Point::default();
        let mut max_glyph_size = size(px(0.), px(0.));
        for (run_ix, run) in layout.runs.iter().enumerate() {
            max_glyph_size = text_system.bounding_box(run.font_id, layout.font_size).size;

            for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
                glyph_origin.x += glyph.position.x - prev_glyph_position.x;

                if wraps.peek() == Some(&&WrapBoundary { run_ix, glyph_ix }) {
                    wraps.next();
                    if let Some((background_origin, background_color)) = current_background.as_mut()
                    {
                        if glyph_origin.x == background_origin.x {
                            background_origin.x -= max_glyph_size.width.half()
                        }
                        window.paint_quad(fill(
                            Bounds {
                                origin: *background_origin,
                                size: size(glyph_origin.x - background_origin.x, line_height),
                            },
                            *background_color,
                        ));
                        background_origin.x = origin.x;
                        background_origin.y += line_height;
                    }

                    glyph_origin.x = aligned_origin_x(
                        origin,
                        align_width.unwrap_or(layout.width),
                        glyph.position.x,
                        &align,
                        layout,
                        wraps.peek(),
                    );
                    glyph_origin.y += line_height;
                }
                prev_glyph_position = glyph.position;

                let mut finished_background: Option<(Point<Pixels>, Hsla)> = None;
                if glyph.index >= run_end {
                    let mut style_run = decoration_runs.next();

                    // ignore style runs that apply to a partial glyph
                    while let Some(run) = style_run {
                        if glyph.index < run_end + (run.len as usize) {
                            break;
                        }
                        run_end += run.len as usize;
                        style_run = decoration_runs.next();
                    }

                    if let Some(style_run) = style_run {
                        if let Some((_, background_color)) = &mut current_background
                            && style_run.background_color.as_ref() != Some(background_color)
                        {
                            finished_background = current_background.take();
                        }
                        if let Some(run_background) = style_run.background_color {
                            current_background.get_or_insert((
                                point(glyph_origin.x, glyph_origin.y),
                                run_background,
                            ));
                        }
                        run_end += style_run.len as usize;
                    } else {
                        run_end = layout.len;
                        finished_background = current_background.take();
                    }
                }

                if let Some((mut background_origin, background_color)) = finished_background {
                    let mut width = glyph_origin.x - background_origin.x;
                    if background_origin.x == glyph_origin.x {
                        background_origin.x -= max_glyph_size.width.half();
                    };
                    window.paint_quad(fill(
                        Bounds {
                            origin: background_origin,
                            size: size(width, line_height),
                        },
                        background_color,
                    ));
                }
            }
        }

        let mut last_line_end_x = origin.x + layout.width;
        if let Some(boundary) = wrap_boundaries.last() {
            let run = &layout.runs[boundary.run_ix];
            let glyph = &run.glyphs[boundary.glyph_ix];
            last_line_end_x -= glyph.position.x;
        }

        if let Some((mut background_origin, background_color)) = current_background.take() {
            if last_line_end_x == background_origin.x {
                background_origin.x -= max_glyph_size.width.half()
            };
            window.paint_quad(fill(
                Bounds {
                    origin: background_origin,
                    size: size(last_line_end_x - background_origin.x, line_height),
                },
                background_color,
            ));
        }

        Ok(())
    })
}

fn aligned_origin_x(
    origin: Point<Pixels>,
    align_width: Pixels,
    last_glyph_x: Pixels,
    align: &TextAlign,
    layout: &LineLayout,
    wrap_boundary: Option<&&WrapBoundary>,
) -> Pixels {
    let end_of_line = if let Some(WrapBoundary { run_ix, glyph_ix }) = wrap_boundary {
        layout.runs[*run_ix].glyphs[*glyph_ix].position.x
    } else {
        layout.width
    };

    let line_width = end_of_line - last_glyph_x;

    match align {
        TextAlign::Left | TextAlign::Justify => origin.x,
        TextAlign::Center => (origin.x * 2.0 + align_width - line_width) / 2.0,
        TextAlign::Right => origin.x + align_width - line_width,
    }
}
