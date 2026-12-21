use super::{protocol::*, *};
use crate::helpers::compile_source;
use emulator_2a_lib::machine::mr2i::Mr2iProgram;

use std::collections::VecDeque;

/// Records what is written and replies from a script.
#[derive(Default)]
struct Mock {
    written: Vec<u8>,
    replies: VecDeque<u8>,
    /// Answer like a healthy [`BoardInfo::assumed`] board, without a script.
    healthy: bool,
}

impl Mock {
    fn healthy() -> Self {
        Mock {
            healthy: true,
            ..Mock::default()
        }
    }
    fn replying(chunks: &[Vec<u8>]) -> Self {
        Mock {
            written: vec![],
            replies: chunks.iter().flatten().copied().collect(),
            healthy: false,
        }
    }
}

impl Transport for Mock {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.written.extend_from_slice(bytes);
        Ok(())
    }
    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        if self.healthy {
            assumed_reply(buf);
            return Ok(());
        }
        if self.replies.len() < buf.len() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        for byte in buf.iter_mut() {
            *byte = self.replies.pop_front().unwrap();
        }
        Ok(())
    }
    fn clear_input(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn pause(&mut self, _: Duration) {}
}

fn ok() -> Vec<u8> {
    vec![REPLY_OK, !REPLY_OK]
}

fn with_checksum1(mut data: Vec<u8>) -> Vec<u8> {
    let checksum = checksum1(&data);
    data.push(checksum);
    data
}

fn with_checksum2(mut data: Vec<u8>) -> Vec<u8> {
    let checksum = checksum2(&data);
    data.extend_from_slice(&checksum);
    data
}

/// Replies of a Minirechner 2a 1.3.7.0 with firmware 0.6.4.0.
fn board_replies() -> Vec<Vec<u8>> {
    let mut version = vec![0; 10];
    version[4] = 0x40;
    version[5] = 0x06;
    version[6] = 0x41;
    let mut versions = vec![0; 12];
    versions[0] = 1; // version of this message
    versions[1] = 2; // version of the base data
    versions[2] = 64; // length of the base data
    versions[6] = 1; // version of the status messages
    versions[7] = 8; // number of status messages
    let mut base = vec![0; 64];
    base[44] = 36; // buffer length
    let mut lengths = vec![0; 14];
    lengths[10] = 64; // FPGA status
    let mut fpga = vec![0; 64];
    fpga[2] = 0x03; // on, configured
    fpga[16] = 0x70; // version 1.3.7.0
    fpga[17] = 0x13;
    fpga[18] = 0x02; // design code
    fpga[19] = 0x82; // design type 02, standard IDROM
    fpga[27] = 0x11; // one board RAM, one FPGA RAM
    fpga[32] = 3 << 5 | 9; // FPGA RAM: 32 bit, 512 words
    fpga[33] = 0x80; // writable, no I/O
    fpga[48] = 8; // board RAM: 8 bit, 256 words
    fpga[49] = 0x80 | 5; // writable, 16 words I/O
    vec![
        ok(),
        ok(),
        with_checksum1(version),
        ok(),
        with_checksum2(versions),
        ok(),
        with_checksum2(base),
        ok(),
        with_checksum2(lengths),
        ok(),
        with_checksum2(fpga.clone()),
        // Before reading the instruction set version: status again.
        ok(),
        with_checksum2(fpga),
        ok(),
        with_checksum2(vec![0x00, 0x04, 0x00, 0x00]),
    ]
}

/// Index of the first FPGA status in [`board_replies`].
const FPGA_REPLY: usize = 10;

#[test]
fn checksums_match_mcontrol() {
    // iosetcs(1): one's complement of the byte sum.
    assert_eq!(checksum1(&[0xCC, 0xC0, 0x00, 0x07]), 0x6C);
    assert_eq!(checksum1(&[cmd::HELLO]), 0x60);
    // iosetcs(2): byte sum + 13, low byte first.
    assert_eq!(checksum2(&[]), [13, 0]);
    assert_eq!(checksum2(&[0xFF, 0xFF]), [0x0B, 0x02]);
}

