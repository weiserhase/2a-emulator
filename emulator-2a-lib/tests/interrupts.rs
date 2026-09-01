//! Testbenches for the interrupt system.
//!
//! Three separate mechanisms decide whether a program's ISR runs, and this file
//! covers all three:
//!
//! 1. **The MR2DA2's interrupt source code** — the three `INT_SOURCE` bits of
//!    the DAICR select one of eight sources. All eight codes are covered in §1,
//!    each with a negative control.
//! 2. **The MICR's enable bits** — key, timer, bus-edge and bus-level each have
//!    their own gate, and the two UART bits are accepted but never fire. §2.
//! 3. **The interrupt-enable flag** in the flag register, set by `EI`. §5.
//!
//! Plus the semantics that cut across them: edge versus level and polarity
//! (§3), and the MISR status bits including what `RETI` clears (§4).
//!
//! # How these tests are built
//!
//! Two rules, both learned from mutants that survived an earlier draft:
//!
//! - **Every positive case is paired with a negative control** — the same case
//!   with the trigger removed or the gate closed. A test that only ever
//!   observes a firing interrupt cannot tell a working gate from a stuck-on one.
//! - **Anything that depends on *when* a stimulus lands sweeps the trigger
//!   cycle** rather than picking one. A single trigger cycle is a coin flip: a
//!   broken gate that delivers the interrupt as a one-cycle pulse is caught or
//!   missed depending on where in the instruction the pulse happens to land.
//!   [`deliveries`] runs the whole sweep and the tests assert all-or-nothing.

use emulator_2a_lib::testbench::prelude::*;

// ---------------------------------------------------------------------------
// Building blocks
// ---------------------------------------------------------------------------

/// Trigger cycles swept by every test that applies an external stimulus.
///
/// The range starts well after the longest setup below has finished, and spans
/// more than one instruction so that a stimulus lands at every point in the
/// `LOOP` the program spins in.
const SWEEP: std::ops::Range<usize> = 300..420;

/// Cycle budget for a swept case. The ISR is reached within a few dozen cycles
/// of the trigger, so this is generous.
const SWEEP_BUDGET: usize = 5_000;

/// Cycle budget for the cases that are not swept, including the timer ones.
const BUDGET: usize = 20_000;

/// A representative trigger cycle, for cases where timing is not the variable.
const TRIGGER: usize = 400;

/// MICR enable bits, written to `0xF9`.
mod micr {
    pub const KEY_EDGE: u8 = 0b0000_0001;
    pub const TIMER_EDGE: u8 = 0b0000_0010;
    pub const UART_LEVEL: u8 = 0b0000_0100;
    pub const UART_EDGE: u8 = 0b0000_1000;
    pub const BUS_LEVEL: u8 = 0b0001_0000;
    pub const BUS_EDGE: u8 = 0b0010_0000;
}

/// The byte that loads the MR2DA2's interrupt control register.
///
/// A write to `0xF2` is routed by its top two bits; `0b11` selects the DAICR.
/// The rest is `IE | EDGE | FALLING | source`, with the source in bits 2..0 —
/// the interrupt *code* this file is mostly about.
const fn daicr(ie: bool, edge: bool, falling: bool, source: u8) -> u8 {
    0b1100_0000
        | ((ie as u8) << 5)
        | ((edge as u8) << 4)
        | ((falling as u8) << 3)
        | (source & 0b111)
}

/// The bits a `daicr()` byte actually lands in the register.
///
/// `DAICR::from_bits_truncate` drops the two routing bits, so the register ends
/// up holding the low six.
const fn daicr_bits(byte: u8) -> u8 {
    byte & 0b0011_1111
}

/// A program that spins until an interrupt arrives, then writes `1` to `FF` and
/// stops.
///
/// `setup` is spliced in before `EI`, so each test configures the MICR, the
/// DAICR or the interrupt timer as it needs. The `.ORG 0` vector table puts
/// `JR ISR` at address 2, where the interrupt lands.
fn isr_program(setup: &str) -> String {
    format!(
        "#! mrasm\n\
         \x20   .ORG 0\n\
         \x20   JR MAIN\n\
         \x20   JR ISR\n\
         MAIN:\n\
         \x20   LDSP 0xEF\n\
         {setup}\
         \x20   EI\n\
         LOOP:\n\
         \x20   JR LOOP\n\
         ISR:\n\
         \x20   MOV (0xFF), 1\n\
         \x20   STOP\n"
    )
}

