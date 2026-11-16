//! Composite rendering: the base frame plus annotation elements, drawn with
//! CoreGraphics. Selection markers and any other UI chrome never render
//! here — a composite is exactly what a saved file or the pasteboard gets.

use objc2::rc::Retained;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGImage, CGImageAlphaInfo,
    CGInterpolationQuality, CGLineCap, CGLineJoin, CGContext,
};

use super::{Element, ElementKind, Rect};

/// A plain RGBA bitmap context of the given pixel size. The context owns its
/// buffer; keep the context alive while drawing into it and snapshot with
/// `CGBitmapContextCreateImage` (which copies).
pub(crate) fn bitmap_context(width: usize, height: usize) -> Option<CFRetained<CGContext>> {
    if width == 0 || height == 0 {
        return None;
    }
    let space = CGColorSpace::new_device_rgb()?;
    // SAFETY: a null data pointer hands buffer ownership to the context for
    // as long as it is alive.
    unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
}

/// Render the base frame with all elements into a standalone image at the
/// base's pixel size.
pub fn render_composite(
    base: &Retained<CGImage>,
    elements: &[Element],
) -> Option<CFRetained<CGImage>> {
    let (w, h) = (CGImage::width(Some(base)), CGImage::height(Some(base)));
    let ctx = bitmap_context(w, h)?;
    CGContext::draw_image(
        Some(&ctx),
        CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64)),
        Some(base),
    );
    draw_elements(&ctx, base, &mut BlurCache::default(), h as f64, elements);
    CGBitmapContextCreateImage(Some(&ctx))
}

/// Draw the elements onto a context whose user space is the base image's
/// pixel space: 1 unit = 1 pixel, origin at the image's top-left, Y down.
/// `base` feeds the blur elements (they pixelate the frame beneath them)
/// and `blur` caches that pixelation: pass a long-lived cache to amortize
/// across redraws, or a fresh one for a single-shot render. `image_height`
/// is the image height in user units (pixels). The context is flipped
/// here, so callers pass an untransformed context.
pub fn draw_elements(
    ctx: &CGContext,
    base: &Retained<CGImage>,
    blur: &mut BlurCache,
    image_height: f64,
    elements: &[Element],
) {
    CGContext::save_g_state(Some(ctx));
    CGContext::translate_ctm(Some(ctx), 0.0, image_height);
    CGContext::scale_ctm(Some(ctx), 1.0, -1.0);
    for element in elements {
        draw_element(ctx, base, blur, element);
    }
    CGContext::restore_g_state(Some(ctx));
}

fn draw_element(ctx: &CGContext, base: &Retained<CGImage>, blur: &mut BlurCache, element: &Element) {
    match &element.kind {
        ElementKind::Arrow { a, b, color, width } => {
            super::arrow::draw_arrow(ctx, *a, *b, *color, *width)
        }
        ElementKind::Rect { rect, color, width } => {
            // Negative drag sizes (drawing up/left) normalize to a proper
            // rect; committed elements are already standard.
            let rect = rect.standardize();
            CGContext::set_rgb_stroke_color(Some(ctx), color[0], color[1], color[2], color[3]);
            CGContext::stroke_rect_with_width(
                Some(ctx),
                CGRect::new(
                    CGPoint::new(rect.x, rect.y),
                    CGSize::new(rect.width, rect.height),
                ),
                *width,
            );
        }
        ElementKind::Line { a, b, color, width } => {
            stroke_polyline(ctx, &[*a, *b], *color, *width);
        }
        ElementKind::Pen { points, color, width } => {
            stroke_polyline(ctx, points, *color, *width);
        }
        // Text and callouts render via Core Text; blur lands with the
        // pixelization task.
        ElementKind::Text { origin, text, color, size } => {
            super::text::draw_text(ctx, *origin, text, *color, *size);
        }
        ElementKind::Callout { tip, anchor, text, color, size, width } => {
            // The pointer emerges from the text block's edge nearest the
            // target and keeps the stroke width it was drawn with. While the
            // text is still empty (the two-phase preview), the tail stays at
            // the drawn base — the arrow renders exactly like a plain arrow.
            let tail = callout_tail(*tip, *anchor, text, *size);
            super::arrow::draw_arrow(ctx, tail, *tip, *color, *width);
            super::text::draw_text(ctx, *anchor, text, *color, *size);
        }
        ElementKind::Blur { rect } => {
            // Negative drag sizes (drawing up/left) normalize to a proper
            // rect: the crop and the draw must place the same rect — the
            // draw rejects negative sizes and would skip the mosaic.
            // Committed elements are already standard; legacy journals
            // may still carry raw drag rects.
            let rect = rect.standardize();
            let (bw, bh) = (CGImage::width(Some(base)), CGImage::height(Some(base)));
            let rect = clamp_rect(rect, Rect::new(0.0, 0.0, bw as f64, bh as f64));
            if rect.is_empty() {
                return;
            }
            // The mosaic is one stable image of the whole frame; the region
            // is a window onto it, so moving or resizing never re-lays the
            // blocks.
            let Some(mosaic) = blur.mosaic(base) else { return };
            let Some(region) = crate::output::crop(mosaic, cg_rect(rect)) else {
                return;
            };
            draw_image_upright(
                ctx,
                &region,
                super::Point::new(rect.x, rect.y),
                super::Size::new(rect.width, rect.height),
            );
        }
    }
}

