//! Glide color parser corresponding to PHP `League\Glide\Manipulators\Helpers\Color`.

use laravel_rust_image_core::Color as ImageColor;

/// Parsed RGBA color corresponding to PHP `League\Glide\Manipulators\Helpers\Color`.
///
/// Supports 140 CSS named colors (case-insensitive), 3-digit RGB hex, 4-digit ARGB (single decimal
/// alpha digit `0..9` = `0.0..0.9`), 6-digit RGB hex, and 8-digit ARGB (two decimal alpha digits
/// `00..99` = `0.00..0.99`). Unrecognized inputs resolve to transparent white `rgba(255, 255, 255, 0)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlideColor {
    red: u8,
    green: u8,
    blue: u8,
    alpha: f64,
}

impl GlideColor {
    /// Parses a Glide color string, matching PHP `new Helpers\Color($value)`.
    #[must_use]
    pub fn parse(value: &str) -> Self {
        if let Some(hex) = named_color_hex(value) {
            let [r, g, b] = parse_six_hex(hex);
            return Self {
                red: r,
                green: g,
                blue: b,
                alpha: 1.0,
            };
        }

        let bytes = value.as_bytes();
        // 3-digit RGB: PHP duplicates the 3-char string (`$value . $value`), e.g. `123` -> `123123`.
        if bytes.len() == 3 && bytes.iter().all(u8::is_ascii_hexdigit) {
            let doubled = [bytes[0], bytes[1], bytes[2], bytes[0], bytes[1], bytes[2]];
            let [r, g, b] = parse_six_hex_bytes(&doubled);
            return Self {
                red: r,
                green: g,
                blue: b,
                alpha: 1.0,
            };
        }

        // 4-digit ARGB: first byte is decimal digit `0..=9` (/ 10.0), remaining 3 are hex duplicated.
        if bytes.len() == 4 && bytes[0].is_ascii_digit() && bytes[1..].iter().all(u8::is_ascii_hexdigit) {
            let doubled = [bytes[1], bytes[2], bytes[3], bytes[1], bytes[2], bytes[3]];
            let [r, g, b] = parse_six_hex_bytes(&doubled);
            let alpha = f64::from(bytes[0] - b'0') / 10.0;
            return Self {
                red: r,
                green: g,
                blue: b,
                alpha,
            };
        }

        // 6-digit RGB hex.
        if bytes.len() == 6 && bytes.iter().all(u8::is_ascii_hexdigit) {
            let [r, g, b] = parse_six_hex_bytes(bytes);
            return Self {
                red: r,
                green: g,
                blue: b,
                alpha: 1.0,
            };
        }

        // 8-digit ARGB: first two bytes are decimal `00..=99` (/ 100.0), remaining 6 are RGB hex.
        if bytes.len() == 8
            && bytes[0].is_ascii_digit()
            && bytes[1].is_ascii_digit()
            && bytes[2..].iter().all(u8::is_ascii_hexdigit)
        {
            let [r, g, b] = parse_six_hex_bytes(&bytes[2..]);
            let a_num = u16::from(bytes[0] - b'0') * 10 + u16::from(bytes[1] - b'0');
            let alpha = f64::from(a_num) / 100.0;
            return Self {
                red: r,
                green: g,
                blue: b,
                alpha,
            };
        }

        Self {
            red: 255,
            green: 255,
            blue: 255,
            alpha: 0.0,
        }
    }

    /// Returns the red channel (`0..=255`).
    #[must_use]
    pub const fn red(self) -> u8 {
        self.red
    }

    /// Returns the green channel (`0..=255`).
    #[must_use]
    pub const fn green(self) -> u8 {
        self.green
    }

    /// Returns the blue channel (`0..=255`).
    #[must_use]
    pub const fn blue(self) -> u8 {
        self.blue
    }

    /// Returns the alpha channel in `0.0..=1.0`.
    #[must_use]
    pub const fn alpha(self) -> f64 {
        self.alpha
    }

