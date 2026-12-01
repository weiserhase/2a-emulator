//! Turning AO1 samples into an oscilloscope picture: trigger, period, time
//! base and the trace itself.
//!
//! Everything here works on volts, as `f64`, indexed by sample. A sample is
//! the DAC level from its own moment up to the next sample's, because that is
//! what the DAC does: it holds the value a program wrote until the next write.

/// Horizontal divisions of the screen.
pub const DIVISIONS: f64 = 10.0;

/// The time per division settings, in seconds: the usual 1-2-5 steps.
pub const TIME_PER_DIV: &[f64] = &[
    10e-6, 20e-6, 50e-6, 100e-6, 200e-6, 500e-6, 1e-3, 2e-3, 5e-3, 10e-3, 20e-3, 50e-3, 100e-3,
    200e-3, 500e-3, 1.0,
];

/// The indices at which `samples` rises through `level`: the sample before
/// is below it, this one at or above it.
pub fn crossings(samples: &[f64], level: f64) -> impl Iterator<Item = usize> + '_ {
    (1..samples.len()).filter(move |&i| samples[i - 1] < level && samples[i] >= level)
}

/// The lowest and highest value in `samples`.
pub fn range(samples: &[f64]) -> Option<(f64, f64)> {
    samples.iter().fold(None, |acc, &v| match acc {
        None => Some((v, v)),
        Some((lo, hi)) => Some((lo.min(v), hi.max(v))),
    })
}

/// Halfway between the lowest and highest value: where an automatic trigger
/// catches any periodic signal. `None` for a flat signal, which has no edges.
pub fn mid_level(samples: &[f64]) -> Option<f64> {
    let (lo, hi) = range(samples)?;
    if hi - lo < 0.015 {
        return None;
    }
    Some((lo + hi) / 2.0)
}

/// The period of `samples` in samples, if it has one.
///
/// The median distance between rising crossings of the middle level, so that
/// a single odd period does not throw it off. Needs at least two periods.
pub fn period(samples: &[f64]) -> Option<f64> {
    let level = mid_level(samples)?;
    let at: Vec<usize> = crossings(samples, level).collect();
    if at.len() < 3 {
        return None;
    }
    let mut lengths: Vec<usize> = at.windows(2).map(|pair| pair[1] - pair[0]).collect();
    lengths.sort_unstable();
    Some(lengths[lengths.len() / 2] as f64)
}

/// How many periods of length `period` (seconds) fit on screen at `time_per_div`.
pub fn periods_on_screen(period: f64, time_per_div: f64) -> f64 {
    DIVISIONS * time_per_div / period
}

/// The time per division (an index into [`TIME_PER_DIV`]) that shows a signal
/// of `period` seconds the way an autoset would: the shortest one that still
/// fits two whole periods.
pub fn auto_time_per_div(period: f64) -> usize {
    TIME_PER_DIV
        .iter()
        .position(|&per_div| periods_on_screen(period, per_div) >= 2.0)
        .unwrap_or(TIME_PER_DIV.len() - 1)
}

/// Where the picture starts, as an index into `samples`.
///
/// The latest crossing of `level` whose picture of `window` samples, with
/// `pre` of them before the crossing, lies entirely within `samples`. Using
/// the latest one keeps the picture current; triggering on the same point of
/// every period keeps it still.
pub fn trigger(samples: &[f64], level: f64, window: f64, pre: f64) -> Option<f64> {
    crossings(samples, level)
        .map(|at| at as f64 - pre)
        .filter(|&start| start >= 0.0 && start + window <= samples.len() as f64)
        .last()
}

