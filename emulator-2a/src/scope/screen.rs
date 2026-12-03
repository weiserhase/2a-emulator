//! The oscilloscope screen, the `show scope` part of the interactive emulator.
//!
//! A [`Recording`] holds the latest values of the probed signals, [`Scope`]
//! holds the settings and turns a recording into a [`Picture`], and
//! [`ScopeScreen`] draws that: one lane per probe, triggered on one of them so
//! a periodic signal stands still, with a time base that by default adjusts
//! itself to show a few periods, and with the frequency and period measured.
//!
//! The traces are drawn with braille dots, two by four per character. Every
//! dot column shows the whole range of the samples in it, see
//! [`signal::trace`], so that a signal squeezed into few columns still reads
//! as a signal.
use tui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::Widget,
};

use std::collections::VecDeque;

use super::{
    probe::{Kind, Probe},
    signal::{self, DIVISIONS, TIME_PER_DIV},
};

/// How much of the signal is kept, in seconds: enough for the longest
/// picture, ten seconds at 1 s per division, to find a trigger in it.
const HISTORY: f64 = 22.0;
/// How much of the signal the measurements look at, in seconds.
const ANALYSIS: f64 = 2.0;
/// The part of the picture before the trigger point.
pub const PRE_TRIGGER: f64 = 0.1;
/// The time base [`TIME_PER_DIV`] starts with, until the signal says better.
const INITIAL_TIME_PER_DIV: usize = 6;
/// Columns left of the screen, for the names, the scale and the trigger marker.
const LABEL_WIDTH: u16 = 7;
/// Rows of a lane for a digital signal, when there is room.
const DIGITAL_ROWS: u16 = 2;

/// The colours of the probes' traces, in order.
const PALETTE: &[Color] = &[
    Color::Yellow,
    Color::Cyan,
    Color::Magenta,
    Color::Green,
    Color::LightRed,
    Color::LightBlue,
    Color::White,
    Color::LightGreen,
];
const GRATICULE: Color = Color::DarkGray;
const LABEL: Color = Color::Gray;

/// The latest values of some probes, all sampled at the same moments.
#[derive(Debug)]
pub struct Recording {
    probes: Vec<Probe>,
    channels: Vec<VecDeque<f32>>,
    capacity: usize,
}

impl Recording {
    /// A recording of `probes` at `rate` samples per second.
    pub fn new(probes: Vec<Probe>, rate: f64) -> Self {
        Recording {
            channels: vec![VecDeque::new(); probes.len()],
            probes,
            capacity: (rate * HISTORY) as usize,
        }
    }

    pub fn probes(&self) -> &[Probe] {
        &self.probes
    }

    /// Add one sample of every probe, in the order of [`probes`](Self::probes).
    pub fn push(&mut self, values: impl IntoIterator<Item = f32>) {
        for (channel, value) in self.channels.iter_mut().zip(values) {
            channel.push_back(value);
            if channel.len() > self.capacity {
                channel.pop_front();
            }
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.channels.first().map_or(0, VecDeque::len)
    }

    /// The last `count` samples of `channel`.
    pub fn tail(&self, channel: usize, count: usize) -> Vec<f64> {
        let samples = &self.channels[channel];
        samples
            .range(samples.len() - count.min(samples.len())..)
            .map(|&value| value as f64)
            .collect()
    }
}

/// The scope's settings, its knobs.
#[derive(Debug, Clone)]
pub struct Scope {
    rate: f64,
    /// Index into [`TIME_PER_DIV`].
    time_per_div: usize,
    /// Whether the time base follows the signal.
    auto_time: bool,
    trigger: bool,
    /// The probe to trigger on and measure. If not set, or not probed, the
    /// one with the longest period, see [`Scope::picture`].
    trigger_probe: Option<Probe>,
}

/// One picture: the samples to draw and what was measured on them.
#[derive(Debug, Clone)]
pub struct Picture {
    pub probes: Vec<Probe>,
    /// Per probe, a little more than the picture needs.
    pub traces: Vec<Vec<f64>>,
    /// Where in the traces the picture starts; may be negative while there
    /// is not enough signal yet.
    pub start: f64,
    /// How many samples the picture is wide.
    pub window: f64,
    /// The probe triggered on and measured, as an index into `probes`.
    pub trigger_channel: usize,
    /// Whether this is the newest samples and the levels right now, for a
    /// machine clocked by hand, rather than a triggered picture.
    pub stepping: bool,
    /// The trigger level, if the signal has edges to trigger on.
    pub level: Option<f64>,
    pub triggered: bool,
    /// The period in seconds.
    pub period: Option<f64>,
    /// The lowest and highest value of the recent signal.
    pub range: Option<(f64, f64)>,
}

impl Scope {
    /// A scope for a recording of `rate` samples per second.
    pub fn new(rate: f64) -> Self {
        Scope {
            rate,
            time_per_div: INITIAL_TIME_PER_DIV,
            auto_time: true,
            trigger: true,
            trigger_probe: None,
        }
    }

