//! Load programs and microprograms onto a real Minirechner 2a.
//!
//! This replaces the `mcontrol` session
//!
//! ```text
//! > init
//! > ipg write microprogram.csv
//! > asm run program.asm
//! ```
//!
//! with a single call. The board is reached through the USB serial port of
//! its AVR controller. Only the commands that `mcontrol` itself sends for the
//! above are used, and only those, see [`protocol::ALLOWED_COMMANDS`]. They
//! all target volatile memory: a power cycle restores the board.
//!
//! Sequence, as in mcontrol's `INIT`, `MRIPG.MCC` and `MRASM.MCC`:
//!
//! 1. Bring the controller to its power-on baud rate and check that it is a
//!    Minirechner firmware with a Minirechner 2a design loaded.
//! 2. Microprogram, if given (`ipg -nofill write`): stop and reset the CPU,
//!    write the given words into the FPGA RAM.
//! 3. Program, if given (`asm write`): program the error controller with
//!    `*STACKSIZE` and `*PROGRAMSIZE` (designs from 1.3.7.0 on), stop and
//!    reset the CPU, clear the board RAM, write the program bytes.
//! 4. Start the CPU, if requested (`asm run`).
//!
//! Compared against mcontrol 0.7.4.1 on a simulated board, the frames of
//! steps 2 to 4 are byte for byte the same. Step 1 asks less: mcontrol also
//! reads the extended board data and the DataFlash file system info, and
//! switches the baud rate.
use emulator_2a_lib::{
    compiler::ByteCode,
    parser::{Instruction, Line, Programsize, Stacksize},
};
use thiserror::Error;

use std::{fmt, io, time::Duration};

pub mod microprogram;
pub mod protocol;
#[cfg(test)]
mod tests;

pub use microprogram::{Microprogram, MicroprogramError};
use protocol::{cmd, Checksum, Controller, Frame, Transport, REPLY_UNKNOWN_COMMAND};

/// Baud rate the controller uses after power-on. mcontrol would switch to a
/// faster one, we stay here so that nothing about the controller changes.
pub const BAUD_RATE: u32 = 9600;
/// mcontrol's default I/O timeout.
pub const TIMEOUT: Duration = Duration::from_millis(2000);
/// Time the controller needs to fall back to its power-on baud rate after a
/// framing error (`WAITPOBR` in mcontrol).
const POWER_ON_BAUD_DELAY: Duration = Duration::from_millis(300);

/// Firmware versions MRASM.MCC accepts.
const FIRMWARE_VERSIONS: std::ops::RangeInclusive<u16> = 0x0640..=0x0649;
/// Design versions MRASM.MCC accepts.
const DESIGN_VERSIONS: std::ops::RangeInclusive<u16> = 0x1200..=0x1399;
/// Design type of the Minirechner 2a.
const DESIGN_MR2A: u16 = 0x0202;
/// Design type of the Minirechner 2tw, which runs 2a programs.
const DESIGN_MR2TW: u16 = 0x0203;
/// First 2a design with a programmable error controller.
const DESIGN_ERRCTR_V2: u16 = 0x1370;

/// Master control register: stop and reset the CPU, the controller has access.
const MCRG_RESET: u16 = 0x0700;
/// Master control register: CPU runs, keys and switches are enabled.
const MCRG_RUN: u16 = 0x0400;

