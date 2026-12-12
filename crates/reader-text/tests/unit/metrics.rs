use super::*;

#[test]
fn signed_bearings_and_fractional_pen() {
    let glyph = Glyph {
        x: -3,
        y: -4,
        width: 12,
        height: 21,
        advance: (13 << 16) + (3 << 12),
        ..Glyph::default()
    };

    let raster = Raster::scaled(glyph, 18, 32).unwrap();
    assert_eq!(raster.left, Q16(-110_592));
    assert_eq!(raster.top, Q16(-626_688));
    assert_eq!((raster.width, raster.height), (7, 12));

    let mut pen = Q16::default();
    for _ in 0..100 {
        pen = pen.checked_add(raster.advance).unwrap();
    }

    assert_eq!(pen.0, glyph.advance * 18 / 32 * 100);
    assert_eq!(pen.round(), 742);
}

#[test]
fn pen_overflow_is_reported_in_both_directions() {
    let step = Q16::pixels(1);

    assert_eq!(Q16(i32::MAX).checked_add(step), Err(Error::Bounds));
    assert_eq!(Q16(i32::MIN).checked_sub(step), Err(Error::Bounds));
}

#[test]
fn negative_overhangs_expand_both_sides_of_the_line() {
    let mut bounds = LineMetrics::default();

    bounds.include(3, -9, 8, 10).unwrap();
    bounds.include(-2, -6, 9, 10).unwrap();

    assert_eq!((bounds.left, bounds.top), (-2, -9));
    assert_eq!((bounds.width, bounds.height), (13, 13));
}

#[test]
fn limits_of_local_coordinates_are_checked_in_release_too() {
    for raw in [i32::MIN, i32::MAX] {
        assert_eq!(Q16(raw).scaled(u16::MAX, u16::MAX), Ok(Q16(raw)));
    }
    assert_eq!(Q16(i32::MIN).round(), -32768);
    assert_eq!(Q16(i32::MAX).round(), 32768);
    assert_eq!(Q16(i32::MIN).scaled(1, 2), Ok(Q16(i32::MIN / 2)));

    let mut bounds = LineMetrics::default();
    bounds.include(-32768, -32768, 65535, 65535).unwrap();
    let full = bounds;
    for (x, y) in [(0, 32767), (32767, 0), (i32::MAX, 0), (0, i32::MIN)] {
        assert_eq!(bounds.include(x, y, 1, 1), Err(Error::Bounds));
        assert_eq!(bounds, full);
    }

    let mut empty = LineMetrics::default();
    assert_eq!(empty.include(32768, 0, 1, 1), Err(Error::Bounds));
    assert_eq!(empty.include(0, -32769, 1, 1), Err(Error::Bounds));
    assert_eq!(empty, LineMetrics::default());
}