    /// The time per division, in seconds.
    pub fn per_div(&self) -> f64 {
        TIME_PER_DIV[self.time_per_div]
    }

    /// Set the time per division to the setting closest to `seconds`, and
    /// stop following the signal.
    pub fn set_per_div(&mut self, seconds: f64) {
        let distance = |setting: f64| (setting.ln() - seconds.ln()).abs();
        self.time_per_div = (0..TIME_PER_DIV.len())
            .min_by(|&a, &b| distance(TIME_PER_DIV[a]).total_cmp(&distance(TIME_PER_DIV[b])))
            .expect("there are settings");
        self.auto_time = false;
    }

    /// Let the time base follow the signal again, starting with `picture`.
    pub fn set_auto(&mut self, picture: Option<&Picture>) {
        self.auto_time = true;
        // Settle on the signal now, not only once it looks off.
        if let Some(period) = picture.and_then(|picture| picture.period) {
            self.time_per_div = signal::auto_time_per_div(period);
        }
    }

    pub fn set_trigger(&mut self, on: bool) {
        self.trigger = on;
    }

    /// Trigger on and measure `probe`, and switch the trigger on.
    pub fn set_trigger_probe(&mut self, probe: Probe) {
        self.trigger_probe = Some(probe);
        self.trigger = true;
    }

    /// The picture for a machine clocked by hand: the newest samples of
    /// `recording`, followed by `now`, the probes' levels right now.
    ///
    /// A step is a single clock edge or instruction, far shorter than the
    /// time between two samples. Without `now`, most steps would not show at
    /// all; with it, the right edge always shows where the machine is. Not
    /// triggered, since the newest moment is what matters while stepping.
    pub fn picture_now(&mut self, recording: &Recording, now: &[f32]) -> Picture {
        let mut picture = self.picture(recording);
        for (trace, &level) in picture.traces.iter_mut().zip(now) {
            trace.push(level as f64);
        }
        let len = picture.traces.first().map_or(0, Vec::len);
        // The last sample's column ends at the right edge.
        picture.start = len as f64 - picture.window;
        picture.triggered = false;
        picture.stepping = true;
        picture
    }