/// A case built on [`isr_program`]: runs to the ISR, or spins until the budget.
fn case(name: &str, setup: &str) -> TestCase {
    TestCase::new(name)
        .program(isr_program(setup))
        .max_cycles(BUDGET)
}

/// The ISR ran: it wrote `1` to `FF` and stopped the machine.
fn expect_isr_ran(case: TestCase) -> TestCase {
    case.expect_stopped().expect_output_ff(1)
}

/// The ISR never ran: the program is still spinning in `LOOP`.
fn expect_isr_did_not_run(case: TestCase) -> TestCase {
    case.expect_running().expect_output_ff(0)
}

/// How many trigger cycles across [`SWEEP`] delivered the interrupt.
///
/// `build` is handed each trigger cycle in turn and returns the case to run.
/// The answer should always be all of them or none of them: an interrupt that
/// arrives for some trigger cycles and not others is a timing bug, and saying
/// so is the whole point of sweeping.
fn deliveries(build: impl Fn(usize) -> TestCase) -> (usize, usize) {
    let fired = SWEEP
        .filter(|&trigger| {
            build(trigger)
                .max_cycles(SWEEP_BUDGET)
                .execute()
                .expect("the program compiles and runs")
                .machine
                .bus()
                .output_ff()
                == 1
        })
        .count();
    (fired, SWEEP.len())
}

/// Assert the interrupt arrived for every trigger cycle in the sweep.
fn assert_always_delivered(what: &str, build: impl Fn(usize) -> TestCase) {
    let (fired, total) = deliveries(build);
    assert_eq!(
        fired, total,
        "{what}: delivered for only {fired} of {total} trigger cycles; an \
         interrupt that depends on when its stimulus lands is a timing bug"
    );
}

/// Assert the interrupt arrived for no trigger cycle in the sweep.
fn assert_never_delivered(what: &str, build: impl Fn(usize) -> TestCase) {
    let (fired, total) = deliveries(build);
    assert_eq!(
        fired, 0,
        "{what}: delivered for {fired} of {total} trigger cycles, but should \
         never have been delivered at all"
    );
}

// ---------------------------------------------------------------------------
// 1. The eight MR2DA2 interrupt source codes
// ---------------------------------------------------------------------------

/// One of the eight values the DAICR's `INT_SOURCE` field can take.
struct SourceCode {
    /// The 3-bit code, `0b000`..`0b111`.
    code: u8,
    /// What the code selects, per `InterruptSource`.
    name: &'static str,
    /// Program setup this source needs beyond the MICR and DAICR writes.
    setup: &'static str,
    /// The external stimulus that makes this source fire, at a given cycle.
    ///
    /// `None` for the two codes that take no stimulus: `Disabled` can never
    /// fire, and the tacho sensor asserts continuously once the fan spins.
    trigger: Option<fn(TestCase, usize) -> TestCase>,
}

/// Every interrupt code, with the stimulus that drives it.
///
/// The comparators start below their DACs — both DACs read `0` at reset — so
/// raising an analog input above zero is a rising edge on that comparator.
fn source_codes() -> Vec<SourceCode> {
    vec![
        SourceCode {
            code: 0b000,
            name: "Disabled",
            setup: "",
            trigger: None,
        },
        SourceCode {
            code: 0b001,
            name: "Uio1",
            setup: "",
            trigger: Some(|case, at| case.uio_at(at, UioPin::Uio1, true)),
        },
        SourceCode {
            code: 0b010,
            name: "Uio2",
            setup: "",
            trigger: Some(|case, at| case.uio_at(at, UioPin::Uio2, true)),
        },
        SourceCode {
            code: 0b011,
            name: "Uio3",
            setup: "",
            trigger: Some(|case, at| case.uio_at(at, UioPin::Uio3, true)),
        },
        SourceCode {
            code: 0b100,
            name: "Comp1",
            setup: "",
            trigger: Some(|case, at| case.analog_input1_at(at, 2.5)),
        },
        SourceCode {
            code: 0b101,
            name: "Comp2",
            setup: "",
            trigger: Some(|case, at| case.analog_input2_at(at, 2.5)),
        },
        SourceCode {
            code: 0b110,
            name: "Jumper1",
            setup: "",
            trigger: Some(|case, at| case.jumper1_at(at, true)),
        },
        SourceCode {
            code: 0b111,
            name: "TachoSensor",
            // The tacho reports the fan, and the fan is driven by DAC1. With
            // the fan stopped there is nothing to report, so the program has to
            // spin it up itself; no external stimulus is involved.
            setup: "    MOV (0xF0), 255\n",
            trigger: None,
        },
    ]
}

