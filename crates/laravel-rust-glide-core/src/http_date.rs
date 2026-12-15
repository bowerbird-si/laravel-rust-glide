//! Pure-Rust RFC 7231 HTTP-date formatting (`D, d M Y H:i:s GMT`) for `Expires` and `Last-Modified`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

const ONE_YEAR_SECONDS: u64 = 31_536_000;

/// Formats a [`SystemTime`] as an RFC 7231 IMF-fixdate in GMT (`Sun, 06 Nov 1994 08:49:37 GMT`).
#[must_use]
pub fn format_http_date(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    format_unix_seconds(secs)
}

/// Formats an HTTP `Expires` header value one year from `now`.
#[must_use]
pub fn format_expires_one_year(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
        .saturating_add(ONE_YEAR_SECONDS);
    format_unix_seconds(secs)
}

fn format_unix_seconds(secs: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];

    let days_since_epoch = secs / 86_400;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    let dow = DAYS[(days_since_epoch % 7) as usize];
    let (year, month, day) = civil_from_days(days_since_epoch as i64);
    let month_name = MONTHS[(month - 1) as usize];

    format!("{dow}, {day:02} {month_name} {year:04} {hour:02}:{minute:02}:{second:02} GMT")
}

// Howard Hinnant's civil-from-days algorithm (public domain), converts days since 1970-01-01 to (Y, M, D).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}