/// Everything that can go wrong while talking to the board.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("Serial port: {_0}")]
    Io(#[source] io::Error),
    #[error("The serial port could not be opened: {_0}")]
    Open(String),
    #[error("No answer from the controller to command {command:02X}. Is the board connected and switched on?")]
    Timeout { command: u8 },
    #[error("The controller's answer to command {command:02X} has a wrong checksum")]
    ReplyChecksum { command: u8 },
    #[error("The controller rejected command {command:02X} with error {code}: {message}")]
    Controller {
        command: u8,
        code: u8,
        message: &'static str,
    },
    #[error("Refusing to send command {_0:02X}, it is not needed for loading and could change the board permanently")]
    CommandNotAllowed(u8),
    #[error("The controller does not run the Minirechner firmware (firmware {_0:06X})")]
    NotMinirechnerFirmware(u32),
    #[error("Firmware version {} is not supported (supported: {} to {})",
            version(*.0), version(*FIRMWARE_VERSIONS.start()), version(*FIRMWARE_VERSIONS.end()))]
    FirmwareVersion(u16),
    #[error("The controller sent unexpected data: {_0}")]
    Protocol(String),
    #[error("The FPGA is switched off")]
    FpgaOff,
    #[error("The FPGA is not configured")]
    FpgaNotConfigured,
    #[error("The FPGA runs design {_0:04X}, not a Minirechner 2a (0202 or 0203)")]
    NotMinirechner2a(u16),
    #[error("Design version {} is not supported (supported: {} to {})",
            version(*.0), version(*DESIGN_VERSIONS.start()), version(*DESIGN_VERSIONS.end()))]
    DesignVersion(u16),
    #[error("The design has no writable {_0}")]
    NoMemory(MemoryKind),
    #[error("{what} needs {needed} words, but the {memory} only has {available}")]
    TooLarge {
        what: &'static str,
        memory: MemoryKind,
        needed: usize,
        available: usize,
    },
    #[error("Microprogram word {value:#X} at address {address} does not fit the {bits} bit wide microprogram RAM")]
    WordTooWide { address: u16, value: u32, bits: u32 },
}

/// Format a version number like mcontrol does: `0x1370` -> `1.3.7.0`.
pub fn version(v: u16) -> String {
    format!(
        "{}.{}.{}.{}",
        v >> 12,
        (v >> 8) & 0xF,
        (v >> 4) & 0xF,
        v & 0xF
    )
}

/// The two memories of the Minirechner design.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryKind {
    /// The FPGA RAM holding the microprogram (`FRAM` in mcontrol).
    Microprogram,
    /// The board RAM holding program and data (`BRAM` in mcontrol).
    Program,
}

impl MemoryKind {
    /// Index of the memory, as in mcontrol's `bmreg[]`.
    fn index(self) -> u8 {
        match self {
            MemoryKind::Microprogram => 0,
            MemoryKind::Program => 8,
        }
    }
}

impl fmt::Display for MemoryKind {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            MemoryKind::Microprogram => write!(f, "microprogram RAM"),
            MemoryKind::Program => write!(f, "program RAM"),
        }
    }
}

/// Size of one memory, as the FPGA design describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    /// Number of RAM words, without the I/O area at the top.
    pub words: usize,
    /// Bytes per word.
    pub word_bytes: usize,
    /// Whether the controller may write the memory.
    pub writable: bool,
}

/// What the controller reported about the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardInfo {
    /// Firmware type and version, i.e. `0x410640`.
    pub firmware: u32,
    /// Design type, `0x0202` for the Minirechner 2a.
    pub design_type: u16,
    /// Design version, i.e. `0x1370`.
    pub design_version: u16,
    /// Length of the controller's data buffer in bytes.
    pub buffer_len: usize,
    /// The FPGA RAM holding the microprogram.
    pub microprogram_ram: Option<Memory>,
    /// The board RAM holding the program.
    pub program_ram: Option<Memory>,
}

impl BoardInfo {
    /// A Minirechner 2a 1.3.7.0 as mcontrol sees it, for dry runs.
    ///
    /// The buffer length is a guess, a real board reports its own.
    pub fn assumed() -> Self {
        BoardInfo {
            firmware: 0x41_0640,
            design_type: DESIGN_MR2A,
            design_version: DESIGN_ERRCTR_V2,
            buffer_len: 64,
            microprogram_ram: Some(Memory {
                words: 512,
                word_bytes: 4,
                writable: true,
            }),
            program_ram: Some(Memory {
                words: 0xF0,
                word_bytes: 1,
                writable: true,
            }),
        }
    }
    /// Whether the error controller takes stack and program size.
    pub fn has_memsize_limits(&self) -> bool {
        self.design_type == DESIGN_MR2A && self.design_version >= DESIGN_ERRCTR_V2
    }
    fn memory(&self, kind: MemoryKind) -> Result<Memory, LoadError> {
        let memory = match kind {
            MemoryKind::Microprogram => self.microprogram_ram,
            MemoryKind::Program => self.program_ram,
        };
        match memory {
            Some(memory) if memory.writable && memory.words > 0 => Ok(memory),
            _ => Err(LoadError::NoMemory(kind)),
        }
    }
}