/// The program setup for a minibus interrupt on `code`, in edge mode.
fn edge_setup(code: u8, extra: &str) -> String {
    format!(
        "    MOV (0xF9), {}\n    MOV (0xF2), {}\n{extra}",
        micr::BUS_EDGE,
        daicr(true, true, false, code)
    )
}

#[test]
fn every_interrupt_code_that_can_fire_does() {
    for source in source_codes() {
        let label = format!("code {:03b} ({})", source.code, source.name);
        let setup = edge_setup(source.code, source.setup);

        match source.trigger {
            // A driven source must arrive whenever its stimulus lands.
            Some(trigger) => {
                assert_always_delivered(&label, |at| trigger(case(&label, &setup), at))
            }
            // `Disabled` never fires — covered by its own test below.
            None if source.code == 0b000 => {}
            // The tacho needs no stimulus, so there is nothing to sweep.
            None => {
                let report = expect_isr_ran(case(&label, &setup)).run();
                assert!(report.passed(), "{}", report);
            }
        }
    }
}

#[test]
fn no_interrupt_code_fires_without_its_stimulus() {
    // The negative control for the test above: same programs, same enables,
    // but nothing driven from outside. Only the tacho sensor is expected to
    // fire on its own, so it has its own pair of tests instead.
    let mut bench = TestBench::new("interrupt codes: none fires unprompted");

    for source in source_codes() {
        if source.code == 0b111 {
            continue;
        }
        bench.add(expect_isr_did_not_run(case(
            &format!("code {:03b} ({})", source.code, source.name),
            &edge_setup(source.code, source.setup),
        )));
    }

    let report = bench.run();
    assert!(report.passed(), "{}", report);
    assert_eq!(report.counts().total, 7);
}

#[test]
fn the_disabled_code_ignores_every_stimulus() {
    // Code 0b000 selects no source at all, so none of the things that fire the
    // other seven codes may fire this one. The fan is spinning too, so the
    // tacho path is covered as well.
    let setup = edge_setup(0b000, "    MOV (0xF0), 255\n");

    for source in source_codes() {
        let Some(trigger) = source.trigger else {
            continue;
        };
        let label = format!("{} must not fire code 000", source.name);
        assert_never_delivered(&label, |at| trigger(case(&label, &setup), at));
    }

    // …and with the fan spinning but nothing else, it still must not fire.
    let report = expect_isr_did_not_run(case("code 000 with the fan spinning", &setup)).run();
    assert!(report.passed(), "{}", report);
}

#[test]
fn the_tacho_sensor_only_fires_while_the_fan_is_turning() {
    // The tacho is the one code with no external stimulus: it reports the fan,
    // which the program drives through DAC1. Arming the code is therefore not
    // enough — a stopped fan must stay quiet.
    let armed_and_spinning = edge_setup(0b111, "    MOV (0xF0), 255\n");
    let armed_and_stopped = edge_setup(0b111, "");

    let spinning = expect_isr_ran(case("tacho, fan spinning", &armed_and_spinning)).run();
    assert!(spinning.passed(), "{}", spinning);

    // Negative control: same code armed, fan never started.
    let stopped = expect_isr_did_not_run(case("tacho, fan stopped", &armed_and_stopped))
        // The fan really is stopped, so this is not passing for the wrong reason.
        .expect_fan_rpm_between(0, 0)
        .run();
    assert!(stopped.passed(), "{}", stopped);

    // And writing zero to the DAC leaves it stopped just the same.
    let zero = expect_isr_did_not_run(case(
        "tacho, fan driven at zero",
        &edge_setup(0b111, "    MOV (0xF0), 0\n"),
    ))
    .expect_fan_rpm_between(0, 0)
    .run();
    assert!(zero.passed(), "{}", zero);
}

