//! Pictures as video encoders take them: a brightness plane and two colour planes a quarter
//! its size, in BT.709's limited range, which every player assumes for high definition.

/// A picture in planes. The colour planes are half the width and half the height.
pub struct I420 {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Brightness, a byte a pixel.
    pub y: Vec<u8>,
    /// Blue difference.
    pub u: Vec<u8>,
    /// Red difference.
    pub v: Vec<u8>,
}

impl I420 {
    /// Converts an RGBA picture of an even width and height. Alpha is dropped.
    pub fn from_rgba(rgba: &[u8], width: u32, height: u32) -> I420 {
        let (w, h) = (width as usize, height as usize);
        let mut y = vec![0; w * h];
        for (to, p) in y.iter_mut().zip(rgba.as_chunks::<4>().0) {
            let [r, g, b] = [0, 1, 2].map(|i| i32::from(p[i]));
            // BT.709's weights scaled to 219 steps, in 65536ths.
            *to = (16 + ((11966 * r + 40254 * g + 4064 * b + 32768) >> 16)) as u8;
        }
        let (mut u, mut v) = (vec![0; w * h / 4], vec![0; w * h / 4]);
        for row in 0..h / 2 {
            for column in 0..w / 2 {
                let at = (row * 2 * w + column * 2) * 4;
                let sum = |i: usize| {
                    [at, at + 4, at + w * 4, at + w * 4 + 4].iter().map(|&p| i32::from(rgba[p + i])).sum::<i32>()
                };
                let [r, g, b] = [sum(0), sum(1), sum(2)];
                // Scaled to 224 steps, over the four pixels.
                let blue = (-6596 * r - 22189 * g + 28785 * b + (1 << 17)) >> 18;
                let red = (28784 * r - 26145 * g - 2639 * b + (1 << 17)) >> 18;
                u[row * w / 2 + column] = (128 + blue) as u8;
                v[row * w / 2 + column] = (128 + red) as u8;
            }
        }
        I420 { width, height, y, u, v }
    }

    /// The two colour planes as one, a blue and a red byte in turn (NV12).
    pub fn interleaved_colour(&self) -> Vec<u8> {
        self.u.iter().zip(&self.v).flat_map(|(&u, &v)| [u, v]).collect()
    }
}