#[test]
fn long_frames_carry_two_checksums() {
    let frame = Frame::long(&[cmd::SET_REGISTER, 0x72, 0x32], &[0x10, 0x00, 0x00]);
    assert_eq!(
        frame.as_bytes(),
        &[0xCD, 0x72, 0x32, 0x8E, 0x10, 0x00, 0x00, 0x1D, 0x00]
    );
}

#[test]
fn connect_reads_the_board() {
    let board = Minirechner::connect(Mock::replying(&board_replies())).unwrap();
    let info = board.info();
    assert_eq!(info.firmware, 0x41_0640);
    assert_eq!(info.design_type, 0x0202);
    assert_eq!(info.design_version, 0x1370);
    assert_eq!(info.buffer_len, 36);
    assert_eq!(
        info.microprogram_ram,
        Some(Memory {
            words: 512,
            word_bytes: 4,
            writable: true
        })
    );
    assert_eq!(
        info.program_ram,
        Some(Memory {
            words: 240,
            word_bytes: 1,
            writable: true
        })
    );
    assert!(info.has_memsize_limits());
    assert_eq!(info.status_lengths, [0, 0, 0, 0, 0, 64, 0]);
    assert_eq!(info.microprogram_version, Some(0x0400));
    assert_eq!(info.instruction_set(), 0x04);
    assert_eq!(info.to_string(), "Minirechner 2a 1.3.7.0, firmware 0.6.4.0");
    let written = board.into_transport().written;
    assert_eq!(
        &written[..10],
        &[0x00, 0x0D, 0x0D, 0x0D, 0x0D, 0x0D, 0x9F, 0x60, 0xA0, 0x5F]
    );
    // This board only has an FPGA status (mask bit 6), no extended data.
    // The last word of the microprogram is read after another status.
    let status = Frame::short(&[0xA7, 0x40, 0x00, 0x00, 0x00]);
    let dump = Frame::short(&[0xCE, 0xB0, 0xFF, 0x01, 0x00, 0x01, 0x00]);
    let end = [status.as_bytes(), status.as_bytes(), dump.as_bytes()].concat();
    assert!(written.ends_with(&end));
}

#[test]
fn connect_rejects_other_designs() {
    let mut replies = board_replies();
    let fpga = &mut replies[FPGA_REPLY];
    fpga[18] = 0x04; // no Minirechner
    *fpga = with_checksum2(fpga[..64].to_vec());
    assert!(matches!(
        Minirechner::connect(Mock::replying(&replies)),
        Err(LoadError::NotMinirechner(0x0204))
    ));
}

/// Replies of a Minirechner 2i 1.3.7.0 with firmware 0.6.4.0: the 2a's,
/// with the 2i's design code and microprogram RAM, and without the
/// instruction set version, which `INIT` does not read on a 2i.
fn mr2i_board_replies() -> Vec<Vec<u8>> {
    let mut replies = board_replies();
    replies.truncate(FPGA_REPLY + 1);
    let fpga = &mut replies[FPGA_REPLY];
    fpga[18] = 0x01; // design code: Minirechner 2i
    fpga[32] = 0x65; // FPGA RAM: 32 bit, 32 words, as in the 2i's IDROM
    *fpga = with_checksum2(fpga[..64].to_vec());
    replies
}

#[test]
fn connect_reads_a_2i_board_without_asking_for_an_instruction_set() {
    let board = Minirechner::connect(Mock::replying(&mr2i_board_replies())).unwrap();
    let info = board.info();
    assert!(info.is_mr2i());
    assert!(!info.has_memsize_limits());
    assert_eq!(
        info.microprogram_ram,
        Some(Memory {
            words: 32,
            word_bytes: 4,
            writable: true
        })
    );
    assert_eq!(info.microprogram_version, None);
    assert_eq!(info.to_string(), "Minirechner 2i 1.3.7.0, firmware 0.6.4.0");
    let mock = board.into_transport();
    assert!(mock.replies.is_empty(), "not everything was read");
    // The status (only the FPGA one on this board) is the last thing asked,
    // no microprogram word is dumped.
    let status = Frame::short(&[0xA7, 0x40, 0x00, 0x00, 0x00]);
    assert!(mock.written.ends_with(status.as_bytes()));
    assert!(!hex(&mock.written).contains("CE B0"));
}

