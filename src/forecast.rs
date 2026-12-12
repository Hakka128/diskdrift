//! When a volume will be full, from the free space its snapshots recorded.
//!
//! The rate is a least-squares line through the points inside the window;
//! the forecast runs from the newest point. Pure functions, times in UTC
//! milliseconds, so callers and tests choose "now".

/// How a volume's free space is changing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Forecast {
    /// Change of free space per day, in bytes: negative while the volume
    /// fills up.
    pub free_bytes_per_day: f64,
    /// When free space reaches zero at that rate; `None` while it is not
    /// shrinking.
    pub full_at_ms: Option<i64>,
    /// How many points the rate rests on.
    pub points: usize,
}

const DAY_MS: f64 = 86_400_000.0;

/// Forecast from `(time_ms, free_bytes)` points, using those no older than
/// `window_ms` before the newest one. Needs at least two points that span
/// at least an hour; `None` otherwise.
pub fn forecast(points: &[(i64, u64)], window_ms: i64) -> Option<Forecast> {
    let newest = points.iter().max_by_key(|(at, _)| *at)?;
    let from = newest.0.saturating_sub(window_ms);
    let used: Vec<(f64, f64)> = points
        .iter()
        .filter(|(at, _)| *at >= from)
        .map(|(at, free)| (((*at - newest.0) as f64) / DAY_MS, *free as f64))
        .collect();
    let earliest = used.iter().map(|(d, _)| *d).fold(f64::INFINITY, f64::min);
    if used.len() < 2 || -earliest * DAY_MS < 3_600_000.0 {
        return None;
    }

    let n = used.len() as f64;
    let mean_d = used.iter().map(|(d, _)| d).sum::<f64>() / n;
    let mean_f = used.iter().map(|(_, f)| f).sum::<f64>() / n;
    let cov: f64 = used.iter().map(|(d, f)| (d - mean_d) * (f - mean_f)).sum();
    let var: f64 = used.iter().map(|(d, _)| (d - mean_d).powi(2)).sum();
    let slope = cov / var;

    let full_at_ms = (slope < 0.0).then(|| {
        let days = newest.1 as f64 / -slope;
        newest
            .0
            .saturating_add((days * DAY_MS).min(i64::MAX as f64 / 2.0).round() as i64)
    });
    Some(Forecast {
        free_bytes_per_day: slope,
        full_at_ms,
        points: used.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;
    const GB: u64 = 1 << 30;

    #[test]
    fn a_steady_decline_reaches_zero_on_the_expected_day() {
        // 100 GB free, 2 GB less each day for 10 days: 80 GB left, 40 days to go.
        let points: Vec<(i64, u64)> = (0..=10)
            .map(|d| (d * DAY, (100 - 2 * d as u64) * GB))
            .collect();
        let f = forecast(&points, 30 * DAY).unwrap();
        assert!(
            (f.free_bytes_per_day + 2.0 * GB as f64).abs() < 1.0,
            "{f:?}"
        );
        assert_eq!(f.full_at_ms, Some(10 * DAY + 40 * DAY));
        assert_eq!(f.points, 11);
    }

    #[test]
    fn growing_free_space_never_fills() {
        let points = [(0, 10 * GB), (DAY, 12 * GB), (2 * DAY, 15 * GB)];
        let f = forecast(&points, 30 * DAY).unwrap();
        assert!(f.free_bytes_per_day > 0.0);
        assert_eq!(f.full_at_ms, None);
    }

    #[test]
    fn only_points_inside_the_window_count() {
        // A big drop long ago, then flat: the 7-day rate sees no decline.
        let points = [
            (0, 500 * GB),
            (20 * DAY, 100 * GB),
            (25 * DAY, 100 * GB),
            (27 * DAY, 100 * GB),
        ];
        let week = forecast(&points, 7 * DAY).unwrap();
        assert_eq!(week.points, 3);
        assert_eq!(week.full_at_ms, None);
        let month = forecast(&points, 30 * DAY).unwrap();
        assert!(month.full_at_ms.is_some());
    }

    #[test]
    fn too_little_history_gives_no_forecast() {
        assert!(forecast(&[], DAY).is_none());
        assert!(forecast(&[(0, GB)], DAY).is_none());
        assert!(
            forecast(&[(0, 2 * GB), (60_000, GB)], DAY).is_none(),
            "one minute apart"
        );
    }
}