    /// Formats the color identically to PHP `Helpers\Color::formatted()` (`rgba(r, g, b, a)`).
    #[must_use]
    pub fn formatted(self) -> String {
        let alpha_str = if self.alpha == 0.0 {
            "0".to_owned()
        } else if self.alpha == 1.0 {
            "1".to_owned()
        } else {
            // Trim trailing zeroes after decimal point, matching PHP float-to-string formatting.
            let raw = format!("{:.2}", self.alpha);
            raw.trim_end_matches('0').trim_end_matches('.').to_owned()
        };
        format!("rgba({}, {}, {}, {alpha_str})", self.red, self.green, self.blue)
    }

    /// Converts to a `laravel-rust-image-core` 8-bit RGBA [`ImageColor`].
    #[must_use]
    pub fn to_image_color(self) -> ImageColor {
        let a = (self.alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        ImageColor::rgba(self.red, self.green, self.blue, a)
    }
}

fn hex_nibble(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

fn parse_six_hex(hex: &str) -> [u8; 3] {
    parse_six_hex_bytes(hex.as_bytes())
}

fn parse_six_hex_bytes(bytes: &[u8]) -> [u8; 3] {
    if bytes.len() < 6 {
        return [0, 0, 0];
    }
    [
        (hex_nibble(bytes[0]) << 4) | hex_nibble(bytes[1]),
        (hex_nibble(bytes[2]) << 4) | hex_nibble(bytes[3]),
        (hex_nibble(bytes[4]) << 4) | hex_nibble(bytes[5]),
    ]
}

fn named_color_hex(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    NAMED_COLORS
        .binary_search_by_key(&lower.as_str(), |&(k, _)| k)
        .ok()
        .map(|idx| NAMED_COLORS[idx].1)
}

// Sorted CSS named color table matching League\Glide\Manipulators\Helpers\Color (4.2.1, MIT).
const NAMED_COLORS: &[(&str, &str)] = &[
    ("aliceblue", "F0F8FF"),
    ("antiquewhite", "FAEBD7"),
    ("aqua", "00FFFF"),
    ("aquamarine", "7FFFD4"),
    ("azure", "F0FFFF"),
    ("beige", "F5F5DC"),
    ("bisque", "FFE4C4"),
    ("black", "000000"),
    ("blanchedalmond", "FFEBCD"),
    ("blue", "0000FF"),
    ("blueviolet", "8A2BE2"),
    ("brown", "A52A2A"),
    ("burlywood", "DEB887"),
    ("cadetblue", "5F9EA0"),
    ("chartreuse", "7FFF00"),
    ("chocolate", "D2691E"),
    ("coral", "FF7F50"),
    ("cornflowerblue", "6495ED"),
    ("cornsilk", "FFF8DC"),
    ("crimson", "DC143C"),
    ("cyan", "00FFFF"),
    ("darkblue", "00008B"),
    ("darkcyan", "008B8B"),
    ("darkgoldenrod", "B8860B"),
    ("darkgray", "A9A9A9"),
    ("darkgreen", "006400"),
    ("darkkhaki", "BDB76B"),
    ("darkmagenta", "8B008B"),
    ("darkolivegreen", "556B2F"),
    ("darkorange", "FF8C00"),
    ("darkorchid", "9932CC"),
    ("darkred", "8B0000"),
    ("darksalmon", "E9967A"),
    ("darkseagreen", "8FBC8F"),
    ("darkslateblue", "483D8B"),
    ("darkslategray", "2F4F4F"),
    ("darkturquoise", "00CED1"),
    ("darkviolet", "9400D3"),
    ("deeppink", "FF1493"),
    ("deepskyblue", "00BFFF"),
    ("dimgray", "696969"),
    ("dodgerblue", "1E90FF"),
    ("firebrick", "B22222"),
    ("floralwhite", "FFFAF0"),
    ("forestgreen", "228B22"),
    ("fuchsia", "FF00FF"),
    ("gainsboro", "DCDCDC"),
    ("ghostwhite", "F8F8FF"),
    ("gold", "FFD700"),
    ("goldenrod", "DAA520"),
    ("gray", "808080"),
    ("green", "008000"),
    ("greenyellow", "ADFF2F"),
    ("honeydew", "F0FFF0"),
    ("hotpink", "FF69B4"),
    ("indianred", "CD5C5C"),
    ("indigo", "4B0082"),
    ("ivory", "FFFFF0"),
    ("khaki", "F0E68C"),
    ("lavender", "E6E6FA"),
    ("lavenderblush", "FFF0F5"),
    ("lawngreen", "7CFC00"),
    ("lemonchiffon", "FFFACD"),
    ("lightblue", "ADD8E6"),
    ("lightcoral", "F08080"),
    ("lightcyan", "E0FFFF"),
    ("lightgoldenrodyellow", "FAFAD2"),
    ("lightgray", "D3D3D3"),
    ("lightgreen", "90EE90"),
    ("lightpink", "FFB6C1"),
    ("lightsalmon", "FFA07A"),
    ("lightseagreen", "20B2AA"),
    ("lightskyblue", "87CEFA"),
    ("lightslategray", "778899"),
    ("lightsteelblue", "B0C4DE"),
    ("lightyellow", "FFFFE0"),
    ("lime", "00FF00"),
    ("limegreen", "32CD32"),
    ("linen", "FAF0E6"),
    ("magenta", "FF00FF"),
    ("maroon", "800000"),
    ("mediumaquamarine", "66CDAA"),
    ("mediumblue", "0000CD"),
    ("mediumorchid", "BA55D3"),
    ("mediumpurple", "9370DB"),
    ("mediumseagreen", "3CB371"),
    ("mediumslateblue", "7B68EE"),
    ("mediumspringgreen", "00FA9A"),
    ("mediumturquoise", "48D1CC"),
    ("mediumvioletred", "C71585"),
    ("midnightblue", "191970"),
    ("mintcream", "F5FFFA"),
    ("mistyrose", "FFE4E1"),
    ("moccasin", "FFE4B5"),
    ("navajowhite", "FFDEAD"),
    ("navy", "000080"),
    ("oldlace", "FDF5E6"),
    ("olive", "808000"),
    ("olivedrab", "6B8E23"),
    ("orange", "FFA500"),
    ("orangered", "FF4500"),
    ("orchid", "DA70D6"),
    ("palegoldenrod", "EEE8AA"),
    ("palegreen", "98FB98"),
    ("paleturquoise", "AFEEEE"),
    ("palevioletred", "DB7093"),
    ("papayawhip", "FFEFD5"),
    ("peachpuff", "FFDAB9"),
    ("peru", "CD853F"),
    ("pink", "FFC0CB"),
    ("plum", "DDA0DD"),
    ("powderblue", "B0E0E6"),
    ("purple", "800080"),
    ("rebeccapurple", "663399"),
    ("red", "FF0000"),
    ("rosybrown", "BC8F8F"),
    ("royalblue", "4169E1"),
    ("saddlebrown", "8B4513"),
    ("salmon", "FA8072"),
    ("sandybrown", "F4A460"),
    ("seagreen", "2E8B57"),
    ("seashell", "FFF5EE"),
    ("sienna", "A0522D"),
    ("silver", "C0C0C0"),
    ("skyblue", "87CEEB"),
    ("slateblue", "6A5ACD"),
    ("slategray", "708090"),
    ("snow", "FFFAFA"),
    ("springgreen", "00FF7F"),
    ("steelblue", "4682B4"),
    ("tan", "D2B48C"),
    ("teal", "008080"),
    ("thistle", "D8BFD8"),
    ("tomato", "FF6347"),
    ("turquoise", "40E0D0"),
    ("violet", "EE82EE"),
    ("wheat", "F5DEB3"),
    ("white", "FFFFFF"),
    ("whitesmoke", "F5F5F5"),
    ("yellow", "FFFF00"),
    ("yellowgreen", "9ACD32"),
];