fn mr2i_program(source: &str) -> Mr2iProgram {
    source.parse().unwrap()
}

/// `answer.2i` from the 2i-emulator: (FE) = 42, in words 0 to 6.
const ANSWER: &str = "\
    00000: 00 00001 | 00 | 000 0101 01 | 01 1100 | 0
    00001: 11 00010 | 00 | 000 0000 01 | 00 0100 | 0
    00010: 00 00001 | 00 | 000 0000 01 | 00 0101 | 0
    00011: 00 00100 | 00 | 000 0000 01 | 00 1000 | 0
    00100: 00 00101 | 00 | 000 0000 01 | 00 1000 | 0
    00101: 00 00110 | 00 | 001 1110 01 | 01 1100 | 0
    00110: 00 00000 | 11 | 001 0000 00 | 00 1100 | 0
";

/// The bytes of a recorded mcontrol session: what mcontrol sent (`-> `) and
/// what the simulated board replied (`<- `).
fn recorded(log: &str) -> (Vec<u8>, Vec<u8>) {
    let direction = |prefix: &str| -> Vec<u8> {
        log.lines()
            .filter_map(|line| line.strip_prefix(prefix))
            .flat_map(bytes)
            .collect()
    };
    (direction("-> "), direction("<- "))
}

/// Connect to the simulated board of `log` and upload `program`: the same
/// bytes as mcontrol must go out, given the same replies.
fn replay_2i(log: &str, program: &Mr2iProgram, run: bool) {
    let (sent, replies) = recorded(log);
    let mut board = Minirechner::connect(Mock::replying(&[replies])).unwrap();
    assert!(board.info().is_mr2i());
    assert_eq!(board.info().buffer_len, 36);
    Upload {
        mr2i: Some(program),
        run,
        ..Upload::default()
    }
    .perform(&mut board)
    .unwrap();
    let mock = board.into_transport();
    assert!(mock.replies.is_empty(), "not everything was read");
    assert_eq!(hex(&mock.written), hex(&sent));
}

#[test]
fn connect_and_upload_match_mcontrol_init_and_ipg_run_on_a_2i() {
    replay_2i(
        include_str!("mcontrol-ipg-run-2i.log"),
        &mr2i_program(ANSWER),
        true,
    );
}

/// `lt-eq.2i` from the course: an unused word inside, loops after word 15.
const LT_EQ: &str = "\
    00000: 00 00001   0 0   111 1100 0 1   0 1 1100   0
    00001: 00 00010   0 0   110 1101 0 1   0 1 1100   0
    00010: 00 00011   0 0   101 1110 0 1   0 1 1100   0
    00011: 00 00100   0 0   100 1111 0 1   0 1 1100   0
    00100: 00 00101   0 1   111 0000 1 1   1 0 0001   0
    00101: 00 00110   0 1   110 0001 1 1   1 0 0001   0
    00110: 00 00111   0 0   001 0001 0 1   0 0 0010   0
    00111: 10 01001   0 0   000 0001 0 0   0 0 0101   1
    01000: 00 01010   1 1   100 0000 0 0   0 1 1100   0
    01001: 00 01010   1 1   100 1111 0 0   0 1 1100   0
    01010: 01 01101   0 0   000 0000 0 0   0 0 0000   0
    01011:
    01100: 00 01100   1 1   101 0001 0 0   0 1 1100   0
    01101: 00 01110   0 0   011 0001 0 1   0 1 1100   0
    01110: 00 01111   0 0   011 0000 0 1   0 0 1001   0
    01111: 00 01111   1 1   101 0011 0 0   0 0 1100   0
