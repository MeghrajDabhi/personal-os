//! 5x7 bitmap glyphs for the clock and launcher initials.
//!
//! A bitmap font keeps the extension dependency-free and completely testable;
//! rendering a time string must not depend on a font server being available.

pub type Glyph = [u8; 7];

pub fn glyph(ch: char) -> Option<&'static Glyph> {
    Some(match ch {
        '0' => &DIGITS[0],
        '1' => &DIGITS[1],
        '2' => &DIGITS[2],
        '3' => &DIGITS[3],
        '4' => &DIGITS[4],
        '5' => &DIGITS[5],
        '6' => &DIGITS[6],
        '7' => &DIGITS[7],
        '8' => &DIGITS[8],
        '9' => &DIGITS[9],
        ':' => &COLON,
        ' ' => &SPACE,
        'W' => &LETTERS[0],
        'C' => &LETTERS[1],
        'F' => &LETTERS[2],
        'G' => &LETTERS[3],
        'M' => &LETTERS[4],
        'S' => &LETTERS[5],
        _ => return None,
    })
}

pub const DIGITS: [Glyph; 10] = [
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
    [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
    [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
];

pub const COLON: Glyph = [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000];
pub const SPACE: Glyph = [0, 0, 0, 0, 0, 0, 0];

pub const LETTERS: [Glyph; 6] = [
    [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
    [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
    [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
    [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111],
    [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
    [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_glyphs_exist() {
        for ch in "0123456789:".chars() {
            assert!(glyph(ch).is_some(), "missing glyph for {ch}");
        }
    }

    #[test]
    fn every_glyph_row_is_five_bits() {
        for g in DIGITS.iter().chain(LETTERS.iter()).chain([&COLON, &SPACE]) {
            for row in g {
                assert_eq!(row & 0b11100000, 0);
            }
        }
    }
}