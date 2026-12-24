//! Numbers that no type of Rust has.

/// Ten bytes: 64 bits of digits, then the power of two and the sign.
const DIGITS: i32 = 63;
const MIDDLE_POWER: i32 = 16383;
const LAST_POWER: u16 = 0x7fff;
const SIGN: u16 = 0x8000;

/// The closest `Double`, and whether it differs from the number.
pub(crate) fn round_extended(bytes: [u8; 10]) -> (f64, bool) {
    let [digits @ .., low, high] = bytes;
    let digits = u64::from_le_bytes(digits);
    let top = u16::from_le_bytes([low, high]);
    let sign = if top & SIGN == 0 { 1.0 } else { -1.0 };
    let has_first_digit = digits >> DIGITS == 1;
    match top & LAST_POWER {
        _ if digits == 0 => (0.0 * sign, false),
        LAST_POWER if digits << 1 == 0 && has_first_digit => (f64::INFINITY * sign, false),
        LAST_POWER => (f64::NAN, false),
        power if power > 0 && !has_first_digit => (f64::NAN, false),
        power => {
            let power = i32::from(power) - MIDDLE_POWER;
            #[allow(clippy::cast_precision_loss, reason = "the loss is reported")]
            let rounded = digits as f64;
            // In two steps, because one of them alone may leave the range.
            let scale = (power - DIGITS).clamp(-2200, 2200);
            let half = scale / 2;
            let value = rounded * 2_f64.powi(half) * 2_f64.powi(scale - half);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let is_exact = rounded as u128 == u128::from(digits);
            let is_in_range = value.is_finite() && value >= f64::MIN_POSITIVE;
            (value * sign, !(is_exact && is_in_range))
        }
    }
}
