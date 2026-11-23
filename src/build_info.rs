//! Startup banner so a running `hud-server` process can always report
//! exactly when its binary was built. This exists because of a real
//! incident: a server kept answering `/health` for weeks after the
//! source gained an entire authentication system, silently 404-ing every
//! new endpoint. Printing the build time on startup makes a stale
//! long-running process obvious at a glance.

const SECONDS_PER_DAY: i64 = 86_400;

/// The UTC instant this binary was compiled, baked in by `build.rs`.
pub fn build_timestamp_unix() -> i64 {
    env!("BUILD_TIMESTAMP_UNIX").parse().unwrap_or(0)
}

/// Format a Unix timestamp (seconds since epoch, UTC) as `YYYY-MM-DD HH:MM:SS UTC`.
/// Uses Howard Hinnant's `civil_from_days` algorithm so no date/time crate
/// is required for a single startup line.
pub fn format_utc(unix_seconds: i64) -> String {
    let days = unix_seconds.div_euclid(SECONDS_PER_DAY);
    let time_of_day = unix_seconds.rem_euclid(SECONDS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let hour = time_of_day / 3600;
    let minute = (time_of_day % 3600) / 60;
    let second = time_of_day % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// Converts a day count since the Unix epoch into a (year, month, day)
/// civil (Gregorian) calendar date. See:
/// <http://howardhinnant.github.io/date_algorithms.html#civil_from_days>
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day)
}

/// Returns the multi-line startup banner printed when `hud-server` starts.
pub fn startup_banner() -> String {
    let built_at = format_utc(build_timestamp_unix());
    format!(
        "========================================\n Cloud Surf HUD Server\n Build time: {built_at}\n========================================"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_unix_epoch_as_utc_string() {
        // 2024-01-15 08:30:00 UTC
        assert_eq!(format_utc(1_705_307_400), "2024-01-15 08:30:00 UTC");
    }

    #[test]
    fn formats_the_unix_epoch_itself() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00 UTC");
    }

    #[test]
    fn formats_a_recent_known_timestamp() {
        // 2026-11-11 19:00:00 UTC
        assert_eq!(format_utc(1_794_423_600), "2026-11-11 19:00:00 UTC");
    }

    #[test]
    fn banner_contains_the_build_time_label() {
        let banner = startup_banner();
        assert!(banner.contains("Build time:"));
        assert!(banner.contains("Cloud Surf HUD Server"));
    }
}