/// Draw `image` with its top-left corner at `top_left`, scaled to `size`,
/// inside the Y-down element space. `draw_image` orients against the Y-up
/// axis, so a local un-flip keeps the picture from mirroring.
fn draw_image_upright(
    ctx: &CGContext,
    image: &CGImage,
    top_left: super::Point,
    size: super::Size,
) {
    if size.width <= 0.0 || size.height <= 0.0 {
        return;
    }
    CGContext::save_g_state(Some(ctx));
    CGContext::translate_ctm(Some(ctx), top_left.x, top_left.y + size.height);
    CGContext::scale_ctm(Some(ctx), 1.0, -1.0);
    CGContext::draw_image(
        Some(ctx),
        CGRect::new(CGPoint::ZERO, CGSize::new(size.width, size.height)),
        Some(image),
    );
    CGContext::restore_g_state(Some(ctx));
}

/// Side of one pixelation block, in image pixels.
const BLUR_BLOCK_PX: usize = 10;

/// Pixelate the whole frame once: downscale to block-sized cells, then
/// redraw stretched back with nearest-neighbor interpolation. The grid is
/// anchored to the frame's origin and the cell size is fixed, so blur
/// regions are stable windows onto this mosaic — moving or resizing a
/// region never re-lays the blocks. Recomputed from the base, never baked:
/// removing a region reveals the original beneath.
pub fn pixelate_full(base: &CGImage) -> Option<CFRetained<CGImage>> {
    let (w, h) = (CGImage::width(Some(base)), CGImage::height(Some(base)));
    if w == 0 || h == 0 {
        return None;
    }

    // Downscale: one pixel per block.
    let cells_w = (w / BLUR_BLOCK_PX).clamp(1, w);
    let cells_h = (h / BLUR_BLOCK_PX).clamp(1, h);
    let small = bitmap_context(cells_w, cells_h)?;
    CGContext::draw_image(
        Some(&small),
        CGRect::new(
            CGPoint::ZERO,
            CGSize::new(cells_w as f64, cells_h as f64),
        ),
        Some(base),
    );
    let small_image = CGBitmapContextCreateImage(Some(&small))?;

    // Upscale with nearest neighbors: hard mosaic blocks.
    let big = bitmap_context(w, h)?;
    CGContext::set_interpolation_quality(Some(&big), CGInterpolationQuality::None);
    CGContext::draw_image(
        Some(&big),
        CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64)),
        Some(&small_image),
    );
    CGBitmapContextCreateImage(Some(&big))
}

/// A lazily built full-frame mosaic, amortized across renders. The cache
/// holds the base it was built from: a doc replay that swaps the base
/// (crop, resize, undo) misses and rebuilds once; while the base stays,
/// every redraw reuses the same image.
#[derive(Default)]
pub struct BlurCache {
    base: Option<Retained<CGImage>>,
    mosaic: Option<Retained<CGImage>>,
}

impl BlurCache {
    /// The frame-anchored mosaic of `base`, building it on a miss.
    fn mosaic(&mut self, base: &Retained<CGImage>) -> Option<&CGImage> {
        let hit = self
            .base
            .as_ref()
            .is_some_and(|cached| std::ptr::eq::<CGImage>(&**cached, &**base));
        if !hit {
            // Build first, then drop the old pair: a same-address collision
            // between the dying and the new mosaic is impossible.
            self.mosaic = pixelate_full(base).map(|m| m.into());
            self.base = Some(base.clone());
        }
        self.mosaic.as_deref()
    }
}