";

#[test]
fn connect_and_upload_match_mcontrol_init_and_ipg_write_on_a_2i() {
    replay_2i(
        include_str!("mcontrol-ipg-write-2i.log"),
        &mr2i_program(LT_EQ),
        false,
    );
}

#[test]
fn an_empty_2i_program_is_refused_before_anything_is_sent() {
    let program = mr2i_program("# nothing yet\n");
    let mut board = Minirechner::assume(Mock::healthy(), BoardInfo::assumed_mr2i());
    let result = Upload {
        mr2i: Some(&program),
        run: true,
        ..Upload::default()
    }
    .perform(&mut board);
    assert!(matches!(result, Err(LoadError::EmptyMicroprogram)));
    assert!(board.into_transport().written.is_empty());
}

#[test]
fn each_design_only_takes_its_own_programs() {
    let mr2i = mr2i_program(ANSWER);
    let mr2a = compile_source("#! mrasm\nSTOP\n").unwrap();
    let mut board = Minirechner::assume(Mock::healthy(), BoardInfo::assumed());
    let upload = Upload {
        mr2i: Some(&mr2i),
        ..Upload::default()
    };
    assert_eq!(
        upload.perform(&mut board).unwrap_err().to_string(),
        "A 2i microprogram needs a Minirechner 2i, but the board is a Minirechner 2a"
    );
    let mut board = Minirechner::assume(Mock::healthy(), BoardInfo::assumed_mr2i());
    let upload = Upload {
        program: Some(&mr2a),
        ..Upload::default()
    };
    assert_eq!(
        upload.perform(&mut board).unwrap_err().to_string(),
        "A Minirechner 2a program needs a Minirechner 2a, but the board is a Minirechner 2i"
    );
    // Nothing was sent.
    assert!(board.into_transport().written.is_empty());
}

#[test]
fn a_2i_program_needs_a_microprogram_ram_of_32_words() {
    let program = mr2i_program(ANSWER);
    let mut info = BoardInfo::assumed_mr2i();
    info.microprogram_ram = BoardInfo::assumed().microprogram_ram;
    let mut board = Minirechner::assume(Mock::healthy(), info);
    let result = Upload {
        mr2i: Some(&program),
        ..Upload::default()
    }
    .perform(&mut board);
    assert!(matches!(
        result,
        Err(LoadError::MicroprogramLength {
            program: 32,
            design: 512
        })
    ));
    assert!(board.into_transport().written.is_empty());
}

#[test]
fn connect_times_out_without_board() {
    assert!(matches!(
        Minirechner::connect(Mock::default()),
        Err(LoadError::Timeout {
            command: cmd::HELLO
        })
    ));
}

#[test]
fn only_allowed_commands_are_sent() {
    let mut controller = Controller::new(Mock::replying(&[ok()]));
    // BROM WRITE PAGE
    let result = controller.send(&Frame::short(&[0xC1]));
    assert!(matches!(result, Err(LoadError::CommandNotAllowed(0xC1))));
    assert!(controller.into_transport().written.is_empty());
}

#[test]
fn controller_errors_are_reported() {
    let mut controller = Controller::new(Mock::replying(&[vec![105, !105]]));
    let result = controller.send(&Frame::short(&[cmd::WRITE_MCRG, 0xC0, 0x00, 0x07]));
    assert!(matches!(
        result,
        Err(LoadError::Controller {
            command: 0xCC,
            code: 105,
            ..
        })
    ));
}

#[test]
fn reply_checksums_are_checked() {
    let mut controller = Controller::new(Mock::replying(&[vec![0, 0]]));
    let result = controller.send(&Frame::short(&[cmd::HELLO]));
    assert!(matches!(
        result,
        Err(LoadError::ReplyChecksum { command: 0x9F })
    ));
}