    /// The picture of the latest samples of `recording`, adjusting the time
    /// base first if it follows the signal.
    ///
    /// It triggers on the probe chosen with [`set_trigger_probe`], or else on
    /// the one with the longest period. Probes whose signals are tied to it,
    /// like a pin and a counter bit that toggles on every edge of it, repeat
    /// within that period, so the whole picture stands still. Triggering on
    /// the faster one would show the slower one in a different phase every
    /// other time, as a bench oscilloscope would too.
    ///
    /// [`set_trigger_probe`]: Self::set_trigger_probe
    pub fn picture(&mut self, recording: &Recording) -> Picture {
        let analysed = (self.rate * ANALYSIS) as usize;
        let recent: Vec<Vec<f64>> = (0..recording.probes().len())
            .map(|channel| recording.tail(channel, analysed))
            .collect();
        let chosen = self
            .trigger_probe
            .and_then(|probe| recording.probes().iter().position(|&p| p == probe));
        let periods: Vec<Option<f64>> = recent
            .iter()
            .map(|samples| signal::period(samples))
            .collect();
        let trigger_channel = chosen.unwrap_or_else(|| {
            // The longest period; the first probe if none has one.
            (0..periods.len())
                .filter(|&channel| periods[channel].is_some())
                .max_by(|&a, &b| periods[a].unwrap().total_cmp(&periods[b].unwrap()))
                .unwrap_or(0)
        });
        let recent = recent.get(trigger_channel).map_or(&[][..], Vec::as_slice);
        let period = periods
            .get(trigger_channel)
            .copied()
            .flatten()
            .map(|samples| samples / self.rate);
        let level = signal::mid_level(recent);
        if let (true, Some(period)) = (self.auto_time, period) {
            // Only when it is clearly off, so it does not flip back and forth.
            if !(1.5..=6.0).contains(&signal::periods_on_screen(period, self.per_div())) {
                self.time_per_div = signal::auto_time_per_div(period);
            }
        }

        let window = DIVISIONS * self.per_div() * self.rate;
        // Enough to find a trigger: the picture, and somewhat more than a
        // period to find a crossing in. Without a period, a second picture.
        let search = period.map_or(window, |period| 1.5 * period * self.rate);
        let wanted = (window + search) as usize + 1;
        let traces: Vec<Vec<f64>> = (0..recording.probes().len())
            .map(|channel| recording.tail(channel, wanted))
            .collect();
        let shown = traces.get(trigger_channel).map_or(0, Vec::len);
        let free_running = shown as f64 - window;
        let triggered_start = match level {
            Some(level) if self.trigger => signal::trigger(
                &traces[trigger_channel],
                level,
                window,
                PRE_TRIGGER * window,
            ),
            _ => None,
        };
        Picture {
            probes: recording.probes().to_vec(),
            traces,
            start: triggered_start.unwrap_or(free_running),
            window,
            trigger_channel,
            stepping: false,
            level,
            triggered: triggered_start.is_some(),
            period,
            range: signal::range(recent),
        }
    }
}

/// Draws a [`Picture`]: a line of settings and measurements, and below it one
/// lane per probe.
pub struct ScopeScreen<'a> {
    pub scope: &'a Scope,
    pub picture: &'a Picture,
}

impl Widget for ScopeScreen<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let lanes = self.picture.probes.len() as u16;
        if area.width < LABEL_WIDTH + 20 || area.height < 1 + lanes.max(2) {
            buf.set_stringn(
                area.x,
                area.y,
                "Too little room for the oscilloscope",
                area.width as usize,
                Style::default().fg(LABEL),
            );
            return;
        }
        self.render_header(Rect { height: 1, ..area }, buf);
        let screen = Rect {
            y: area.y + 1,
            height: area.height - 1,
            ..area
        };
        let mut y = screen.y;
        for (channel, rows) in self.lane_rows(screen.height).into_iter().enumerate() {
            self.render_lane(
                channel,
                Rect {
                    y,
                    height: rows,
                    ..screen
                },
                buf,
            );
            y += rows;
        }
    }
}

