//! The byte protocol of the AVR controller on the Minirechner board.
//!
//! This mirrors what `mcontrol` puts on the wire (`mcioc.c`: `iosetcs`,
//! `iowrrd`, `iordnby`). Every command is answered with a reply code, followed
//! by the requested data, if any:
//!
//! ```text
//! short command:  CMD PARAM.. CS1                   -> CODE ~CODE [DATA.. CS]
//! long command:   CMD PARAM.. CS1 PAYLOAD.. CS2 CS2 -> CODE ~CODE [DATA.. CS]
//! ```
//!
//! `CS1` is the one's complement of the byte sum, `CS2` is the byte sum plus
//! 13, as a little-endian 16 bit value.
use std::{fmt, io, time::Duration};

use super::LoadError;

/// Command bytes understood by the controller.
pub mod cmd {
    /// Ask whether the controller is listening.
    pub const HELLO: u8 = 0x9F;
    /// Report board, serial number and firmware version.
    pub const VERSION: u8 = 0xA0;
    /// Report the board base data.
    pub const BOARD_BASE: u8 = 0xA1;
    /// Report the board status.
    pub const BOARD_STATUS: u8 = 0xA7;
    /// Report the extended board data, i.e. the names of the chips.
    pub const BOARD_EXTENDED: u8 = 0xAB;
    /// Report the constants of the DataFlash file system.
    pub const FLASH_INFO: u8 = 0xC5;
    /// Read an FPGA memory.
    pub const DUMP_MEMORY: u8 = 0xCE;
    /// Write an FPGA memory, starting at the address register.
    pub const WRITE_MEMORY: u8 = 0xCB;
    /// Write the master control register.
    pub const WRITE_MCRG: u8 = 0xCC;
    /// Set an FPGA register.
    pub const SET_REGISTER: u8 = 0xCD;
}

/// The only commands this module ever sends.
///
/// The ones that write target volatile state, the others only read.
/// Everything else the controller understands, i.e. writing the DataFlash, the EEPROM or the board
/// parameters, configuring the FPGA, the bootloader, the baud rate or the
/// power supply, can leave the board in a state a power cycle does not fix.
pub const ALLOWED_COMMANDS: [u8; 10] = [
    cmd::HELLO,
    cmd::VERSION,
    cmd::BOARD_BASE,
    cmd::BOARD_STATUS,
    cmd::BOARD_EXTENDED,
    cmd::FLASH_INFO,
    cmd::DUMP_MEMORY,
    cmd::WRITE_MEMORY,
    cmd::WRITE_MCRG,
    cmd::SET_REGISTER,
];

/// Reply code: everything is fine.
pub const REPLY_OK: u8 = 0;
/// Reply codes from here on are warnings.
pub const REPLY_WARNING: u8 = 50;
/// Reply codes from here on are errors.
pub const REPLY_ERROR: u8 = 100;
/// Reply code: the controller does not know the command.
pub const REPLY_UNKNOWN_COMMAND: u8 = 101;

/// One's complement of the byte sum.
pub fn checksum1(bytes: &[u8]) -> u8 {
    !bytes.iter().fold(0u8, |sum, b| sum.wrapping_add(*b))
}

/// Byte sum plus 13, little-endian.
pub fn checksum2(bytes: &[u8]) -> [u8; 2] {
    bytes
        .iter()
        .fold(13u16, |sum, b| sum.wrapping_add(u16::from(*b)))
        .to_le_bytes()
}

/// The checksum that follows data read from the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checksum {
    /// [`checksum1`].
    One,
    /// [`checksum2`].
    Two,
}

impl Checksum {
    fn len(self) -> usize {
        match self {
            Checksum::One => 1,
            Checksum::Two => 2,
        }
    }
    fn matches(self, data: &[u8], checksum: &[u8]) -> bool {
        match self {
            Checksum::One => checksum == [checksum1(data)],
            Checksum::Two => checksum == checksum2(data),
        }
    }
}

/// A complete command, checksums included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    bytes: Vec<u8>,
}

impl Frame {
    /// A command without payload: `bytes` followed by a [`checksum1`].
    pub fn short(bytes: &[u8]) -> Self {
        let mut all = bytes.to_vec();
        all.push(checksum1(bytes));
        Frame { bytes: all }
    }
    /// A command with payload: `header` and its [`checksum1`], then `payload`
    /// and its [`checksum2`].
    pub fn long(header: &[u8], payload: &[u8]) -> Self {
        let mut all = Frame::short(header).bytes;
        all.extend_from_slice(payload);
        all.extend_from_slice(&checksum2(payload));
        Frame { bytes: all }
    }
    /// The command byte.
    pub fn command(&self) -> u8 {
        self.bytes[0]
    }
    /// Everything that goes on the wire.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Display for Frame {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", hex(&self.bytes))
    }
}