#[test]
fn each_code_lands_in_the_daicr_as_written() {
    // Before asking whether a code fires, check the register holds it: a test
    // that silently wrote the wrong source would otherwise look like a pass.
    let mut bench = TestBench::new("interrupt codes reach the DAICR");

    for source in source_codes() {
        let byte = daicr(true, true, false, source.code);
        bench.add(
            case(
                &format!("code {:03b} ({})", source.code, source.name),
                &edge_setup(source.code, ""),
            )
            .max_cycles(TRIGGER)
            .expect(Probe::Daicr, Matcher::Equals(Value::Bits(daicr_bits(byte)))),
        );
    }

    let report = bench.run();
    assert!(report.passed(), "{}", report);

    // Negative control: asserting the wrong code must fail, and say so.
    let wrong = case("code 001 read as 010", &edge_setup(0b001, ""))
        .max_cycles(TRIGGER)
        .expect(
            Probe::Daicr,
            Matcher::Equals(Value::Bits(daicr_bits(daicr(true, true, false, 0b010)))),
        )
        .run();
    assert!(!wrong.passed(), "the DAICR check does not discriminate");
}

#[test]
fn a_code_only_fires_for_its_own_source() {
    // Cross-check: arm one code, then poke a *different* source. Nothing may
    // happen. This is what catches a source dispatch that ignores the code.
    const ARMED: u8 = 0b001; // UIO1

    for source in source_codes() {
        if source.code == ARMED {
            continue;
        }
        let Some(trigger) = source.trigger else {
            continue;
        };
        let label = format!("{} must not fire code 001", source.name);
        let setup = edge_setup(ARMED, source.setup);
        assert_never_delivered(&label, |at| trigger(case(&label, &setup), at));
    }
}

// ---------------------------------------------------------------------------
// 2. The MICR's enable gates
// ---------------------------------------------------------------------------

#[test]
fn the_key_interrupt_is_gated_by_its_micr_bit() {
    let enabled = format!("    MOV (0xF9), {}\n", micr::KEY_EDGE);

    assert_always_delivered("key, enabled", |at| {
        case("key, enabled", &enabled).key_interrupt_at(at)
    });

    // Negative control: same key press, MICR bit clear.
    assert_never_delivered("key, disabled", |at| {
        case("key, disabled", "    MOV (0xF9), 0\n").key_interrupt_at(at)
    });

    // …and with the bit set but no key press at all.
    let untouched = expect_isr_did_not_run(case("key, never pressed", &enabled)).run();
    assert!(untouched.passed(), "{}", untouched);
}

#[test]
fn the_timer_interrupt_is_gated_by_its_micr_bit() {
    // div3 = 50, div2 = 1, div1 = 1: a period of 50 clock cycles.
    const TIMER: &str = "    MOV (0xFC), 50\n    MOV (0xFD), 0\n    MOV (0xFD), 0x90\n";

    let enabled = expect_isr_ran(case(
        "timer, enabled",
        &format!("{TIMER}    MOV (0xF9), {}\n", micr::TIMER_EDGE),
    ))
    .run();
    assert!(enabled.passed(), "{}", enabled);

    // Negative control: the timer still runs, but its MICR bit is clear.
    let disabled = expect_isr_did_not_run(case(
        "timer, disabled",
        &format!("{TIMER}    MOV (0xF9), 0\n"),
    ))
    .run();
    assert!(disabled.passed(), "{}", disabled);

    // …and with the bit set but the timer never started.
    let no_timer = expect_isr_did_not_run(case(
        "timer, not started",
        &format!("    MOV (0xF9), {}\n", micr::TIMER_EDGE),
    ))
    .run();
    assert!(no_timer.passed(), "{}", no_timer);
}

#[test]
fn the_minibus_gates_are_separate_for_edge_and_level() {
    // Edge mode needs BUS_EDGE; level mode needs BUS_LEVEL. Each must ignore
    // the other's enable bit, which is the point of having two.
    //
    // Swept rather than sampled: a mismatched pair can still deliver the
    // interrupt as a one-cycle pulse, which a single trigger cycle catches only
    // about 40% of the time.
    let combinations = [
        (micr::BUS_EDGE, true, true, "edge mode, edge enable"),
        (micr::BUS_LEVEL, false, true, "level mode, level enable"),
        (micr::BUS_LEVEL, true, false, "edge mode, level enable"),
        (micr::BUS_EDGE, false, false, "level mode, edge enable"),
    ];

    for (enable, edge_mode, should_fire, name) in combinations {
        let setup = format!(
            "    MOV (0xF9), {enable}\n    MOV (0xF2), {}\n",
            daicr(true, edge_mode, false, 0b001)
        );
        let build = |at| case(name, &setup).uio_at(at, UioPin::Uio1, true);
        if should_fire {
            assert_always_delivered(name, build);
        } else {
            assert_never_delivered(name, build);
        }
    }
}