#[test]
fn program_ram_is_cleared_then_written_in_blocks() {
    let mut info = BoardInfo::assumed();
    info.buffer_len = 8; // 4 bytes per block
    let mut board = Minirechner::assume(Mock::replying(&vec![ok(); 6]), info);
    board.write_program(&[(0, vec![1, 2, 3, 4, 5, 6])]).unwrap();
    let written = board.into_transport().written;
    let mut expected = vec![];
    // MFILL BRAM 0: all 240 words.
    expected.extend(Frame::long(&[0xCD, 0x72, 0x32], &[0, 0, 0]).as_bytes());
    expected.extend(Frame::long(&[0xCB, 0x58, 0x01, 0xF0, 0x00, 0x00], &[0]).as_bytes());
    // MFWRITE BRAM: only the program bytes.
    expected.extend(Frame::long(&[0xCD, 0x72, 0x32], &[0, 0, 0]).as_bytes());
    expected.extend(Frame::long(&[0xCB, 0x18, 0x01, 4, 0x00, 0x00], &[1, 2, 3, 4]).as_bytes());
    expected.extend(Frame::long(&[0xCD, 0x72, 0x32], &[4, 0, 0]).as_bytes());
    expected.extend(Frame::long(&[0xCB, 0x18, 0x01, 2, 0x00, 0x00], &[5, 6]).as_bytes());
    assert_eq!(written, expected);
}

#[test]
fn program_must_fit_below_the_io_area() {
    let mut board = Minirechner::assume(Mock::default(), BoardInfo::assumed());
    assert!(matches!(
        board.write_program(&[(0x10, vec![0; 0xE1])]),
        Err(LoadError::TooLarge {
            needed: 0xF1,
            available: 0xF0,
            ..
        })
    ));
}

/// Hex bytes as written in a log.
fn bytes(hex: &str) -> Vec<u8> {
    hex.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect()
}

/// A whole mcontrol session, recorded on a simulated board: connecting and
/// uploading must send the same bytes, given the same replies.
#[test]
fn connect_and_upload_match_mcontrol_init_and_asm_run() {
    let log = include_str!("mcontrol-asm-run.log");
    let direction = |prefix: &str| -> Vec<u8> {
        log.lines()
            .filter_map(|line| line.strip_prefix(prefix))
            .flat_map(bytes)
            .collect()
    };
    // programs/09-jr.asm
    let program = compile_source(
        "#! mrasm\n\n    CLR R0\nLOOP:\n    INC R0\n    ST (0xFF), R0\n    JR LOOP\n",
    )
    .unwrap();
    let mut board = Minirechner::connect(Mock::replying(&[direction("<- ")])).unwrap();
    assert_eq!(board.info().buffer_len, 36);
    assert_eq!(board.info().status_lengths, [7, 0, 0, 0, 0, 64, 0]);
    Upload {
        program: Some(&program),
        microprogram: None,
        mr2i: None,
        run: true,
    }
    .perform(&mut board)
    .unwrap();
    let mock = board.into_transport();
    assert!(mock.replies.is_empty(), "not everything was read");
    assert_eq!(hex(&mock.written), hex(&direction("-> ")));
}

#[test]
fn a_lost_design_stops_the_upload() {
    let program = compile_source("#! mrasm\nSTOP\n").unwrap();
    // The status says "FPGA on, not configured".
    let mut status = vec![0; 71];
    status[9] = 0x01;
    let replies = [ok(), with_checksum2(status)];
    let mut board = Minirechner::assume(Mock::replying(&replies), BoardInfo::assumed());
    let result = Upload {
        program: Some(&program),
        microprogram: None,
        mr2i: None,
        run: false,
    }
    .perform(&mut board);
    assert!(matches!(result, Err(LoadError::FpgaNotConfigured)));
    // Nothing but the status request was sent.
    assert_eq!(
        board.into_transport().written,
        Frame::short(&[0xA7, 0x42, 0x00, 0x7A, 0x00]).as_bytes()
    );
}

