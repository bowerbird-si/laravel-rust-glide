# Manipulators and encoding

Reference for every query parameter, execution order, fit mode, color format, relative dimension, preset merge rule, and output format supported by laravel-rust-glide.

## Pipeline order

Manipulators run in the same fixed order as `league/glide` 4.2.1:

1. **Orientation** (`or`)
2. **Crop** (`crop`)
3. **Size** (`w`, `h`, `fit`, `dpr`)
4. **Brightness** (`bri`)
5. **Contrast** (`con`)
6. **Gamma** (`gam`)
7. **Sharpen** (`sharp`)
8. **Filter** (`filt`)
9. **Flip** (`flip`)
10. **Blur** (`blur`)
11. **Pixelate** (`pixel`)
12. **Watermark** (`mark`, `markw`, `markh`, `markx`, `marky`, `markpad`, `markfit`, `markpos`, `markalpha`)
13. **Background** (`bg`)
14. **Border** (`border`)
15. **Encode** (`fm`, `q`)

## Query parameter reference

| Parameter | Values | Behaviour |
| --- | --- | --- |
| `or` | `auto` (default), `0`, `90`, `180`, `270` | Auto-orients EXIF on decode, then rotates clockwise by `90`, `180`, or `270` degrees |
| `crop` | `w,h,x,y` | Pre-resize crop clamped to image bounds; invalid coordinates are ignored |
| `w`, `h` | positive integers | Target width and height in pixels (missing side scales proportionally) |
| `fit` | `contain` (default), `max`, `fill`, `fill-max`, `stretch`, `cover`, `crop`, `cover-<pos>`, `crop-<pos>`, `crop-<x>-<y>[-<zoom>]` | Resize and crop strategy; `<pos>` is one of 9 anchors (`top-left` through `bottom-right`) |
| `dpr` | `(0, 8]` (default `1`) | Multiplies pixel dimensions (`w`, `h`, watermark pixel sizes, border width) |
| `bri` | `-100..=100` | Brightness adjustment |
| `con` | `-100..=100` | Contrast adjustment |
| `gam` | `0.1..=9.99` | Gamma correction |
| `sharp` | `0..=100` | 3x3 sharpening convolution |
| `filt` | `greyscale`, `sepia` | Color filter preset |
| `flip` | `h`, `v`, `both` | Horizontal, vertical, or both-axis mirror |
| `blur` | `0..=100` | Gaussian blur passes, capped at `SecurityLimits::max_blur` (default `32`) |
| `pixel` | `0..=1000` | Block pixelation size |
| `mark` | relative path on watermarks disk | Watermark image filename |
| `markw`, `markh` | pixels or `0w..=100w` / `0h..=100h` | Watermark target size |
| `markx`, `marky`, `markpad` | pixels or relative `w`/`h` | Watermark offsets (`markpad` sets both `markx` and `marky`) |
| `markfit` | `contain`, `max`, `stretch`, `crop`, `crop-<pos>` | Watermark resize mode |
| `markpos` | 9 anchors (default `bottom-right`) | Watermark placement anchor |
| `markalpha` | `0..=100` (default `100`) | Watermark opacity percentage |
| `bg` | Glide color string | Composites image over a solid or translucent background canvas |
| `border` | `<width>,<color>,<method>` | Border in `overlay` (default), `shrink`, or `expand` mode; default color `ffffff` |
| `p` | comma-separated preset names | Merges configured presets over `defaults` before applying explicit query params |
| `fm` | `jpg`, `pjpg`, `png`, `gif`, `webp`, `avif` (feature) | Output format; defaults to source format or `jpg` |
| `q` | `0..=100` (default `85`) | Lossy encoder quality for JPEG, WebP, and AVIF |
| `s` | hex token | Request URL signature |

## Color and dimension syntax

`GlideColor::parse` accepts 140 case-insensitive CSS named colors (`navy`, `rebeccapurple`), 3-digit RGB (`000`), 4-digit ARGB (`5000` = 50% alpha black), 6-digit RGB (`ff8040`), and 8-digit ARGB (`25ff8040` = 25% alpha orange, decimal `00..99`). Invalid colors resolve to transparent white `rgba(255, 255, 255, 0)`.

`Dimension::get` accepts positive numbers (scaled by `dpr`) or relative percentages `0w`–`100w` and `0h`–`100h` against the current image dimensions (not scaled by `dpr`).

## Presets and cache keys

`Server::get_all_params` merges `defaults`, then each comma-separated preset in `p` in order, then explicit query parameters, and strips any unknown keys. `Server::get_cache_path` removes `s` and `p`, sorts remaining keys, and hashes `<source_path>?<sorted_query>` with 64-bit `xxh3` (16 lowercase hex characters).
