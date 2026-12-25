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
        let w = width as usize;
        let mut y = vec![0; w * height as usize];
        for (to, p) in y.iter_mut().zip(rgba.as_chunks::<4>().0) {
            let [r, g, b, _] = p.map(i32::from);
            // BT.709's weights scaled to 219 steps, in 65536ths.
            *to = (16 + ((11966 * r + 40254 * g + 4064 * b + 32768) >> 16)) as u8;
        }
        let (mut u, mut v) = (vec![0; y.len() / 4], vec![0; y.len() / 4]);
        // Two rows of pixels make one of colour, two pixels of each to a byte.
        let rows = rgba.chunks_exact(w * 8).zip(u.chunks_exact_mut(w / 2).zip(v.chunks_exact_mut(w / 2)));
        for (pair, (u, v)) in rows {
            let (top, bottom) = pair.split_at(w * 4);
            let squares = top.as_chunks::<8>().0.iter().zip(bottom.as_chunks::<8>().0);
            for ((top, bottom), (u, v)) in squares.zip(u.iter_mut().zip(v)) {
                let sum = |at: usize| {
                    i32::from(top[at]) + i32::from(top[at + 4]) + i32::from(bottom[at]) + i32::from(bottom[at + 4])
                };
                let (r, g, b) = (sum(0), sum(1), sum(2));
                // Scaled to 224 steps, over the four pixels.
                *u = (128 + ((-6596 * r - 22189 * g + 28785 * b + (1 << 17)) >> 18)) as u8;
                *v = (128 + ((28784 * r - 26145 * g - 2639 * b + (1 << 17)) >> 18)) as u8;
            }
        }
        I420 { width, height, y, u, v }
    }

    /// The two colour planes as one, a blue and a red byte in turn (NV12).
    pub fn interleaved_colour(&self) -> Vec<u8> {
        self.u.iter().zip(&self.v).flat_map(|(&u, &v)| [u, v]).collect()
    }
}
