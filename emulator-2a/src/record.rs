//! Recording the MR2DA2 analog output AO1 to a CSV file.
//!
//! AO1 is what the 8-bit DAC behind the output port ORG1 puts out: the byte a
//! program writes there divided by 100, so 0.00 V to 2.55 V in 10 mV steps.
//!
//! The voltage only moves when the program writes to that port, so a row is
//! written only when the value actually changes. A polling loop that spins for
//! a million cycles without touching the DAC costs one row, not a million —
//! which is what keeps this cheap enough to leave running during autorun.
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

/// The voltage the DAC behind ORG1 puts out for `byte`.
///
/// The same conversion the board itself does, see
/// [`Board::set_digital_output1`](emulator_2a_lib::machine::Board::set_digital_output1).
pub fn ao1_volts(byte: u8) -> f32 {
    byte as f32 / 100.0
}

/// Writes a `cycle,volts` row for every change of the analog output AO1.
///
/// `cycle` counts the clock edges executed before the sample was taken, so a
/// row at cycle 0 is the voltage the DAC held before the first edge.
#[derive(Debug)]
pub struct Ao1Recorder {
    writer: BufWriter<File>,
    /// The DAC byte the last written row holds. [`None`] until the first
    /// sample, so that an initial 0 V is written rather than mistaken for
    /// "nothing has changed".
    last: Option<u8>,
}

impl Ao1Recorder {
    /// Create `path`, truncating it if it already exists, and write the header.
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut writer = BufWriter::new(File::create(path)?);
        writeln!(writer, "cycle,volts")?;
        Ok(Ao1Recorder { writer, last: None })
    }

    /// Record that the DAC held `byte` after `cycle` clock edges.
    ///
    /// Does nothing if the value has not changed since the last row.
    pub fn sample(&mut self, cycle: usize, byte: u8) -> io::Result<()> {
        if self.last == Some(byte) {
            return Ok(());
        }
        self.last = Some(byte);
        writeln!(self.writer, "{},{:.2}", cycle, ao1_volts(byte))?;
        // Changes are rare, so flushing every one of them costs nothing and
        // means the file is complete even if the emulator never exits cleanly.
        self.writer.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs::read_to_string;

    /// A path in the temporary directory, unique to this test binary and name.
    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("2a-emulator-{}-{}.csv", std::process::id(), name))
    }

    #[test]
    fn the_dac_spans_zero_to_two_and_a_half_volts() {
        assert_eq!(ao1_volts(0), 0.0);
        assert_eq!(ao1_volts(255), 2.55);
    }

    #[test]
    fn only_changes_are_written() {
        let path = temp_path("only-changes");
        let mut recorder = Ao1Recorder::create(&path).unwrap();
        recorder.sample(0, 0).unwrap();
        recorder.sample(1, 0).unwrap();
        recorder.sample(2, 100).unwrap();
        recorder.sample(3, 100).unwrap();
        recorder.sample(4, 255).unwrap();
        drop(recorder);

        assert_eq!(
            read_to_string(&path).unwrap(),
            "cycle,volts\n0,0.00\n2,1.00\n4,2.55\n"
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_value_that_returns_is_written_again() {
        let path = temp_path("returning");
        let mut recorder = Ao1Recorder::create(&path).unwrap();
        recorder.sample(0, 50).unwrap();
        recorder.sample(1, 0).unwrap();
        recorder.sample(2, 50).unwrap();
        drop(recorder);

        assert_eq!(
            read_to_string(&path).unwrap(),
            "cycle,volts\n0,0.50\n1,0.00\n2,0.50\n"
        );
        std::fs::remove_file(&path).ok();
    }
}
