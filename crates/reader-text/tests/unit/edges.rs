use super::*;

#[test]
fn fading_gray_keeps_red_and_blue_equal_through_every_step() {
    for level in 0..=256 {
        let foreground = dim(0xffff, level);
        assert_eq!(foreground >> 11, foreground & 31);
        for color in super::super::palette(0, foreground) {
            assert_eq!(color >> 11, color & 31);
        }
    }
}

#[test]
fn fading_color_never_leaks_bits_between_channels() {
    for level in 0..=256 {
        assert_eq!(dim(0xf800, level) & 0x07ff, 0);
        assert_eq!(dim(0x07e0, level) & 0xf81f, 0);
        assert_eq!(dim(0x001f, level) & 0xffe0, 0);
        let paper = dim(0xf7bd, level);
        assert_eq!(u32::from(paper) >> 11, (30 * level + 128) / 256);
        assert_eq!(u32::from(paper) >> 5 & 63, (61 * level + 128) / 256);
        assert_eq!(u32::from(paper) & 31, (29 * level + 128) / 256);
    }
}