#[test]
fn org_gaps_and_reserved_bytes_are_not_written() {
    let program =
        compile_source("#! mrasm\n.ORG 0x10\nNOP\n.DB 1, 2\n.BYTE 3\n.DB 4\n.ORG 0x20\nSTOP\n")
            .unwrap();
    assert_eq!(
        program_runs(&program),
        vec![
            (0x10, vec![0x02, 1, 2]),
            (0x16, vec![4]),
            (0x20, vec![0x01])
        ]
    );
}

/// The words of `mcontrol-ipg-*-2a.log`'s program sheet.
const SPARSE_MICROPROGRAM: &str = "\
    0: 0b0011001110000000000000011000\n\
    1: 0b0011001110010000000010111000\n\
    2: 0b0000001000001001000010100100\n\
    16: 0b0000100010001011111010101000\n\
    17: 0b0000100101101010100000011000\n\
    510: 0b1010101011010100101101011001\n";

/// Connect to the simulated 2a of `log` and perform `upload`: the same bytes
/// as mcontrol must go out, given the same replies.
fn replay_2a(log: &str, upload: Upload) {
    let (sent, replies) = recorded(log);
    let mut board = Minirechner::connect(Mock::replying(&[replies])).unwrap();
    assert_eq!(board.info().design_type, 0x0202);
    upload.perform(&mut board).unwrap();
    let mock = board.into_transport();
    assert!(mock.replies.is_empty(), "not everything was read");
    assert_eq!(hex(&mock.written), hex(&sent));
}

#[test]
fn connect_and_upload_match_mcontrol_init_and_ipg_nofill_write() {
    let microprogram: Microprogram = SPARSE_MICROPROGRAM.parse().unwrap();
    replay_2a(
        include_str!("mcontrol-ipg-write-2a.log"),
        Upload {
            microprogram: Some(&microprogram),
            ..Upload::default()
        },
    );
}

#[test]
fn connect_and_upload_match_mcontrol_init_ipg_nofill_write_and_asm_run() {
    let microprogram: Microprogram = SPARSE_MICROPROGRAM.parse().unwrap();
    // programs/09-jr.asm
    let program = compile_source(
        "#! mrasm\n\n    CLR R0\nLOOP:\n    INC R0\n    ST (0xFF), R0\n    JR LOOP\n",
    )
    .unwrap();
    replay_2a(
        include_str!("mcontrol-ipg-asm-run-2a.log"),
        Upload {
            program: Some(&program),
            microprogram: Some(&microprogram),
            run: true,
            ..Upload::default()
        },
    );
}

#[test]
fn auto_programsize_follows_mrasm() {
    let size = |source: &str| resolve_programsize(&compile_source(source).unwrap());
    // Last byte of the last instruction plus one.
    assert_eq!(size("#! mrasm\nCLR R0\nSTOP\n"), Some(2));
    // Relative jumps at the end do not count the PC on.
    assert_eq!(size("#! mrasm\nL:\nINC R0\nJR L\n"), Some(2));
    // Constants and variables are not part of the program.
    assert_eq!(size("#! mrasm\nSTOP\n.DB 5, 6\n.BYTE 3\n"), Some(1));
    assert_eq!(size("#! mrasm\n*PROGRAMSIZE 100\nSTOP\n"), Some(100));
    assert_eq!(size("#! mrasm\n*PROGRAMSIZE NOSET\nSTOP\n"), None);
}

#[test]
fn old_designs_get_no_memory_limits() {
    let program = compile_source("#! mrasm\nSTOP\n").unwrap();
    let mut info = BoardInfo::assumed();
    info.design_version = 0x1360;
    let mut board = Minirechner::assume(Mock::healthy(), info);
    Upload {
        program: Some(&program),
        microprogram: None,
        mr2i: None,
        run: false,
    }
    .perform(&mut board)
    .unwrap();
    // Status, status, CPU reset: no CD 06 37 for the error controller.
    let written = board.into_transport().written;
    let expected = [
        Frame::short(&[0xA7, 0x42, 0x00, 0x7A, 0x00]),
        Frame::short(&[0xA7, 0x42, 0x00, 0x00, 0x00]),
        Frame::short(&[0xCC, 0xC0, 0x00, 0x07]),
    ]
    .iter()
    .flat_map(|frame| frame.as_bytes().to_vec())
    .collect::<Vec<u8>>();
    assert_eq!(&written[..expected.len()], &expected[..]);
}