#[test]
fn the_daicr_interrupt_enable_bit_gates_every_code() {
    // IE clear in the DAICR stops `fetch_interrupt` before it looks at the
    // source at all, so no code may fire.
    for source in source_codes() {
        if source.code == 0b000 {
            continue;
        }
        let label = format!("code {:03b} ({}) with IE clear", source.code, source.name);
        let setup = format!(
            "    MOV (0xF9), {}\n    MOV (0xF2), {}\n{}",
            micr::BUS_EDGE,
            daicr(false, true, false, source.code), // IE clear
            source.setup
        );

        match source.trigger {
            Some(trigger) => assert_never_delivered(&label, |at| trigger(case(&label, &setup), at)),
            None => {
                let report = expect_isr_did_not_run(case(&label, &setup)).run();
                assert!(report.passed(), "{}", report);
            }
        }
    }
}

#[test]
fn the_uart_interrupt_bits_are_accepted_and_never_fire() {
    // The UART is not emulated. Its two MICR bits are writable — a program can
    // set them — but nothing behind them ever raises an interrupt. If that ever
    // changes, this test is the one that should fail first.
    let setup = format!("    MOV (0xF9), {}\n", micr::UART_EDGE | micr::UART_LEVEL);

    let report = expect_isr_did_not_run(case("uart interrupts", &setup))
        // The UART status register stays empty, so this is not passing because
        // the program failed to reach its setup.
        .expect_bus(0xFB, 0)
        .run();
    assert!(report.passed(), "{}", report);
}

#[test]
fn enabling_every_micr_bit_at_once_still_needs_a_source() {
    let all = micr::KEY_EDGE
        | micr::TIMER_EDGE
        | micr::UART_EDGE
        | micr::UART_LEVEL
        | micr::BUS_LEVEL
        | micr::BUS_EDGE;
    let setup = format!("    MOV (0xF9), {all}\n");

    // Nothing is driving anything, so nothing fires…
    let quiet = expect_isr_did_not_run(case("everything enabled, nothing driven", &setup)).run();
    assert!(quiet.passed(), "{}", quiet);

    // …but the key still gets through.
    assert_always_delivered("everything enabled, key pressed", |at| {
        case("everything enabled, key pressed", &setup).key_interrupt_at(at)
    });
}

// ---------------------------------------------------------------------------
// 3. Edge, level and polarity
// ---------------------------------------------------------------------------

#[test]
fn a_falling_edge_fires_only_when_the_falling_bit_is_set() {
    // Start with the jumper plugged, then pull it out. The machine
    // configuration is applied before the program writes the DAICR, so the
    // initial level itself never counts as an edge.
    let setup = |falling| {
        format!(
            "    MOV (0xF9), {}\n    MOV (0xF2), {}\n",
            micr::BUS_EDGE,
            daicr(true, true, falling, 0b110) // Jumper1
        )
    };
    let falling_setup = setup(true);
    let rising_setup = setup(false);

    assert_always_delivered("falling edge, FALLING set", |at| {
        case("falling edge, FALLING set", &falling_setup)
            .jumper1(true)
            .jumper1_at(at, false)
    });

    // Negative control: the same falling edge with rising-edge polarity.
    assert_never_delivered("falling edge, FALLING clear", |at| {
        case("falling edge, FALLING clear", &rising_setup)
            .jumper1(true)
            .jumper1_at(at, false)
    });

    // And the mirror image: a rising edge must not fire falling-edge polarity.
    assert_never_delivered("rising edge, FALLING set", |at| {
        case("rising edge, FALLING set", &falling_setup).jumper1_at(at, true)
    });

    // …while it does fire rising-edge polarity, so the pair really is a pair.
    assert_always_delivered("rising edge, FALLING clear", |at| {
        case("rising edge, FALLING clear", &rising_setup).jumper1_at(at, true)
    });
}

