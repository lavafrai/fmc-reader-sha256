use crate::{Error, Glyph, Q16, scale};

/// Draw a square with an X on the baseline, centered within one em.
/// The regular scaler handles fractional edges and A2 packing.
pub(crate) fn metrics(native: u16) -> Result<Glyph, Error> {
    let em = i16::try_from(native).map_err(|_| Error::InvalidSize)?;
    let inset = native / 8;
    let side = native - 2 * inset;
    Ok(Glyph {
        id: 0,
        advance: Q16::pixels(em).0,
        x: inset as i16,
        y: 0,
        width: side,
        height: side,
        ..Glyph::default()
    })
}

pub(crate) fn draw(native: u16, side: u16, mask: &mut [u8]) {
    let stroke = native.div_ceil(16);
    for y in 0..side {
        for x in 0..side {
            let right = side - 1 - x;
            let bottom = side - 1 - y;
            let on_border = x.min(right).min(y).min(bottom) < stroke;
            let on_cross = x.abs_diff(y).min(right.abs_diff(y)) < stroke;

            let index = usize::from(y) * usize::from(side) + usize::from(x);
            mask[index] = if on_border || on_cross {
                scale::MAX_ALPHA
            } else {
                0
            };
        }
    }
}