#[test]
fn microprogram_words_are_written_little_endian_in_runs() {
    let microprogram: Microprogram = "0x11223344\n0x55\n10: 0b1\n".parse().unwrap();
    let mut board = Minirechner::assume(Mock::replying(&vec![ok(); 4]), BoardInfo::assumed());
    board.write_microprogram(&microprogram).unwrap();
    let written = board.into_transport().written;
    let mut expected = vec![];
    expected.extend(Frame::long(&[0xCD, 0x72, 0x32], &[0, 0, 0]).as_bytes());
    expected.extend(
        Frame::long(
            &[0xCB, 0x10, 0x04, 0x02, 0x00, 0x00],
            &[0x44, 0x33, 0x22, 0x11, 0x55, 0, 0, 0],
        )
        .as_bytes(),
    );
    expected.extend(Frame::long(&[0xCD, 0x72, 0x32], &[10, 0, 0]).as_bytes());
    expected.extend(Frame::long(&[0xCB, 0x10, 0x04, 0x01, 0x00, 0x00], &[1, 0, 0, 0]).as_bytes());
    assert_eq!(written, expected);
}

#[test]
fn microprogram_words_must_fit_the_ram() {
    let microprogram: Microprogram = "0x1000000".parse().unwrap();
    let mut info = BoardInfo::assumed();
    info.microprogram_ram.as_mut().unwrap().word_bytes = 3;
    let mut board = Minirechner::assume(Mock::default(), info);
    assert!(matches!(
        board.write_microprogram(&microprogram),
        Err(LoadError::WordTooWide { bits: 24, .. })
    ));
}

#[test]
fn microprogram_files_are_parsed() {
    let microprogram: Microprogram = "\
        ; header\n\
        0b0011_0011.1000\n\
        \n\
        16: 0x10 # comment\n\
        17\n"
        .parse()
        .unwrap();
    let words: Vec<_> = microprogram.words().iter().map(|(a, w)| (*a, *w)).collect();
    assert_eq!(words, vec![(0, 0b0011_0011_1000), (16, 0x10), (17, 17)]);
    assert_eq!(
        microprogram.runs(),
        vec![(0, vec![0b0011_0011_1000]), (16, vec![0x10, 17])]
    );
}

#[test]
fn microprogram_errors_name_the_line() {
    let err = "1\n0: 2\n".parse::<Microprogram>().unwrap_err();
    assert_eq!(err.line, 2);
    let err = "512: 1\n".parse::<Microprogram>().unwrap_err();
    assert_eq!(err.line, 1);
    let err = "0b102\n".parse::<Microprogram>().unwrap_err();
    assert_eq!(err.line, 1);
}

#[test]
fn the_first_port_that_connects_is_the_board() {
    let tried = vec![
        ("a".to_string(), Err(LoadError::Timeout { command: 0x9F })),
        ("b".to_string(), Ok(1)),
        ("c".to_string(), Ok(2)),
    ];
    assert!(matches!(first_board(tried), Ok((1, port)) if port == "b"));
}

#[test]
fn no_board_names_every_port_that_was_tried() {
    let tried: Vec<(String, Result<(), LoadError>)> = vec![
        ("a".to_string(), Err(LoadError::Timeout { command: 0x9F })),
        ("b".to_string(), Err(LoadError::FpgaOff)),
    ];
    let message = first_board(tried).unwrap_err().to_string();
    assert!(message.contains("a: No answer") && message.contains("b: The FPGA is switched off"));
    let none: Vec<(String, Result<(), LoadError>)> = Vec::new();
    assert!(matches!(first_board(none), Err(LoadError::NoPort)));
}