#[test]
fn a_level_interrupt_stays_asserted_until_it_is_acknowledged() {
    // In level mode the board holds its interrupt flipflop until the program
    // writes 0xF3. An ISR that returns without acknowledging is re-entered
    // immediately, so this program counts entries rather than stopping.
    let counting_isr = |acknowledge: &str| {
        format!(
            "#! mrasm\n\
             \x20   .ORG 0\n\
             \x20   JR MAIN\n\
             \x20   JR ISR\n\
             MAIN:\n\
             \x20   LDSP 0xEF\n\
             \x20   MOV (0xF9), {}\n\
             \x20   MOV (0xF2), {}\n\
             \x20   EI\n\
             LOOP:\n\
             \x20   JR LOOP\n\
             ISR:\n\
             {acknowledge}\
             \x20   INC R0\n\
             \x20   ST (0xFF), R0\n\
             \x20   RETI\n",
            micr::BUS_LEVEL,
            daicr(true, false, false, 0b001)
        )
    };

    let entries = |acknowledge: &str| {
        TestCase::new("level")
            .program(counting_isr(acknowledge))
            .max_cycles(BUDGET)
            .uio_at(TRIGGER, UioPin::Uio1, true)
            .execute()
            .expect("runs")
            .machine
            .bus()
            .output_ff()
    };

    // Acknowledged: the flipflop is cleared, so one assertion of the level is
    // one entry into the ISR.
    let acknowledged = entries("    MOV (0xF3), 0\n");
    assert_eq!(
        acknowledged, 1,
        "one rising edge, acknowledged, should enter the ISR exactly once"
    );

    // Not acknowledged: the level never goes away, so the ISR is re-entered
    // continuously.
    let unacknowledged = entries("");
    assert!(
        unacknowledged > acknowledged,
        "an unacknowledged level interrupt should re-enter the ISR more often \
         than an acknowledged one, but saw {} against {}",
        unacknowledged,
        acknowledged
    );
}

#[test]
fn an_edge_interrupt_is_consumed_once_per_edge() {
    // The counterpart to the level test: in edge mode the source is consumed
    // when read, so one edge means one ISR entry however long the run is.
    let program = format!(
        "#! mrasm\n\
         \x20   .ORG 0\n\
         \x20   JR MAIN\n\
         \x20   JR ISR\n\
         MAIN:\n\
         \x20   LDSP 0xEF\n\
         \x20   MOV (0xF9), {}\n\
         \x20   MOV (0xF2), {}\n\
         \x20   EI\n\
         LOOP:\n\
         \x20   JR LOOP\n\
         ISR:\n\
         \x20   INC R0\n\
         \x20   ST (0xFF), R0\n\
         \x20   RETI\n",
        micr::BUS_EDGE,
        daicr(true, true, false, 0b001)
    );

    let one_edge = TestCase::new("one rising edge")
        .program(program.clone())
        .max_cycles(BUDGET)
        .uio_at(TRIGGER, UioPin::Uio1, true)
        .expect_output_ff(1)
        .run();
    assert!(one_edge.passed(), "{}", one_edge);

    // Two edges, two entries. Dropping the pin in between is a falling edge,
    // which this polarity ignores.
    let two_edges = TestCase::new("two rising edges")
        .program(program)
        .max_cycles(BUDGET)
        .uio_at(TRIGGER, UioPin::Uio1, true)
        .uio_at(TRIGGER + 2_000, UioPin::Uio1, false)
        .uio_at(TRIGGER + 4_000, UioPin::Uio1, true)
        .expect_output_ff(2)
        .run();
    assert!(two_edges.passed(), "{}", two_edges);
}

#[test]
fn writing_the_daicr_clears_a_pending_board_interrupt() {
    // `set_icr` drops INTERRUPT_PENDING, INTERRUPT_REQUESTED and INTERRUPT_FF,
    // so an edge that arrived before the program finished configuring the board
    // must not be delivered afterwards.
    let setup = format!(
        // Arm UIO1 in level mode, let the stimulus set the flipflop, then
        // rewrite the DAICR — which clears it again.
        "    MOV (0xF9), {}\n    MOV (0xF2), {}\n    MOV (0xF2), {}\n",
        micr::BUS_LEVEL,
        daicr(true, false, false, 0b001),
        daicr(true, false, false, 0b001)
    );

    // The stimulus lands at cycle 0, before the second DAICR write.
    let report = expect_isr_did_not_run(
        case("edge before the DAICR was rewritten", &setup).uio_at(0, UioPin::Uio1, true),
    )
    .run();
    assert!(report.passed(), "{}", report);
}