impl ScopeScreen<'_> {
    /// How many rows each lane gets out of `rows`: digital lanes are thin,
    /// the others share the rest.
    fn lane_rows(&self, rows: u16) -> Vec<u16> {
        let digital = |probe: &Probe| probe.kind() == Kind::Digital;
        let probes = &self.picture.probes;
        let thin = probes.iter().filter(|probe| digital(probe)).count() as u16;
        let wide = probes.len() as u16 - thin;
        if wide == 0 {
            return share(rows, thin);
        }
        // Thin lanes get two rows if that leaves the others three each.
        let thin_rows = if rows >= thin * DIGITAL_ROWS + wide * 3 {
            DIGITAL_ROWS
        } else {
            1
        };
        let mut wide_rows = share(rows - thin * thin_rows, wide).into_iter();
        probes
            .iter()
            .map(|probe| {
                if digital(probe) {
                    thin_rows
                } else {
                    wide_rows.next().expect("one per wide lane")
                }
            })
            .collect()
    }

    fn render_header(&self, area: Rect, buf: &mut Buffer) {
        let scope = self.scope;
        let picture = self.picture;
        let bold = Style::default().fg(LABEL).modifier(Modifier::BOLD);
        let plain = Style::default().fg(LABEL);
        let mut x = area.x;
        let mut put = |text: &str, style: Style, buf: &mut Buffer| {
            if x < area.right() {
                buf.set_stringn(x, area.y, text, (area.right() - x) as usize, style);
            }
            x = x.saturating_add(text.chars().count() as u16);
        };
        put(" ", plain, buf);
        put(&format!("{}/div", si(scope.per_div(), "s")), bold, buf);
        put(if scope.auto_time { " auto" } else { "" }, plain, buf);
        let probe = match picture.probes.get(picture.trigger_channel) {
            Some(probe) => *probe,
            None => return,
        };
        let edge = "\u{2191}";
        let trigger = match (scope.trigger, picture.level) {
            _ if picture.stepping => "   stepping: now at the right edge".to_owned(),
            (false, _) => "   trigger off".to_owned(),
            (true, None) => format!("   trigger {} {} (no edges)", probe, edge),
            (true, Some(level)) => format!(
                "   trigger {} {} {}{}",
                probe,
                edge,
                value(probe.kind(), level),
                if picture.triggered { "" } else { " (waiting)" }
            ),
        };
        put(&trigger, plain, buf);
        if let Some(period) = picture.period {
            put(
                &format!(
                    "   {}: f = {}   T = {}",
                    probe,
                    si(1.0 / period, "Hz"),
                    si(period, "s")
                ),
                bold,
                buf,
            );
        }
        if let (Some((lo, hi)), Kind::Analog(_) | Kind::Byte) = (picture.range, probe.kind()) {
            put(
                &format!(
                    "   {} to {}",
                    value(probe.kind(), lo),
                    value(probe.kind(), hi)
                ),
                plain,
                buf,
            );
        }
    }

    fn render_lane(&self, channel: usize, area: Rect, buf: &mut Buffer) {
        let picture = self.picture;
        let probe = picture.probes[channel];
        let kind = probe.kind();
        let color = PALETTE[channel % PALETTE.len()];
        let screen = Rect {
            x: area.x + LABEL_WIDTH,
            width: area.width - LABEL_WIDTH,
            ..area
        };
        let mut dots = Dots::new(screen.width, screen.height);
        let height = dots.height;
        let row = |value: f64| dot_row(kind, height, value);

        // Graticule: ten divisions across ...
        for division in 0..=DIVISIONS as usize {
            let x = division * (dots.width - 1) / DIVISIONS as usize;
            for y in (0..dots.height).step_by(2) {
                dots.grid(x, y);
            }
        }
        // ... and lines along the scale, labelled where there is room.
        let lines: Vec<f64> = match kind {
            Kind::Analog(max) if max > 3.0 => (0..=5).map(f64::from).collect(),
            Kind::Analog(_) => (0..=5).map(|step| step as f64 * 0.5).collect(),
            Kind::Byte => vec![0.0, 64.0, 128.0, 192.0, 255.0],
            Kind::Digital => Vec::new(),
        };
        let roomy = area.height >= 6;
        for &line in &lines {
            let y = row(line);
            for x in (0..dots.width).step_by(4) {
                dots.grid(x, y);
            }
            let label_row = screen.y + (y / 4) as u16;
            let bottom = line == lines[0];
            if (roomy || bottom) && label_row != area.y {
                buf.set_string(
                    area.x,
                    label_row,
                    format!("{:>5} ", scale_label(kind, line)),
                    Style::default().fg(LABEL),
                );
            }
        }
        // The name, in the trace's colour, on the lane's first row.
        buf.set_stringn(
            area.x,
            area.y,
            format!("{:<6}", probe.to_string()),
            LABEL_WIDTH as usize - 1,
            Style::default().fg(color).modifier(Modifier::BOLD),
        );
        if let (true, true, Some(level)) = (
            self.scope.trigger,
            channel == picture.trigger_channel,
            picture.level,
        ) {
            buf.set_string(
                area.x + LABEL_WIDTH - 1,
                screen.y + (row(level) / 4) as u16,
                "\u{25b8}",
                Style::default().fg(color),
            );
        }

        // The trace.
        let per_column = picture.window / dots.width as f64;
        let columns = signal::trace(
            &picture.traces[channel],
            picture.start,
            per_column,
            dots.width,
        );
        for (x, column) in columns.into_iter().enumerate() {
            if let Some((lo, hi)) = column {
                for y in row(hi)..=row(lo) {
                    dots.trace(x, y);
                }
            }
        }
        dots.render(screen, color, buf);
    }
}

/// `total` split into `parts` nearly equal shares, the larger ones first.
fn share(total: u16, parts: u16) -> Vec<u16> {
    (0..parts)
        .map(|part| total / parts + u16::from(part < total % parts))
        .collect()
}