impl fmt::Display for BoardInfo {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let name = match self.design_type {
            DESIGN_MR2TW => "Minirechner 2tw",
            _ => "Minirechner 2a",
        };
        write!(
            f,
            "{} {}, firmware {}",
            name,
            version(self.design_version),
            version(self.firmware as u16)
        )
    }
}

/// A connected Minirechner 2a.
pub struct Minirechner<T> {
    controller: Controller<T>,
    info: BoardInfo,
}

impl<T: Transport> Minirechner<T> {
    /// Bring the controller into a known state and check the board, like
    /// mcontrol's `INIT`.
    pub fn connect(port: T) -> Result<Self, LoadError> {
        let mut controller = Controller::new(port);
        // A 0x00 at the wrong baud rate is a framing error, after which the
        // controller falls back to its power-on baud rate.
        controller.write_raw(&[0x00])?;
        controller.pause(POWER_ON_BAUD_DELAY);
        controller.clear_input()?;
        // Bytes that do nothing, to end whatever the controller was reading.
        controller.write_raw(&[0x0D; 5])?;
        controller.send_accepting(&Frame::short(&[cmd::HELLO]), &[REPLY_UNKNOWN_COMMAND])?;
        let info = read_board_info(&mut controller)?;
        Ok(Minirechner { controller, info })
    }
    /// Use `port` without asking the board, i.e. for a dry run.
    pub fn assume(port: T, info: BoardInfo) -> Self {
        Minirechner {
            controller: Controller::new(port),
            info,
        }
    }
    /// What the board reported in [`Self::connect`].
    pub fn info(&self) -> &BoardInfo {
        &self.info
    }
    /// Give the port back.
    #[cfg(test)]
    pub fn into_transport(self) -> T {
        self.controller.into_transport()
    }
    /// Stop and reset the CPU and give the controller access to the memories.
    pub fn reset_cpu(&mut self) -> Result<(), LoadError> {
        self.write_mcrg(MCRG_RESET)
    }
    /// Start the CPU and hand the keys and switches back to the user.
    pub fn run_cpu(&mut self) -> Result<(), LoadError> {
        self.write_mcrg(MCRG_RUN)
    }
    /// Program the error controller with the limits of `*STACKSIZE` and
    /// `*PROGRAMSIZE` (`CMAC DO ERRCTR MEMSIZE stack program`).
    ///
    /// `program` is the program size with `AUTO` already resolved, `None`
    /// leaves the setting unchanged. Does nothing if both are unchanged.
    pub fn set_memory_limits(
        &mut self,
        stack: Stacksize,
        program: Option<u8>,
    ) -> Result<(), LoadError> {
        let (stack_bits, stack_size) = match stack {
            Stacksize::NotSet => (0b0000_1000, None),
            Stacksize::_0 => (0b0000_0000, Some(0)),
            Stacksize::_16 => (0b0000_0100, Some(16)),
            Stacksize::_32 => (0b0000_0101, Some(32)),
            Stacksize::_48 => (0b0000_0110, Some(48)),
            Stacksize::_64 => (0b0000_0111, Some(64)),
        };
        let (program_bits, program_size) = match program {
            None => (0b1000_0000, 0),
            Some(0) => (0b0100_0000, 0xEF),
            Some(size) => (0b0100_0000, size),
        };
        if stack_size.is_none() && program.is_none() {
            return Ok(());
        }
        // byte0 = 0x80: do not touch the enable and blink settings.
        self.controller.send(&Frame::long(
            &[cmd::SET_REGISTER, 0x06, 0x37],
            &[0x80, stack_bits | program_bits, program_size],
        ))?;
        // What CMAC DO appends: the master control register back to its
        // global value.
        self.controller
            .send(&Frame::short(&[cmd::WRITE_MCRG, 0xE0, 0x00, 0x00]))
    }
    /// Fill `count` words of `kind`, starting at word address `start`, with
    /// `value` (`MFILL`).
    pub fn fill_memory(
        &mut self,
        kind: MemoryKind,
        start: usize,
        count: usize,
        value: u32,
    ) -> Result<(), LoadError> {
        let memory = self.info.memory(kind)?;
        if start + count > memory.words {
            return Err(LoadError::TooLarge {
                what: "The fill",
                memory: kind,
                needed: start + count,
                available: memory.words,
            });
        }
        self.set_address(start)?;
        let count = (count as u32).to_le_bytes();
        // 0x40: fill with the one word that follows.
        self.controller.send(&Frame::long(
            &[
                cmd::WRITE_MEMORY,
                0x50 + kind.index(),
                memory.word_bytes as u8,
                count[0],
                count[1],
                count[2],
            ],
            &value.to_le_bytes()[..memory.word_bytes],
        ))
    }
    /// Write `words` into `kind`, starting at word address `start`.
    ///
    /// Words are sent little-endian with the width the design reports. The
    /// CPU should be stopped, see [`Self::reset_cpu`].
    pub fn write_memory(
        &mut self,
        kind: MemoryKind,
        start: usize,
        words: &[u32],
    ) -> Result<(), LoadError> {
        let memory = self.info.memory(kind)?;
        if start + words.len() > memory.words {
            return Err(LoadError::TooLarge {
                what: "The data",
                memory: kind,
                needed: start + words.len(),
                available: memory.words,
            });
        }
        // mcontrol leaves 4 bytes of the buffer free.
        let words_per_block = (self.info.buffer_len.saturating_sub(4) / memory.word_bytes).max(1);
        for (nr, block) in words.chunks(words_per_block).enumerate() {
            self.set_address(start + nr * words_per_block)?;
            let count = (block.len() as u16).to_le_bytes();
            let data: Vec<u8> = block
                .iter()
                .flat_map(|word| word.to_le_bytes()[..memory.word_bytes].to_vec())
                .collect();
            self.controller.send(&Frame::long(
                &[
                    cmd::WRITE_MEMORY,
                    0x10 + kind.index(),
                    memory.word_bytes as u8,
                    count[0],
                    count[1],
                    0x00,
                ],
                &data,
            ))?;
        }
        Ok(())
    }
    /// Clear the program RAM and write the `runs` of bytes, `(address,
    /// bytes)`, like `ASM WRITE` (`MFILL BRAM 0`, then `MFWRITE BRAM`).
    pub fn write_program(&mut self, runs: &[(usize, Vec<u8>)]) -> Result<(), LoadError> {
        let memory = self.info.memory(MemoryKind::Program)?;
        let end = runs
            .iter()
            .map(|(start, bytes)| start + bytes.len())
            .max()
            .unwrap_or(0);
        if end > memory.words {
            return Err(LoadError::TooLarge {
                what: "The program",
                memory: MemoryKind::Program,
                needed: end,
                available: memory.words,
            });
        }
        self.fill_memory(MemoryKind::Program, 0, memory.words, 0)?;
        for (start, bytes) in runs {
            let words: Vec<u32> = bytes.iter().map(|b| u32::from(*b)).collect();
            self.write_memory(MemoryKind::Program, *start, &words)?;
        }
        Ok(())
    }
    /// Write the words of `microprogram`, leaving all other addresses alone.
    pub fn write_microprogram(&mut self, microprogram: &Microprogram) -> Result<(), LoadError> {
        let memory = self.info.memory(MemoryKind::Microprogram)?;
        let bits = 8 * memory.word_bytes as u32;
        for (&address, &value) in microprogram.words() {
            if bits < 32 && value >> bits != 0 {
                return Err(LoadError::WordTooWide {
                    address,
                    value,
                    bits,
                });
            }
        }
        for (start, words) in microprogram.runs() {
            self.write_memory(MemoryKind::Microprogram, usize::from(start), &words)?;
        }
        Ok(())
    }
    /// Set the address register (register 2, 3 bytes), data direct, CPU
    /// stopped.
    fn set_address(&mut self, address: usize) -> Result<(), LoadError> {
        let address = (address as u32).to_le_bytes();
        self.controller.send(&Frame::long(
            &[cmd::SET_REGISTER, 0x72, 0x32],
            &address[..3],
        ))
    }
    fn write_mcrg(&mut self, value: u16) -> Result<(), LoadError> {
        let [low, high] = value.to_le_bytes();
        // 0xC0: write only the two bytes of the master control register.
        self.controller
            .send(&Frame::short(&[cmd::WRITE_MCRG, 0xC0, low, high]))
    }
}

