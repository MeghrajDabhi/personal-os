//! Minimal software renderer for the bar.
//!
//! Everything is composed in premultiplied RGBA8, which is what `wl_shm`
//! ARGB8888 buffers expect. Shapes are drawn from signed distance fields, so
//! rounded corners and circles are anti-aliased without a graphics library.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    /// Build a premultiplied colour from straight RGBA components.
    pub fn new(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        let a32 = a as u32;
        Rgba(
            ((r as u32 * a32) / 255) as u8,
            ((g as u32 * a32) / 255) as u8,
            ((b as u32 * a32) / 255) as u8,
            a,
        )
    }

    pub fn transparent() -> Rgba {
        Rgba(0, 0, 0, 0)
    }

    /// Multiply coverage, keeping the premultiplied invariant.
    pub fn scaled(self, factor: f32) -> Rgba {
        let f = factor.clamp(0.0, 1.0);
        Rgba(
            (self.0 as f32 * f) as u8,
            (self.1 as f32 * f) as u8,
            (self.2 as f32 * f) as u8,
            (self.3 as f32 * f) as u8,
        )
    }

    pub fn with_alpha(self, a: u8) -> Rgba {
        let old = self.3.max(1) as u32;
        Rgba(
            ((self.0 as u32 * a as u32) / old) as u8,
            ((self.1 as u32 * a as u32) / old) as u8,
            ((self.2 as u32 * a as u32) / old) as u8,
            a,
        )
    }
}

pub struct Canvas<'a> {
    pub width: i32,
    pub height: i32,
    pub buf: &'a mut [u8],
}

impl<'a> Canvas<'a> {
    pub fn new(width: u32, height: u32, buf: &'a mut [u8]) -> Canvas<'a> {
        Canvas {
            width: width as i32,
            height: height as i32,
            buf,
        }
    }

    #[inline]
    fn blend(&mut self, x: i32, y: i32, c: Rgba) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height || c.3 == 0 {
            return;
        }
        let idx = ((y * self.width + x) * 4) as usize;
        let inv = 255 - c.3 as u32;
        for (offset, src) in [c.0, c.1, c.2, c.3].into_iter().enumerate() {
            let dst = self.buf[idx + offset] as u32;
            self.buf[idx + offset] = (src as u32 + dst * inv / 255).min(255) as u8;
        }
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
        self.rounded_rect(x, y, w, h, 0.0, color);
    }

    /// Rounded rectangle with a 1px anti-aliased edge.
    pub fn rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgba) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let r = radius.min(w / 2.0).min(h / 2.0);
        let half = (w / 2.0, h / 2.0);
        let center = (x + half.0, y + half.1);
        let inner = (half.0 - r, half.1 - r);

        let x0 = x.floor() as i32 - 1;
        let y0 = y.floor() as i32 - 1;
        let x1 = (x + w).ceil() as i32 + 1;
        let y1 = (y + h).ceil() as i32 + 1;

        for py in y0..y1 {
            for px in x0..x1 {
                let p = (px as f32 + 0.5 - center.0, py as f32 + 0.5 - center.1);
                let qx = p.0.abs() - inner.0;
                let qy = p.1.abs() - inner.1;
                let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                let inside = qx.max(qy).min(0.0);
                let distance = outside + inside - r;
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(px, py, color.scaled(coverage));
                }
            }
        }
    }

    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: Rgba) {
        let x0 = (cx - radius).floor() as i32 - 1;
        let y0 = (cy - radius).floor() as i32 - 1;
        let x1 = (cx + radius).ceil() as i32 + 1;
        let y1 = (cy + radius).ceil() as i32 + 1;
        for py in y0..y1 {
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dy = py as f32 + 0.5 - cy;
                let distance = (dx * dx + dy * dy).sqrt() - radius;
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(px, py, color.scaled(coverage));
                }
            }
        }
    }

    pub fn ring(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, color: Rgba) {
        let x0 = (cx - radius - thickness).floor() as i32 - 1;
        let y0 = (cy - radius - thickness).floor() as i32 - 1;
        let x1 = (cx + radius + thickness).ceil() as i32 + 1;
        let y1 = (cy + radius + thickness).ceil() as i32 + 1;
        for py in y0..y1 {
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dy = py as f32 + 0.5 - cy;
                let distance = ((dx * dx + dy * dy).sqrt() - radius).abs() - thickness / 2.0;
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(px, py, color.scaled(coverage));
                }
            }
        }
    }

    /// A 5x7 bitmap glyph, scaled by an integer factor.
    pub fn glyph(&mut self, ch: char, x: f32, y: f32, scale: i32, color: Rgba) {
        let Some(rows) = crate::font::glyph(ch) else {
            return;
        };
        let s = scale.max(1);
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..5i32 {
                if bits & (1 << (4 - col)) != 0 {
                    self.rect(
                        x + (col * s) as f32,
                        y + (row as i32 * s) as f32,
                        s as f32,
                        s as f32,
                        color,
                    );
                }
            }
        }
    }

    pub fn text(&mut self, text: &str, x: f32, y: f32, scale: i32, color: Rgba) {
        let advance = 6 * scale.max(1);
        for (i, ch) in text.chars().enumerate() {
            self.glyph(ch, x + (i as i32 * advance) as f32, y, scale, color);
        }
    }
}

pub fn text_width(text: &str, scale: i32) -> f32 {
    (text.chars().count() as i32 * 6 * scale.max(1)) as f32
}

/// Sum of alpha values. Used by tests and by the headless harness to decide
/// whether the bar is on screen at all.
pub fn alpha_energy(pixels: &[u8]) -> u64 {
    pixels.chunks_exact(4).map(|p| p[3] as u64).sum()
}

/// First row that contains any non-transparent pixel, or -1.
pub fn top_row(pixels: &[u8], width: u32, height: u32) -> i32 {
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 4 + 3) as usize;
            if pixels[idx] > 0 {
                return y as i32;
            }
        }
    }
    -1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_rect_covers_center_and_leaves_outside_clear() {
        let size = 40usize;
        let mut buf = vec![0u8; size * size * 4];
        {
            let mut canvas = Canvas::new(size as u32, size as u32, &mut buf);
            canvas.rounded_rect(5.0, 5.0, 30.0, 30.0, 8.0, Rgba::new(255, 255, 255, 255));
        }
        let index = |x: usize, y: usize| (y * size + x) * 4 + 3;
        assert_eq!(buf[index(20, 20)], 255);
        assert_eq!(buf[index(0, 0)], 0);
    }

    #[test]
    fn alpha_scaling_keeps_premultiplied_invariant() {
        let c = Rgba::new(200, 100, 50, 128);
        assert!(c.0 as u32 <= c.3 as u32);
        let half = c.scaled(0.5);
        assert!(half.3 < c.3);
        assert!(half.0 as u32 <= half.3 as u32);
    }

    #[test]
    fn text_marks_pixels_inside_its_box() {
        let mut buf = vec![0u8; 60 * 20 * 4];
        {
            let mut canvas = Canvas::new(60, 20, &mut buf);
            canvas.text("09:41", 2.0, 4.0, 2, Rgba::new(255, 255, 255, 255));
        }
        assert!(alpha_energy(&buf) > 0);
        assert_eq!(top_row(&buf, 60, 20), 4);
    }
}