/// The trace for `columns` columns of `per_column` samples each, the first
/// starting at `start`: the lowest and highest level in each column.
///
/// Drawing the whole range of each column, rather than one sample per column,
/// is what keeps a squeezed signal from falling apart into spikes. A column
/// narrower than a sample still shows the level held at that moment. Each
/// column also reaches back to where the one before it ended, so that a step
/// between two columns is drawn as an edge rather than as two loose dots.
/// Columns outside of `samples` are `None`.
pub fn trace(
    samples: &[f64],
    start: f64,
    per_column: f64,
    columns: usize,
) -> Vec<Option<(f64, f64)>> {
    let mut before = None;
    (0..columns)
        .map(|column| {
            let from = start + column as f64 * per_column;
            let to = from + per_column;
            if from < 0.0 || from >= samples.len() as f64 {
                before = None;
                return None;
            }
            let first = from.floor() as usize;
            let last = ((to.ceil() as usize).saturating_sub(1)).clamp(first, samples.len() - 1);
            let (lo, hi) = range(&samples[first..=last]).expect("a column has a sample");
            let joined = match before {
                Some(level) => (lo.min(level), hi.max(level)),
                None => (lo, hi),
            };
            before = Some(samples[last]);
            Some(joined)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sampled sine between 0.5 V and 2.0 V, `period` samples long.
    fn sine(period: f64, len: usize) -> Vec<f64> {
        (0..len)
            .map(|i| 1.25 + 0.75 * (i as f64 / period * std::f64::consts::TAU).sin())
            .collect()
    }

    #[test]
    fn the_period_of_a_sine_is_found() {
        let samples = sine(97.6, 2000);
        let found = period(&samples).unwrap();
        assert!((found - 97.6).abs() <= 1.0, "found {}", found);
        assert_eq!(period(&[1.0; 500]), None, "a flat line has no period");
    }

    #[test]
    fn autoset_shows_at_least_two_periods_with_the_shortest_setting() {
        // 492 Hz: 2.03 ms per period, two of them need 0.5 ms/div.
        let index = auto_time_per_div(1.0 / 492.0);
        assert_eq!(TIME_PER_DIV[index], 500e-6);
        assert!(periods_on_screen(1.0 / 492.0, TIME_PER_DIV[index]) >= 2.0);
        assert!(periods_on_screen(1.0 / 492.0, TIME_PER_DIV[index - 1]) < 2.0);
        // Slower than the slowest setting can fit twice: the slowest it is.
        assert_eq!(auto_time_per_div(100.0), TIME_PER_DIV.len() - 1);
    }

    #[test]
    fn the_trigger_picks_the_latest_crossing_that_fits() {
        let samples = sine(100.0, 1000);
        // Rising through the middle at 0, 100, ..., 900.
        let start = trigger(&samples, 1.25, 250.0, 25.0).unwrap();
        assert!((start - (700.0 - 25.0)).abs() <= 1.0, "start {}", start);
        // The picture starts at the same point of the period every time.
        let later = trigger(&samples[..950], 1.25, 250.0, 25.0).unwrap();
        assert_eq!((later - start) % 100.0, 0.0);
        // No crossing, no trigger.
        assert_eq!(trigger(&samples, 3.0, 250.0, 25.0), None);
    }

    #[test]
    fn only_rising_crossings_count() {
        let samples = [0.0, 1.0, 2.0, 1.0, 0.0, 1.0, 2.0];
        assert_eq!(crossings(&samples, 1.5).collect::<Vec<_>>(), [2, 6]);
    }

    #[test]
    fn a_column_shows_the_whole_range_of_its_samples() {
        let samples = [0.0, 2.0, 1.0, 1.5];
        // Two samples per column; the second one reaches back to the 2.0 the
        // first one ended with.
        assert_eq!(
            trace(&samples, 0.0, 2.0, 3),
            [Some((0.0, 2.0)), Some((1.0, 2.0)), None]
        );
    }

    #[test]
    fn narrow_columns_hold_the_level_like_the_dac_does() {
        let samples = [0.5, 1.5];
        // Four columns per sample: the first value holds for four columns.
        let columns = trace(&samples, 0.0, 0.25, 8);
        assert_eq!(columns[..4], [Some((0.5, 0.5)); 4]);
        // The step is drawn once, as an edge, where the new level starts.
        assert_eq!(columns[4], Some((0.5, 1.5)));
        assert_eq!(columns[5..], [Some((1.5, 1.5)); 3]);
        // A column straddling the step spans it too.
        assert_eq!(trace(&samples, 0.75, 0.5, 1), [Some((0.5, 1.5))]);
    }
}