/// What to put onto the board.
pub struct Upload<'a> {
    pub program: Option<&'a ByteCode>,
    pub microprogram: Option<&'a Microprogram>,
    /// Start the CPU afterwards.
    pub run: bool,
}

impl Upload<'_> {
    /// Perform the upload on a connected board.
    ///
    /// Sends exactly what `ipg -nofill write` followed by `asm write` (or
    /// `asm run`) sends in mcontrol.
    pub fn perform<T: Transport>(&self, board: &mut Minirechner<T>) -> Result<(), LoadError> {
        if let Some(microprogram) = self.microprogram {
            board.reset_cpu()?;
            board.write_microprogram(microprogram)?;
        }
        if let Some(program) = self.program {
            if board.info().has_memsize_limits() {
                board.set_memory_limits(program.stacksize, resolve_programsize(program))?;
            } else if program.stacksize != Stacksize::NotSet
                || program.programsize != Programsize::NotSet
            {
                log::warn!(
                    "*STACKSIZE and *PROGRAMSIZE are ignored, design {} has no \
                     programmable error controller",
                    version(board.info().design_version)
                );
            }
        }
        if let Some(program) = self.program {
            board.reset_cpu()?;
            board.write_program(&program_runs(program))?;
        }
        if self.run {
            board.run_cpu()?;
        }
        Ok(())
    }
}