// ---------------------------------------------------------------------------
// 4. MISR status bits
// ---------------------------------------------------------------------------

#[test]
fn the_misr_starts_clear() {
    // The baseline every assertion below is measured against.
    let report = case("MISR at reset", "")
        .max_cycles(TRIGGER)
        .expect_misr_clear(MISR::all())
        .run();
    assert!(report.passed(), "{}", report);
}

#[test]
fn each_interrupt_source_sets_its_own_misr_bits() {
    // Key.
    let key = expect_isr_ran(
        case(
            "key sets the key MISR bits",
            &format!("    MOV (0xF9), {}\n", micr::KEY_EDGE),
        )
        .key_interrupt_at(TRIGGER),
    )
    .expect_misr_set(MISR::KEY_INTERRUPT_PENDING | MISR::KEY_INTERRUPT_REQUEST_ACTIVE)
    .expect_misr_clear(
        MISR::TIMER_INTERRUPT_PENDING | MISR::BUS_INTERRUPT_PENDING | MISR::UART_INTERRUPT_PENDING,
    )
    .run();
    assert!(key.passed(), "{}", key);

    // Timer.
    let timer = expect_isr_ran(case(
        "timer sets the timer MISR bits",
        &format!(
            "    MOV (0xFC), 50\n    MOV (0xFD), 0\n    MOV (0xFD), 0x90\n    MOV (0xF9), {}\n",
            micr::TIMER_EDGE
        ),
    ))
    .expect_misr_set(MISR::TIMER_INTERRUPT_PENDING | MISR::TIMER_INTERRUPT_REQUEST_ACTIVE)
    .expect_misr_clear(MISR::KEY_INTERRUPT_PENDING | MISR::BUS_INTERRUPT_PENDING)
    .run();
    assert!(timer.passed(), "{}", timer);

    // Minibus, for every code that reaches it.
    let mut bench = TestBench::new("every code sets the bus MISR bits");
    for source in source_codes() {
        if source.code == 0b000 {
            continue;
        }
        let case = case(
            &format!("code {:03b} ({})", source.code, source.name),
            &edge_setup(source.code, source.setup),
        );
        let case = match source.trigger {
            Some(trigger) => trigger(case, TRIGGER),
            None => case,
        };
        bench.add(
            expect_isr_ran(case)
                .expect_misr_set(MISR::BUS_INTERRUPT_PENDING | MISR::BUS_INTERRUPT_REQUEST_ACTIVE)
                .expect_misr_clear(MISR::KEY_INTERRUPT_PENDING | MISR::TIMER_INTERRUPT_PENDING),
        );
    }
    let report = bench.run();
    assert!(report.passed(), "{}", report);
}

#[test]
fn a_key_press_marks_the_request_active_even_when_the_gate_is_shut() {
    // `trigger_key_edge_interrupt` records REQUEST_ACTIVE unconditionally and
    // PENDING only when the MICR lets the interrupt through. The two bits
    // therefore disagree exactly when the gate is shut, which is what tells a
    // program that a key press was seen but suppressed.
    let report = expect_isr_did_not_run(
        case("key pressed with the gate shut", "    MOV (0xF9), 0\n").key_interrupt_at(TRIGGER),
    )
    .expect_misr_set(MISR::KEY_INTERRUPT_REQUEST_ACTIVE)
    .expect_misr_clear(MISR::KEY_INTERRUPT_PENDING)
    .run();
    assert!(report.passed(), "{}", report);
}

#[test]
fn reti_clears_the_misr_bits() {
    // The ISR here returns rather than stopping, so by the time the run ends
    // the MISR must be clear again.
    let program = format!(
        "#! mrasm\n\
         \x20   .ORG 0\n\
         \x20   JR MAIN\n\
         \x20   JR ISR\n\
         MAIN:\n\
         \x20   LDSP 0xEF\n\
         \x20   MOV (0xF9), {}\n\
         \x20   EI\n\
         LOOP:\n\
         \x20   JR LOOP\n\
         ISR:\n\
         \x20   MOV (0xFF), 1\n\
         \x20   RETI\n",
        micr::KEY_EDGE
    );

    let report = TestCase::new("RETI clears the MISR")
        .program(program)
        .max_cycles(BUDGET)
        .key_interrupt_at(TRIGGER)
        // The ISR ran…
        .expect_output_ff(1)
        .expect_running()
        // …and returning cleared both key bits.
        .expect_misr_clear(MISR::KEY_INTERRUPT_PENDING | MISR::KEY_INTERRUPT_REQUEST_ACTIVE)
        .run();
    assert!(report.passed(), "{}", report);

    // Negative control: the same program whose ISR stops instead of returning
    // leaves the bits set, so the assertion above is really about RETI.
    let without_reti = expect_isr_ran(
        case(
            "ISR that never returns",
            &format!("    MOV (0xF9), {}\n", micr::KEY_EDGE),
        )
        .key_interrupt_at(TRIGGER),
    )
    .expect_misr_set(MISR::KEY_INTERRUPT_PENDING | MISR::KEY_INTERRUPT_REQUEST_ACTIVE)
    .run();
    assert!(without_reti.passed(), "{}", without_reti);
}