/// Intersect `rect` with `bounds` (both standardized); an empty result reads
/// as an empty rect.
fn clamp_rect(rect: Rect, bounds: Rect) -> Rect {
    let x0 = rect.x.max(bounds.x);
    let y0 = rect.y.max(bounds.y);
    let x1 = rect.max_x().min(bounds.max_x());
    let y1 = rect.max_y().min(bounds.max_y());
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

/// Where a callout's pointer starts: the point of the text block's rect
/// nearest the tip, so the arrow always emerges from the block's edge facing
/// its target. An empty block (the two-phase preview, whose anchor still is
/// the drawn base) leaves the tail at the anchor.
pub(crate) fn callout_tail(
    tip: super::Point,
    anchor: super::Point,
    text: &str,
    size: f64,
) -> super::Point {
    let Some(m) = super::text::measure_block(text, size) else {
        return anchor;
    };
    super::Point::new(
        tip.x.clamp(anchor.x, anchor.x + m.width),
        tip.y.clamp(anchor.y, anchor.y + m.height),
    )
}

fn stroke_polyline(ctx: &CGContext, points: &[super::Point], color: super::Rgba, width: f64) {
    if points.len() < 2 {
        return;
    }
    let points: Vec<CGPoint> = points
        .iter()
        .map(|p| CGPoint::new(p.x, p.y))
        .collect();
    CGContext::set_rgb_stroke_color(Some(ctx), color[0], color[1], color[2], color[3]);
    CGContext::set_line_cap(Some(ctx), CGLineCap::Round);
    CGContext::set_line_join(Some(ctx), CGLineJoin::Round);
    CGContext::set_line_width(Some(ctx), width);
    CGContext::begin_path(Some(ctx));
    // SAFETY: points outlives the call.
    unsafe { CGContext::add_lines(Some(ctx), points.as_ptr(), points.len()) };
    CGContext::stroke_path(Some(ctx));
}

/// Element-space rect → CGRect.
pub(crate) fn cg_rect(rect: Rect) -> CGRect {
    CGRect::new(
        CGPoint::new(rect.x, rect.y),
        CGSize::new(rect.width, rect.height),
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{frame_from_buf, noisy_frame, pixel_bytes, solid_frame};
    use super::super::{Element, ElementKind, Point, Rgba};
    use super::*;
    use objc2::rc::Retained;

    const MAGENTA: Rgba = [1.0, 0.0, 1.0, 1.0];
    const RED: Rgba = [1.0, 0.0, 0.0, 1.0];

    /// The pixel at image coordinates (x, y) of an RGBA byte buffer.
    fn pixel(bytes: &[u8], w: usize, x: usize, y: usize) -> [u8; 3] {
        let i = (y * w + x) * 4;
        [bytes[i], bytes[i + 1], bytes[i + 2]]
    }

    #[test]
    fn callout_tail_tracks_the_text_block_edge() {
        // Empty text (the two-phase preview): the tail stays at the anchor,
        // which then is the arrow's drawn base.
        assert_eq!(
            callout_tail(Point::new(100.0, 50.0), Point::new(20.0, 30.0), "", 32.0),
            Point::new(20.0, 30.0)
        );

        // With text, the tail is the text block's point nearest the tip: a
        // tip right of the block lands on its right edge.
        let m = super::super::text::measure_block("WW", 32.0).expect("measured");
        assert_eq!(
            callout_tail(Point::new(100.0, 30.0), Point::new(10.0, 20.0), "WW", 32.0),
            Point::new(10.0 + m.width, 30.0)
        );
        // A tip below-right clamps onto the block's bottom-right corner.
        assert_eq!(
            callout_tail(Point::new(100.0, 80.0), Point::new(10.0, 20.0), "WW", 32.0),
            Point::new(10.0 + m.width, 20.0 + m.height)
        );
    }

    #[test]
    fn composite_renders_at_base_size() {
        let base = solid_frame(64, 64);
        let elements = vec![
            Element {
                id: 1,
                kind: ElementKind::Arrow {
                    a: Point::new(10.0, 10.0),
                    b: Point::new(50.0, 10.0),
                    color: MAGENTA,
                    width: 6.0,
                },
            },
            Element {
                id: 2,
                kind: ElementKind::Rect {
                    rect: Rect::new(20.0, 30.0, 24.0, 20.0),
                    color: RED,
                    width: 4.0,
                },
            },
            Element {
                id: 3,
                kind: ElementKind::Line {
                    a: Point::new(30.0, 50.0),
                    b: Point::new(40.0, 60.0),
                    color: MAGENTA,
                    width: 3.0,
                },
            },
            Element {
                id: 4,
                kind: ElementKind::Pen {
                    points: vec![
                        Point::new(5.0, 5.0),
                        Point::new(15.0, 8.0),
                        Point::new(25.0, 6.0),
                    ],
                    color: MAGENTA,
                    width: 3.0,
                },
            },
        ];
        let composite = render_composite(&base, &elements).expect("composite");
        assert_eq!(
            (CGImage::width(Some(&composite)), CGImage::height(Some(&composite))),
            (64, 64)
        );

        // The wedge arrow covers the axis midpoint, in image coordinates:
        // (30, 10) must be magenta (darkened by the tail-side gradient),
        // not the gray base.
        let bytes = pixel_bytes(&composite);
        let arrow_px = pixel(&bytes, 64, 30, 10);
        assert!(arrow_px[0] > 180 && arrow_px[2] > 180, "arrow pixel {arrow_px:?}");

        // The rect stroke covers (20, 40) (the left edge band 18..22).
        let rect_px = pixel(&bytes, 64, 20, 40);
        assert!(rect_px[0] > 200 && rect_px[2] < 100, "rect pixel {rect_px:?}");
    }

    #[test]
    fn pixelate_produces_flat_blocks() {
        let base = noisy_frame(64, 64);
        let blurred = pixelate_full(&base).expect("blur");
        assert_eq!(
            (CGImage::width(Some(&blurred)), CGImage::height(Some(&blurred))),
            (64, 64)
        );
        let bytes = pixel_bytes(&blurred);
        // Pixels inside one mosaic block are identical…
        assert_eq!(pixel(&bytes, 64, 0, 0), pixel(&bytes, 64, 5, 5));
        // …and the region differs from the original noise somewhere.
        let orig = pixel_bytes(&base);
        let mut diffs = 0;
        for y in 0..64usize {
            for x in 0..64usize {
                if pixel(&bytes, 64, x, y) != pixel(&orig, 64, x, y) {
                    diffs += 1;
                }
            }
        }
        assert!(diffs > 0, "pixelation left the region unchanged");
    }

    #[test]
    fn composite_blurs_only_the_region() {
        let base = noisy_frame(64, 64);
        let element = Element {
            id: 1,
            kind: ElementKind::Blur {
                rect: Rect::new(0.0, 0.0, 32.0, 64.0),
            },
        };
        let composite = render_composite(&base, &[element]).expect("composite");
        let orig = pixel_bytes(&base);
        let bytes = pixel_bytes(&composite);
        // The half outside the region is untouched.
        for y in 0..64usize {
            for x in 32..64usize {
                assert_eq!(
                    pixel(&bytes, 64, x, y),
                    pixel(&orig, 64, x, y),
                    "pixel ({x},{y}) outside the blur region changed"
                );
            }
        }
        // The region itself is covered by the mosaic: flat blocks where the
        // original had noise.
        assert_ne!(pixel(&bytes, 64, 0, 0), pixel(&bytes, 64, 15, 15));
        assert_eq!(pixel(&bytes, 64, 0, 0), pixel(&bytes, 64, 5, 5));
    }

    #[test]
    fn composite_blurs_a_negative_size_rect() {
        // A drag up-left leaves the press point as the rect origin with
        // negative sizes; the mosaic must still cover the standardized rect
        // (legacy journals store such rects).
        let base = noisy_frame(64, 64);
        let element = Element {
            id: 1,
            kind: ElementKind::Blur {
                rect: Rect::new(32.0, 40.0, -28.0, -32.0),
            },
        };
        let composite = render_composite(&base, &[element]).expect("composite");
        let orig = pixel_bytes(&base);
        let bytes = pixel_bytes(&composite);
        // The standardized rect is (4, 8, 28, 32): outside it nothing
        // changes…
        assert_eq!(
            pixel(&bytes, 64, 60, 60),
            pixel(&orig, 64, 60, 60),
            "pixel outside the blur region changed"
        );
        // …inside, the mosaic covers the noise.
        let mut diffs = 0;
        for y in 8..40usize {
            for x in 4..32usize {
                if pixel(&bytes, 64, x, y) != pixel(&orig, 64, x, y) {
                    diffs += 1;
                }
            }
        }
        assert!(diffs > 0, "pixelation left the region unchanged");
    }

    /// Left of `split` in `left`, right in `right`: a frame whose color
    /// boundary can sit exactly on a mosaic block edge (10-px blocks tile
    /// 40×20 without remainder).
    fn split_frame(
        w: usize,
        h: usize,
        split: usize,
        left: [u8; 4],
        right: [u8; 4],
    ) -> Retained<CGImage> {
        let mut buf = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let c = if x < split { left } else { right };
                let i = (y * w + x) * 4;
                buf[i..i + 4].copy_from_slice(&c);
            }
        }
        frame_from_buf(&buf, w, h)
    }

    #[test]
    fn blur_grid_is_anchored_to_the_frame() {
        let base = split_frame(40, 20, 20, [255, 0, 0, 255], [0, 0, 255, 255]);
        let blur_at = |x: f64, y: f64, w: f64, h: f64| {
            let element = Element {
                id: 1,
                kind: ElementKind::Blur {
                    rect: Rect::new(x, y, w, h),
                },
            };
            let composite = render_composite(&base, &[element]).expect("composite");
            pixel_bytes(&composite)
        };

        // The same frame coordinate shows the same block color whatever the
        // region's own origin is: the grid belongs to the frame, not the rect.
        let full = blur_at(0.0, 0.0, 40.0, 20.0);
        let shifted = blur_at(5.0, 4.0, 30.0, 12.0);
        for x in [6usize, 14, 22, 30] {
            for y in [5usize, 10, 14] {
                assert_eq!(
                    pixel(&full, 40, x, y),
                    pixel(&shifted, 40, x, y),
                    "pixel ({x},{y}) moved with the region"
                );
            }
        }

        // The block edge sits at the frame's own 20-px boundary — red before
        // it, blue after it, in both composites.
        assert!(pixel(&full, 40, 19, 10)[0] > 200, "red before the boundary");
        assert!(pixel(&full, 40, 20, 10)[2] > 200, "blue after the boundary");
        assert!(pixel(&shifted, 40, 19, 10)[0] > 200, "red before the boundary");
        assert!(pixel(&shifted, 40, 20, 10)[2] > 200, "blue after the boundary");
    }

    #[test]
    fn blur_region_smaller_than_a_block_is_uniform() {
        let base = split_frame(40, 20, 20, [255, 0, 0, 255], [0, 0, 255, 255]);
        // A 6×4 region inside one red block shows that block's flat color.
        let element = Element {
            id: 1,
            kind: ElementKind::Blur {
                rect: Rect::new(2.0, 3.0, 6.0, 4.0),
            },
        };
        let composite = render_composite(&base, &[element]).expect("composite");
        let bytes = pixel_bytes(&composite);
        for y in 3..7usize {
            for x in 2..8usize {
                let px = pixel(&bytes, 40, x, y);
                assert!(px[0] > 200 && px[2] < 100, "uniform red at ({x},{y}): {px:?}");
            }
        }
    }

    #[test]
    fn blur_region_clamps_to_the_frame() {
        let base = split_frame(40, 20, 20, [255, 0, 0, 255], [0, 0, 255, 255]);
        // A region hanging past the bottom-right corner clips to the frame;
        // everything outside the clipped rect stays original.
        let element = Element {
            id: 1,
            kind: ElementKind::Blur {
                rect: Rect::new(30.0, 10.0, 30.0, 30.0),
            },
        };
        let composite = render_composite(&base, &[element]).expect("composite");
        let orig = pixel_bytes(&base);
        let bytes = pixel_bytes(&composite);
        assert_eq!(pixel(&bytes, 40, 20, 10), pixel(&orig, 40, 20, 10));
        assert_eq!(pixel(&bytes, 40, 10, 5), pixel(&orig, 40, 10, 5));
        // Inside the clipped rect (30, 10, 10, 10): the last blue blocks.
        for y in 10..20usize {
            for x in 30..40usize {
                let px = pixel(&bytes, 40, x, y);
                assert!(px[2] > 200 && px[0] < 100, "uniform blue at ({x},{y}): {px:?}");
            }
        }
    }

    #[test]
    fn blur_cache_reuses_until_the_base_changes() {
        let a = noisy_frame(64, 64);
        let b = noisy_frame(32, 48);
        let mut cache = BlurCache::default();
        let mosaic_addr = |cache: &mut BlurCache, base: &Retained<CGImage>| {
            std::ptr::from_ref(cache.mosaic(base).expect("mosaic")) as usize
        };

        // The same base reuses the built mosaic object…
        let a1 = mosaic_addr(&mut cache, &a);
        let a2 = mosaic_addr(&mut cache, &a);
        assert_eq!(a1, a2, "same base must reuse the mosaic");

        // …a different base rebuilds — its mosaic carries the new base's
        // size (the two objects coexist mid-swap, so the addresses differ)…
        let b1 = mosaic_addr(&mut cache, &b);
        assert_ne!(a1, b1, "a new base must rebuild");
        let mb = cache.mosaic(&b).expect("mosaic");
        assert_eq!(
            (CGImage::width(Some(mb)), CGImage::height(Some(mb))),
            (32, 48)
        );

        // …and returning to the first base rebuilds its mosaic again.
        let ma = cache.mosaic(&a).expect("mosaic");
        assert_eq!(CGImage::width(Some(ma)), 64);
    }
}