/// The bytes of `program` as runs of consecutive addresses, `(address,
/// bytes)`.
///
/// Like MRASM's listing, `.ORG` gaps and `.BYTE` space are not part of it:
/// they keep the 0 the program RAM is cleared with.
fn program_runs(program: &ByteCode) -> Vec<(usize, Vec<u8>)> {
    let mut runs: Vec<(usize, Vec<u8>)> = vec![];
    let mut address = 0usize;
    for (line, bytes) in &program.lines {
        let start = address;
        address += bytes.len();
        let reserved = matches!(
            line,
            Line::Instruction(Instruction::AsmOrigin(_) | Instruction::AsmByte(_), _)
        );
        if reserved || bytes.is_empty() {
            continue;
        }
        match runs.last_mut() {
            Some((run_start, run)) if *run_start + run.len() == start => run.extend(bytes),
            _ => runs.push((start, bytes.clone())),
        }
    }
    runs
}

/// The program size for the error controller, the way MRASM computes it.
///
/// `AUTO` becomes the address of the last instruction byte, plus one unless
/// the last instruction in the source is a relative jump (MRASM: "JR, Jcc
/// zaehlen PC nicht weiter"). Constants and variables do not count. This
/// differs from the emulator's `Machine::load`, which uses the number of
/// program bytes.
fn resolve_programsize(program: &ByteCode) -> Option<u8> {
    match program.programsize {
        Programsize::Size(size) => Some(size),
        Programsize::Auto => {
            let mut address = 0usize;
            let mut last_instruction_byte = 0usize;
            let mut last_is_relative_jump = false;
            for (line, bytes) in &program.lines {
                address += bytes.len();
                if let Line::Instruction(instruction, _) = line {
                    if is_machine_instruction(instruction) {
                        last_instruction_byte = last_instruction_byte.max(address - 1);
                        last_is_relative_jump = is_relative_jump(instruction);
                    }
                }
            }
            let size = last_instruction_byte + usize::from(!last_is_relative_jump);
            Some(size.min(0xFF) as u8)
        }
        Programsize::NotSet => None,
    }
}