/// A value of a probe of `kind`, with its unit: `1.28 V`, `200`, `1`.
fn value(kind: Kind, value: f64) -> String {
    match kind {
        Kind::Analog(_) => format!("{:.2} V", value),
        Kind::Byte => format!("{:.0}", value),
        Kind::Digital => format!("{:.1}", value),
    }
}

/// The label of a scale line: `2.5 V`, `128`.
fn scale_label(kind: Kind, value: f64) -> String {
    match kind {
        Kind::Analog(_) => format!("{:.1}V", value),
        _ => format!("{:.0}", value),
    }
}

/// A screen of braille dots, two across and four down per character.
struct Dots {
    columns: u16,
    width: usize,
    height: usize,
    /// Per character: the dots of the trace, and those of the graticule.
    trace: Vec<u8>,
    grid: Vec<u8>,
}

impl Dots {
    fn new(columns: u16, rows: u16) -> Self {
        let cells = columns as usize * rows as usize;
        Dots {
            columns,
            width: columns as usize * 2,
            height: rows as usize * 4,
            trace: vec![0; cells],
            grid: vec![0; cells],
        }
    }

    /// The character and bit of the dot at `x`, `y`.
    fn locate(&self, x: usize, y: usize) -> (usize, u8) {
        // Braille numbers its dots down the left column first, then the right,
        // with the bottom row added last.
        const BITS: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
        let cell = (y / 4) * self.columns as usize + x / 2;
        (cell, BITS[x % 2][y % 4])
    }

    fn trace(&mut self, x: usize, y: usize) {
        let (cell, bit) = self.locate(x, y);
        self.trace[cell] |= bit;
    }

    fn grid(&mut self, x: usize, y: usize) {
        let (cell, bit) = self.locate(x, y);
        self.grid[cell] |= bit;
    }

    fn render(&self, area: Rect, trace_color: Color, buf: &mut Buffer) {
        for cell in 0..self.trace.len() {
            let (bits, color) = match (self.trace[cell], self.grid[cell]) {
                (0, 0) => continue,
                (0, grid) => (grid, GRATICULE),
                (trace, _) => (trace, trace_color),
            };
            let symbol = char::from_u32(0x2800 + bits as u32).expect("braille is a char");
            let x = area.x + (cell % self.columns as usize) as u16;
            let y = area.y + (cell / self.columns as usize) as u16;
            buf.get_mut(x, y)
                .set_symbol(symbol.encode_utf8(&mut [0; 4]))
                .set_fg(color);
        }
    }
}

/// The dot row of `value` of a probe of `kind` in a lane `height` dots high.
///
/// Analog values span the lane from 0 at the bottom to the probe's maximum at
/// the top, bytes from 0 to 255. Digital ones keep a dot off either edge, so
/// that a high level does not run into the lane above.
fn dot_row(kind: Kind, height: usize, value: f64) -> usize {
    let bottom = (height - 1) as f64;
    let from_top = match kind {
        Kind::Analog(max) => (max - value) / max * bottom,
        Kind::Byte => (255.0 - value) / 255.0 * bottom,
        Kind::Digital => {
            let margin = if height > 4 { 1.0 } else { 0.0 };
            margin + (1.0 - value) * (bottom - 2.0 * margin)
        }
    };
    from_top.round().clamp(0.0, bottom) as usize
}