// ---------------------------------------------------------------------------
// 5. The interrupt-enable flag
// ---------------------------------------------------------------------------

#[test]
fn an_interrupt_is_not_taken_while_the_ie_flag_is_clear() {
    // Same program, but without the `EI`. The interrupt is enabled all the way
    // through the MICR and the DAICR; only the CPU's own flag is missing.
    let without_ei = format!(
        "#! mrasm\n\
         \x20   .ORG 0\n\
         \x20   JR MAIN\n\
         \x20   JR ISR\n\
         MAIN:\n\
         \x20   LDSP 0xEF\n\
         \x20   MOV (0xF9), {}\n\
         LOOP:\n\
         \x20   JR LOOP\n\
         ISR:\n\
         \x20   MOV (0xFF), 1\n\
         \x20   STOP\n",
        micr::KEY_EDGE
    );

    let report = TestCase::new("no EI")
        .program(without_ei)
        .max_cycles(BUDGET)
        .key_interrupt_at(TRIGGER)
        .expect_running()
        .expect_output_ff(0)
        .expect_interrupts_enabled(false)
        .run();
    assert!(report.passed(), "{}", report);

    // Positive control: the identical program with `EI` does take it…
    assert_always_delivered("with EI", |at| {
        case("with EI", &format!("    MOV (0xF9), {}\n", micr::KEY_EDGE)).key_interrupt_at(at)
    });

    // …and the flag is observable before any interrupt arrives.
    let flag_set = case(
        "EI sets the flag",
        &format!("    MOV (0xF9), {}\n", micr::KEY_EDGE),
    )
    .max_cycles(TRIGGER)
    .expect_interrupts_enabled(true)
    .run();
    assert!(flag_set.passed(), "{}", flag_set);
}

// ---------------------------------------------------------------------------
// 6. Timing
// ---------------------------------------------------------------------------

#[test]
fn the_timer_fires_at_the_period_it_was_configured_for() {
    // div1 = 1, div2 = 1, div3 = N gives a period of N cycles, so a program
    // counting ISR entries over a fixed window sees roughly window / N of them.
    let counting_isr = |div3: u8| {
        format!(
            "#! mrasm\n\
             \x20   .ORG 0\n\
             \x20   JR MAIN\n\
             \x20   JR ISR\n\
             MAIN:\n\
             \x20   LDSP 0xEF\n\
             \x20   MOV (0xFC), {div3}\n\
             \x20   MOV (0xFD), 0\n\
             \x20   MOV (0xFD), 0x90\n\
             \x20   MOV (0xF9), {}\n\
             \x20   EI\n\
             LOOP:\n\
             \x20   JR LOOP\n\
             ISR:\n\
             \x20   INC R0\n\
             \x20   ST (0xFF), R0\n\
             \x20   RETI\n",
            micr::TIMER_EDGE
        )
    };

    let entries = |div3: u8| {
        TestCase::new(format!("period {div3}"))
            .program(counting_isr(div3))
            .max_cycles(BUDGET)
            .execute()
            .expect("runs")
            .machine
            .bus()
            .output_ff()
    };

    // Halving the period should raise the number of entries, up to the ISR's
    // own cost and the 8-bit wraparound of the counter.
    let slow = entries(200);
    let fast = entries(100);
    assert!(
        slow > 0,
        "a 200-cycle timer should fire within {} cycles",
        BUDGET
    );
    assert!(
        fast > slow,
        "a faster timer should fire more often, but saw {} at period 100 \
         and {} at period 200",
        fast,
        slow
    );
}