/// Whether MRASM counts `instruction` as a command, not as a directive.
fn is_machine_instruction(instruction: &Instruction) -> bool {
    use Instruction::*;
    !matches!(
        instruction,
        AsmOrigin(_)
            | AsmByte(_)
            | AsmDefineBytes(_)
            | AsmDefineWords(_)
            | AsmEquals(..)
            | AsmStacksize(_)
            | AsmProgramsize(_)
    )
}

/// JR and the conditional jumps, category 0x2000/0x4000 in MRASM.
fn is_relative_jump(instruction: &Instruction) -> bool {
    use Instruction::*;
    matches!(
        instruction,
        Jr(_) | Jcs(_) | Jcc(_) | Jzs(_) | Jzc(_) | Jns(_) | Jnc(_)
    )
}

/// Ask the controller about firmware, buffer and FPGA design.
fn read_board_info<T: Transport>(controller: &mut Controller<T>) -> Result<BoardInfo, LoadError> {
    // Board type (2), serial number (2), firmware (3), date (3).
    let version_data = controller.request(&Frame::short(&[cmd::VERSION]), 10, Checksum::One)?;
    let firmware = u32::from(version_data[4])
        | u32::from(version_data[5]) << 8
        | u32::from(version_data[6]) << 16;
    if firmware & 0xBF_0000 != 0x01_0000 {
        return Err(LoadError::NotMinirechnerFirmware(firmware));
    }
    if !FIRMWARE_VERSIONS.contains(&(firmware as u16)) {
        return Err(LoadError::FirmwareVersion(firmware as u16));
    }
    if firmware & 0x40_0000 == 0 {
        return Err(LoadError::Protocol(
            "the firmware does not use the standardized commands".into(),
        ));
    }

    // Versions and lengths of the other messages.
    let versions =
        controller.request(&Frame::short(&[cmd::BOARD_BASE, 0x01]), 12, Checksum::Two)?;
    let base_len = usize::from(versions[2]) | usize::from(versions[3]) << 8;
    let status_version = versions[6];
    let status_count = usize::from(versions[7]);

    // Base data, "firmware: commands, buffer" starts at byte 40.
    const BUFFER_LEN_AT: usize = 44;
    if base_len < BUFFER_LEN_AT + 2 {
        return Err(LoadError::Protocol(format!(
            "board base data too short ({} bytes)",
            base_len
        )));
    }
    let base = controller.request(
        &Frame::short(&[cmd::BOARD_BASE, 0x02]),
        base_len,
        Checksum::Two,
    )?;
    let buffer_len = usize::from(base[BUFFER_LEN_AT]) | usize::from(base[BUFFER_LEN_AT + 1]) << 8;

    // Lengths of the status messages. Message i is selected by bit i + 1.
    const FPGA_STATUS: usize = 5;
    if status_version != 1 || status_count < FPGA_STATUS + 2 {
        return Err(LoadError::Protocol(format!(
            "unknown status message format (version {}, {} messages)",
            status_version, status_count
        )));
    }
    let lengths = controller.request(
        &Frame::short(&[cmd::BOARD_STATUS, 0x01, 0x00, 0x00, 0x00]),
        (status_count - 1) * 2,
        Checksum::Two,
    )?;
    let fpga_len =
        u16::from(lengths[2 * FPGA_STATUS]) | u16::from(lengths[2 * FPGA_STATUS + 1]) << 8;
    if fpga_len == 0 || fpga_len & 0x8000 != 0 {
        return Err(LoadError::Protocol("no FPGA status available".into()));
    }
    let mask = 1u16 << (FPGA_STATUS + 1);
    let [mask_low, mask_high] = mask.to_le_bytes();
    let fpga = controller.request(
        &Frame::short(&[cmd::BOARD_STATUS, mask_low, mask_high, 0x00, 0x00]),
        usize::from(fpga_len),
        Checksum::Two,
    )?;
    parse_fpga_status(firmware, buffer_len, &fpga)
}

