use super::{protocol::*, *};
use crate::helpers::compile_source;

use std::collections::VecDeque;

/// Records what is written and replies from a script.
#[derive(Default)]
struct Mock {
    written: Vec<u8>,
    replies: VecDeque<u8>,
}

impl Mock {
    fn replying(chunks: &[Vec<u8>]) -> Self {
        Mock {
            written: vec![],
            replies: chunks.iter().flatten().copied().collect(),
        }
    }
}

impl Transport for Mock {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.written.extend_from_slice(bytes);
        Ok(())
    }
    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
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
        with_checksum2(fpga),
    ]
}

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
    assert_eq!(info.to_string(), "Minirechner 2a 1.3.7.0, firmware 0.6.4.0");
    let written = board.into_transport().written;
    assert_eq!(
        &written[..10],
        &[0x00, 0x0D, 0x0D, 0x0D, 0x0D, 0x0D, 0x9F, 0x60, 0xA0, 0x5F]
    );
    // The FPGA status is read on its own, mask bit 6.
    assert!(written.ends_with(&[0xA7, 0x40, 0x00, 0x00, 0x00, checksum1(&[0xA7, 0x40])]));
}

#[test]
fn connect_rejects_other_designs() {
    let mut replies = board_replies();
    let fpga = replies.last_mut().unwrap();
    fpga[18] = 0x01; // Minirechner 2i
    *fpga = with_checksum2(fpga[..64].to_vec());
    assert!(matches!(
        Minirechner::connect(Mock::replying(&replies)),
        Err(LoadError::NotMinirechner2a(0x0201))
    ));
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

#[test]
fn upload_matches_mcontrol_asm_run() {
    // programs/09-jr.asm
    let program = compile_source(
        "#! mrasm\n\n    CLR R0\nLOOP:\n    INC R0\n    ST (0xFF), R0\n    JR LOOP\n",
    )
    .unwrap();
    let mut board = Minirechner::assume(Mock::replying(&vec![ok(); 8]), BoardInfo::assumed());
    Upload {
        program: Some(&program),
        microprogram: None,
        run: true,
    }
    .perform(&mut board)
    .unwrap();
    // What mcontrol 0.7.4.1 sent for `asm run 09-jr.asm` after `init`, from
    // its log file, without the board status reads in between.
    let mcontrol = bytes(
        "CD 06 37 F5 80 44 06 D7 00
         CC E0 00 00 53
         CC C0 00 07 6C
         CD 72 32 8E 00 00 00 0D 00
         CB 58 01 F0 00 00 EB 00 0D 00
         CD 72 32 8E 00 00 00 0D 00
         CB 18 01 07 00 00 14 04 44 F0 1F FF 20 FA 7D 03
         CC C0 00 04 6F",
    );
    assert_eq!(board.into_transport().written, mcontrol);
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

#[test]
fn upload_matches_mcontrol_ipg_write() {
    let microprogram: Microprogram = "\
        0: 0b0011001110000000000000011000\n\
        1: 0b0011001110010000000010111000\n\
        2: 0b0000001000001001000010100100\n\
        16: 0b0000100010001011111010101000\n\
        17: 0b0000100101101010100000011000\n\
        510: 0b1010101011010100101101011001\n"
        .parse()
        .unwrap();
    let mut board = Minirechner::assume(Mock::replying(&vec![ok(); 7]), BoardInfo::assumed());
    Upload {
        program: None,
        microprogram: Some(&microprogram),
        run: false,
    }
    .perform(&mut board)
    .unwrap();
    // What mcontrol 0.7.4.1 sent for `ipg -nofill write` of the same words,
    // given as an IPG-CSV file (areas of 16 words), after `init`.
    let mcontrol = bytes(
        "CC C0 00 07 6C
         CD 72 32 8E 00 00 00 0D 00
         CB 10 04 03 00 00 1D 18 00 38 03 B8 00 39 03 A4 90 20 00 A8 02
         CD 72 32 8E 10 00 00 1D 00
         CB 10 04 02 00 00 1E A8 BE 88 00 18 A8 96 00 51 03
         CD 72 32 8E FE 01 00 0C 01
         CB 10 04 01 00 00 1F 59 4B AD 0A 68 01",
    );
    assert_eq!(board.into_transport().written, mcontrol);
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
    let mut board = Minirechner::assume(Mock::replying(&vec![ok(); 20]), info);
    Upload {
        program: Some(&program),
        microprogram: None,
        run: false,
    }
    .perform(&mut board)
    .unwrap();
    let written = board.into_transport().written;
    assert_eq!(
        &written[..5],
        Frame::short(&[0xCC, 0xC0, 0x00, 0x07]).as_bytes()
    );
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
