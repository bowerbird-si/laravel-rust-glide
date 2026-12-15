//! Relative and pixel dimension resolver corresponding to PHP `League\Glide\Manipulators\Helpers\Dimension`.

use crate::params::parse_php_numeric;

/// Resolves absolute pixel or relative (`0w..=100w`, `0h..=100h`) dimensions against an image's size.
///
/// Corresponds to PHP `League\Glide\Manipulators\Helpers\Dimension`.
#[derive(Clone, Copy, Debug)]
pub struct Dimension {
    width: u32,
    height: u32,
    dpr: f64,
}

impl Dimension {
    /// Creates a dimension helper for an image of `(width, height)` and device pixel ratio `dpr`.
    #[must_use]
    pub const fn new(width: u32, height: u32, dpr: f64) -> Self {
        Self { width, height, dpr }
    }

    /// Resolves `value` into pixels, returning `None` when invalid.
    ///
    /// - Positive numeric strings (`"100"`, `"10.5"`) return `value * dpr`.
    /// - Relative percentage strings (`"0w"`..=`"100w"`, `"0h"`..=`"100h"`) return
    ///   `image_side * (percent / 100.0)` without multiplying by `dpr`, matching PHP.
    #[must_use]
    pub fn get(self, value: &str) -> Option<f64> {
        if let Some(num) = parse_php_numeric(value) {
            if num > 0.0 {
                let scaled = num * self.dpr;
                return scaled.is_finite().then_some(scaled);
            }
            return None;
        }

        let (digits, unit) = if let Some(d) = value.strip_suffix('w') {
            (d, 'w')
        } else {
            let d = value.strip_suffix('h')?;
            (d, 'h')
        };

        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }

        // PHP regex `^(\d{1,2}(?!\d)|100)(w|h)$` accepts 1-2 digits or exactly "100".
        if !(digits.len() <= 2 || digits == "100") {
            return None;
        }

        let pct: u32 = digits.parse().ok()?;
        if pct > 100 {
            return None;
        }

        let side = if unit == 'h' { self.height } else { self.width };
        Some(f64::from(side) * (f64::from(pct) / 100.0))
    }
}