/// Interpret the FPGA part of the board status (`mcckstat` in mcontrol).
fn parse_fpga_status(
    firmware: u32,
    buffer_len: usize,
    fpga: &[u8],
) -> Result<BoardInfo, LoadError> {
    let byte = |i: usize| -> Result<u8, LoadError> {
        fpga.get(i).copied().ok_or_else(|| {
            LoadError::Protocol(format!("FPGA status too short ({} bytes)", fpga.len()))
        })
    };
    let flags = byte(2)?;
    if flags & 0x01 == 0 {
        return Err(LoadError::FpgaOff);
    }
    if flags & 0x02 == 0 {
        return Err(LoadError::FpgaNotConfigured);
    }
    // USERCODE: version (2), design code, design type (bit 7: standard IDROM).
    let design_version = u16::from(byte(16)?) | u16::from(byte(17)?) << 8;
    let type_byte = byte(19)?;
    let design_type = u16::from(type_byte & 0x7F) << 8 | u16::from(byte(18)?);
    if design_type != DESIGN_MR2A && design_type != DESIGN_MR2TW {
        return Err(LoadError::NotMinirechner2a(design_type));
    }
    if !DESIGN_VERSIONS.contains(&design_version) {
        return Err(LoadError::DesignVersion(design_version));
    }
    if type_byte & 0x80 == 0 {
        return Err(LoadError::Protocol(
            "the design has no standard IDROM, its memories are unknown".into(),
        ));
    }
    // Number of memories: internal (FPGA) low nibble, external (board) high.
    let counts = byte(27)?;
    let memory = |index: usize, present: bool| -> Result<Option<Memory>, LoadError> {
        let v1 = byte(32 + 2 * index)?;
        let v2 = byte(33 + 2 * index)?;
        if !present {
            return Ok(None);
        }
        let total = 1usize << (v1 & 0x1F);
        let io = match v2 & 0x1F {
            0 => 0,
            n => {
                let io = 1usize << (n - 1);
                if v2 & 0x20 != 0 {
                    io + io / 2
                } else {
                    io
                }
            }
        };
        Ok(Some(Memory {
            words: total.saturating_sub(io),
            word_bytes: usize::from((v1 >> 5) & 0x07) + 1,
            writable: (v2 >> 6) & 0x02 != 0,
        }))
    };
    Ok(BoardInfo {
        firmware,
        design_type,
        design_version,
        buffer_len,
        microprogram_ram: memory(MemoryKind::Microprogram.index().into(), counts & 0x0F > 0)?,
        program_ram: memory(MemoryKind::Program.index().into(), counts >> 4 > 0)?,
    })
}

/// A serial port as [`Transport`].
pub struct SerialTransport(Box<dyn serialport::SerialPort>);

impl SerialTransport {
    /// Open `path` with the settings mcontrol uses: 8N1, no flow control.
    pub fn open(path: &str) -> Result<Self, LoadError> {
        serialport::new(path, BAUD_RATE)
            .data_bits(serialport::DataBits::Eight)
            .parity(serialport::Parity::None)
            .stop_bits(serialport::StopBits::One)
            .flow_control(serialport::FlowControl::None)
            .timeout(TIMEOUT)
            .open()
            .map(SerialTransport)
            .map_err(|err| LoadError::Open(format!("{}: {}", path, err)))
    }
}

impl Transport for SerialTransport {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        io::Write::write_all(&mut self.0, bytes)?;
        io::Write::flush(&mut self.0)
    }
    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        io::Read::read_exact(&mut self.0, buf)
    }
    fn clear_input(&mut self) -> io::Result<()> {
        self.0
            .clear(serialport::ClearBuffer::Input)
            .map_err(io::Error::from)
    }
    fn pause(&mut self, duration: Duration) {
        std::thread::sleep(duration)
    }
}

/// A [`Transport`] that prints every frame instead of sending it and answers
/// every command with "ok".
#[derive(Default)]
pub struct DryRun;

impl Transport for DryRun {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        println!("-> {}", protocol::hex(bytes));
        Ok(())
    }
    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        // Only reply codes are read in a dry run.
        buf.copy_from_slice(&[protocol::REPLY_OK, !protocol::REPLY_OK][..buf.len()]);
        Ok(())
    }
    fn clear_input(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn pause(&mut self, _: Duration) {}
}