/// Format bytes as space separated hex, like mcontrol's log file.
pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{:02X}", b))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Explanation for a reply code of the Minirechner firmware.
///
/// Taken from the board data file `mc_mr2-std-064de.dat` of mcontrol.
pub fn reply_message(code: u8) -> &'static str {
    match code {
        1 => "message available",
        2 => "no macro active",
        3 => "EEPROM is write protected",
        4 => "macro aborted",
        62 => "FPGA design: unknown IDROM version",
        63 => "FPGA design: unknown MCRG version",
        64 => "FPGA design: error in the IDROM",
        101 => "unknown command",
        102 => "timeout while reading the parameters",
        103 => "timeout while reading the data",
        104 => "invalid length of the data record",
        105 => "checksum error in the command",
        106 => "checksum error in the data",
        107 => "unknown subcommand",
        108 => "command not allowed",
        109 => "command not implemented",
        110 => "command not available",
        111 => "invalid value",
        112 => "invalid address",
        113 => "data record too large for the data buffer",
        115 => "invalid position of the CONFIG switch",
        121 => "invalid position of the CLOCK switch",
        125 => "UART receiver framing error",
        126 => "serial input buffer overflow",
        127 => "UART receiver overflow",
        130 => "FPGA design not compatible",
        131 => "FPGA is not switched on",
        132 => "FPGA is not configured",
        180 => "hardware error",
        _ => "no description known",
    }
}

/// A byte channel to the controller.
pub trait Transport {
    /// Write all bytes.
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// Fill `buf` completely or fail, i.e. with [`io::ErrorKind::TimedOut`].
    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()>;
    /// Drop everything received but not yet read.
    fn clear_input(&mut self) -> io::Result<()>;
    /// Wait for the controller.
    fn pause(&mut self, duration: Duration);
}

/// Sends [`Frame`]s and checks the replies.
pub struct Controller<T> {
    port: T,
}

impl<T: Transport> Controller<T> {
    pub fn new(port: T) -> Self {
        Controller { port }
    }
    /// Give the port back.
    #[cfg(test)]
    pub fn into_transport(self) -> T {
        self.port
    }
    /// Write raw bytes without checksum and without reading a reply.
    ///
    /// Only used for the bytes mcontrol sends to bring the controller into a
    /// known state (`0x00`, `0x0D`), which are no commands.
    pub fn write_raw(&mut self, bytes: &[u8]) -> Result<(), LoadError> {
        log::debug!("-> {}", hex(bytes));
        self.port.write_all(bytes).map_err(LoadError::Io)
    }
    pub fn clear_input(&mut self) -> Result<(), LoadError> {
        self.port.clear_input().map_err(LoadError::Io)
    }
    pub fn pause(&mut self, duration: Duration) {
        self.port.pause(duration)
    }
    /// Send `frame` and read the reply code.
    ///
    /// Fails for error codes, logs warnings and notes. The reply code is
    /// returned so that the caller can accept [`REPLY_UNKNOWN_COMMAND`] where
    /// that is fine, i.e. for [`cmd::HELLO`].
    pub fn send_accepting(&mut self, frame: &Frame, accept: &[u8]) -> Result<u8, LoadError> {
        let command = frame.command();
        if !ALLOWED_COMMANDS.contains(&command) {
            return Err(LoadError::CommandNotAllowed(command));
        }
        log::debug!("-> {}", frame);
        self.port
            .write_all(frame.as_bytes())
            .map_err(LoadError::Io)?;
        let mut reply = [0u8; 2];
        self.read(command, &mut reply)?;
        log::debug!("<- {}", hex(&reply));
        let code = reply[0];
        if reply[1] != !code {
            return Err(LoadError::ReplyChecksum { command });
        }
        if accept.contains(&code) {
            return Ok(code);
        }
        if code >= REPLY_ERROR {
            return Err(LoadError::Controller {
                command,
                code,
                message: reply_message(code),
            });
        } else if code >= REPLY_WARNING {
            log::warn!(
                "Command {:02X}: controller warning {}: {}",
                command,
                code,
                reply_message(code)
            );
        } else if code > REPLY_OK {
            log::info!(
                "Command {:02X}: controller note {}: {}",
                command,
                code,
                reply_message(code)
            );
        }
        Ok(code)
    }
    /// Send `frame` and read the reply code, which must not be an error.
    pub fn send(&mut self, frame: &Frame) -> Result<(), LoadError> {
        self.send_accepting(frame, &[]).map(|_| ())
    }
    /// Send `frame`, read the reply code and then `len` bytes of data.
    pub fn request(
        &mut self,
        frame: &Frame,
        len: usize,
        checksum: Checksum,
    ) -> Result<Vec<u8>, LoadError> {
        self.send(frame)?;
        let command = frame.command();
        let mut data = vec![0u8; len + checksum.len()];
        self.read(command, &mut data)?;
        log::debug!("<- {}", hex(&data));
        let (data, received) = data.split_at(len);
        if !checksum.matches(data, received) {
            return Err(LoadError::ReplyChecksum { command });
        }
        Ok(data.to_vec())
    }
    fn read(&mut self, command: u8, buf: &mut [u8]) -> Result<(), LoadError> {
        self.port.read_exact(buf).map_err(|err| match err.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::UnexpectedEof => {
                LoadError::Timeout { command }
            }
            _ => LoadError::Io(err),
        })
    }
}