/// `value` with an SI prefix and three significant digits: `492 Hz`, `2.03 ms`.
fn si(value: f64, unit: &str) -> String {
    let (scaled, prefix) = match value.abs() {
        v if v >= 1e3 => (value / 1e3, "k"),
        v if v >= 1.0 || v == 0.0 => (value, ""),
        v if v >= 1e-3 => (value * 1e3, "m"),
        _ => (value * 1e6, "\u{b5}"),
    };
    let decimals = match scaled.abs() {
        v if v >= 100.0 => 0,
        v if v >= 10.0 => 1,
        _ => 2,
    };
    let number = format!("{:.*}", decimals, scaled);
    // 1-2-5 settings read better without trailing zeros: `500 µs`, `1 ms`.
    let number = if number.contains('.') {
        number
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    } else {
        number
    };
    format!("{} {}{}", number, prefix, unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_get_a_prefix_and_lose_trailing_zeros() {
        assert_eq!(si(500e-6, "s"), "500 \u{b5}s");
        assert_eq!(si(1e-3, "s"), "1 ms");
        assert_eq!(si(2.0325e-3, "s"), "2.03 ms");
        assert_eq!(si(492.04, "Hz"), "492 Hz");
        assert_eq!(si(24576.0, "Hz"), "24.6 kHz");
        assert_eq!(si(1.0, "s"), "1 s");
    }

    #[test]
    fn values_span_their_lane() {
        let ao = Kind::Analog(2.56);
        assert_eq!(dot_row(ao, 20, 2.56), 0);
        assert_eq!(dot_row(ao, 20, 0.0), 19);
        assert_eq!(dot_row(ao, 20, -1.0), 19);
        assert_eq!(dot_row(Kind::Byte, 20, 255.0), 0);
        // Digital levels stay off the edges of a lane that has room.
        assert_eq!(dot_row(Kind::Digital, 8, 1.0), 1);
        assert_eq!(dot_row(Kind::Digital, 8, 0.0), 6);
        assert_eq!(dot_row(Kind::Digital, 4, 1.0), 0);
    }

    #[test]
    fn braille_dots_land_in_the_right_character() {
        let mut dots = Dots::new(2, 2);
        dots.trace(0, 0);
        dots.trace(3, 7);
        assert_eq!(dots.trace, [0x01, 0, 0, 0x80]);
    }

    #[test]
    fn rows_are_shared_out_largest_first() {
        assert_eq!(share(10, 3), [4, 3, 3]);
        assert_eq!(share(9, 3), [3, 3, 3]);
    }

    #[test]
    fn digital_lanes_are_thin_and_the_rest_share() {
        let probes: Vec<Probe> = ["AO1", "UIO1", "AO2", "FF.0"]
            .iter()
            .map(|name| Probe::parse(name).unwrap())
            .collect();
        let mut scope = Scope::new(1000.0);
        let picture = scope.picture(&Recording::new(probes, 1000.0));
        let screen = ScopeScreen {
            scope: &scope,
            picture: &picture,
        };
        assert_eq!(screen.lane_rows(21), [9, 2, 8, 2]);
        // Too few rows for two-row digital lanes: they get one.
        assert_eq!(screen.lane_rows(7), [3, 1, 2, 1]);
    }

    #[test]
    fn a_recording_forgets_what_is_too_old() {
        // One sample per second, so it holds HISTORY of them.
        let mut recording = Recording::new(vec![Probe::AO1], 1.0);
        for sample in 0..40 {
            recording.push([sample as f32]);
        }
        assert_eq!(recording.len(), HISTORY as usize);
        assert_eq!(recording.tail(0, 1), [39.0]);
    }

    #[test]
    fn a_time_per_div_snaps_to_the_closest_setting() {
        let mut scope = Scope::new(48_000.0);
        scope.set_per_div(450e-6);
        assert_eq!(scope.per_div(), 500e-6);
        scope.set_per_div(1.3e-3);
        assert_eq!(scope.per_div(), 1e-3);
        scope.set_per_div(1e3);
        assert_eq!(scope.per_div(), 1.0);
    }

    /// A recording of a sine on AO1, `period` samples long, and a square of
    /// twice that period on UIO1.
    fn recording(period: f64, len: usize) -> Recording {
        let probes = vec![Probe::AO1, Probe::parse("UIO1").unwrap()];
        let mut recording = Recording::new(probes, 48_000.0);
        for i in 0..len {
            let phase = i as f64 / period;
            let volts = 1.25 + 0.75 * (phase * std::f64::consts::TAU).sin();
            let square = ((phase / 2.0).fract() < 0.5) as u8 as f32;
            recording.push([volts as f32, square]);
        }
        recording
    }

    #[test]
    fn the_picture_is_triggered_and_measured_on_the_chosen_probe() {
        let mut scope = Scope::new(48_000.0);
        scope.set_trigger_probe(Probe::AO1);
        // 492 Hz, like the sine of funktionsgenerator-periode with FD = 1.
        let picture = scope.picture(&recording(97.6, 96_000));
        let period = picture.period.unwrap();
        assert!((1.0 / period - 492.0).abs() < 5.0, "f = {}", 1.0 / period);
        // Autoset: at least two periods, at most six.
        let shown = signal::periods_on_screen(period, scope.per_div());
        assert!((2.0..=6.0).contains(&shown), "{} periods", shown);
        // The time base has settled, so this picture uses it.
        let picture = scope.picture(&recording(97.6, 96_000));
        assert!(picture.triggered);
        assert_eq!(picture.traces.len(), 2);
        // The picture starts a tenth of it before a rising middle crossing.
        let at = (picture.start + PRE_TRIGGER * picture.window).round() as usize;
        let level = picture.level.unwrap();
        let trace = &picture.traces[0];
        assert!(trace[at - 1] < level && trace[at] >= level);
    }

    #[test]
    fn by_default_the_probe_with_the_longest_period_is_triggered_on() {
        let mut scope = Scope::new(48_000.0);
        // AO1 is first, but UIO1 has twice its period.
        let picture = scope.picture(&recording(97.6, 96_000));
        assert_eq!(picture.trigger_channel, 1);
        assert_eq!(picture.level, Some(0.5));
        let period = picture.period.unwrap() * 48_000.0;
        assert!((period - 195.2).abs() <= 1.0, "period {}", period);
    }

    /// A 3 Hz square on UIO1, and FF.0 toggling on each of its rising edges,
    /// like the event counter of v6.
    fn counter(seconds: f64) -> Recording {
        let rate = 48_000.0;
        let probes = vec![Probe::parse("UIO1").unwrap(), Probe::parse("FF.0").unwrap()];
        let mut recording = Recording::new(probes, rate);
        let half = rate / 6.0;
        for i in 0..(seconds * rate) as usize {
            let uio1 = (i as f64 / half) as usize % 2 == 1;
            // Rising edges of UIO1 happen at odd half periods.
            let edges = ((i as f64 / half) as usize).div_ceil(2);
            recording.push([uio1 as u8 as f32, (edges % 2) as f32]);
        }
        recording
    }

    /// The picture's traces from its start, rounded to whole samples.
    fn shown(picture: &Picture) -> Vec<Vec<f64>> {
        let start = picture.start.round() as usize;
        let end = start + picture.window as usize;
        picture
            .traces
            .iter()
            .map(|trace| trace[start..end].to_vec())
            .collect()
    }

    #[test]
    fn a_slow_time_base_still_triggers() {
        let mut scope = Scope::new(48_000.0);
        scope.set_per_div(0.5);
        let picture = scope.picture(&counter(15.0));
        assert!(picture.triggered, "500 ms/div has to trigger too");
    }

    #[test]
    fn a_counter_bit_stands_still_next_to_its_pin() {
        let mut scope = Scope::new(48_000.0);
        let one = scope.picture(&counter(6.0));
        // A third of a period later, as the next frame might be.
        let two = scope.picture(&counter(6.0 + 1.0 / 9.0));
        let three = scope.picture(&counter(6.0 + 1.0 / 3.0));
        assert!(one.triggered && two.triggered && three.triggered);
        // Triggered on FF.0, the slower one, so both lanes repeat exactly.
        assert_eq!(one.trigger_channel, 1);
        assert_eq!(shown(&one), shown(&two));
        assert_eq!(shown(&one), shown(&three));
    }

    #[test]
    fn stepping_shows_the_levels_right_now_at_the_right_edge() {
        let mut scope = Scope::new(48_000.0);
        let recording = recording(97.6, 96_000);
        let picture = scope.picture_now(&recording, &[2.5, 1.0]);
        assert!(picture.stepping && !picture.triggered);
        for trace in &picture.traces {
            let columns = signal::trace(trace, picture.start, picture.window / 100.0, 100);
            // The last column holds the level right now.
            let (_, hi) = columns[99].unwrap();
            assert_eq!(hi, *trace.last().unwrap());
        }
        assert_eq!(picture.traces[0].last(), Some(&2.5));
    }

    #[test]
    fn a_flat_signal_runs_free() {
        let mut scope = Scope::new(48_000.0);
        let mut recording = Recording::new(vec![Probe::AO1], 48_000.0);
        for _ in 0..10_000 {
            recording.push([1.0]);
        }
        let picture = scope.picture(&recording);
        assert!(!picture.triggered);
        assert_eq!(picture.period, None);
        // The latest samples, right-aligned.
        assert_eq!(
            picture.start,
            picture.traces[0].len() as f64 - picture.window
        );
    }
}
