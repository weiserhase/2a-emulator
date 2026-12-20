//! [nom](https://crates.io/crates/nom)-based parser for [`Command`]s.
use nom::{
    branch::alt,
    bytes::complete::{is_a, tag, tag_no_case},
    character::complete::{digit1, hex_digit1},
    combinator::{complete, map, map_res, opt, rest, value, verify},
    number::complete::{double, float},
    sequence::{delimited, preceded, terminated, tuple},
    IResult,
};

use super::{Command, InputRegister, ScopeSetting, WaveAmount};
use crate::{scope::probe::Probe, tui::Part};

fn ws(input: &str) -> IResult<&str, &str> {
    is_a(" \t")(input)
}

fn nr_hex(input: &str) -> IResult<&str, u8> {
    map_res(preceded(tag_no_case("0x"), hex_digit1), |nr| {
        u8::from_str_radix(nr, 16)
    })(input)
}

fn nr_bin(input: &str) -> IResult<&str, u8> {
    let bits = is_a("01");
    map_res(preceded(tag_no_case("0b"), bits), |nr| {
        u8::from_str_radix(nr, 2)
    })(input)
}

fn nr_dec(input: &str) -> IResult<&str, u8> {
    map_res(digit1, |nr: &str| nr.parse())(input)
}

fn nr_dec_usize(input: &str) -> IResult<&str, usize> {
    map_res(digit1, |nr: &str| nr.parse())(input)
}

fn ws_opt(input: &str) -> IResult<&str, Option<&str>> {
    opt(ws)(input)
}

fn set_ws(input: &str) -> IResult<&str, &str> {
    terminated(tag_no_case("set"), ws)(input)
}

fn unset_ws(input: &str) -> IResult<&str, &str> {
    terminated(tag_no_case("unset"), ws)(input)
}

fn value_u8(input: &str) -> IResult<&str, u8> {
    alt((nr_hex, nr_bin, nr_dec))(input)
}

fn eq_ws(input: &str) -> IResult<&str, &str> {
    delimited(ws_opt, tag("="), ws_opt)(input)
}

fn parse_part(input: &str) -> IResult<&str, Part> {
    let register = value(Part::RegisterBlock, tag_no_case("register"));
    let memory = value(Part::Memory, tag_no_case("memory"));
    let scope = value(Part::Scope, tag_no_case("scope"));
    alt((register, memory, scope))(input)
}

/// `load path/to/program`
fn cmd_load_prgm(input: &str) -> IResult<&str, Command> {
    map(tuple((tag_no_case("load"), ws, rest)), |(_, _, path)| {
        Command::LoadProgram(path)
    })(input)
}

/// `flash` or `flash /dev/ttyUSB0`
fn cmd_flash(input: &str) -> IResult<&str, Command> {
    let flash = tag_no_case("flash");
    map(preceded(flash, opt(preceded(ws, rest))), |port| {
        Command::Flash(port.map(str::trim).filter(|port: &&str| !port.is_empty()))
    })(input)
}

/// `set FC = 99`
fn cmd_set_input_reg(input: &str) -> IResult<&str, Command> {
    let fc = value(InputRegister::Fc, tag_no_case("fc"));
    let fd = value(InputRegister::Fd, tag_no_case("fd"));
    let fe = value(InputRegister::Fe, tag_no_case("fe"));
    let ff = value(InputRegister::Ff, tag_no_case("ff"));
    let input_reg = alt((fc, fd, fe, ff));
    map(
        tuple((opt(set_ws), input_reg, eq_ws, value_u8)),
        |(_, reg, _, val)| Command::SetInputReg(reg, val),
    )(input)
}

/// `set IRG = 0xAB`
fn cmd_set_irg(input: &str) -> IResult<&str, Command> {
    let irg = tag_no_case("IRG");
    map(tuple((set_ws, irg, eq_ws, value_u8)), |(_, _, _, val)| {
        Command::SetIrg(val)
    })(input)
}

/// `set TEMP = 42.0`
fn cmd_set_temp(input: &str) -> IResult<&str, Command> {
    let temp = tag_no_case("TEMP");
    map(tuple((set_ws, temp, eq_ws, float)), |(_, _, _, f)| {
        Command::SetTemp(f)
    })(input)
}

/// `set I1 = 1.1` and `set I2 = 2.2`
fn cmd_set_ix(input: &str) -> IResult<&str, Command> {
    let i1 = map(tuple((tag_no_case("I1"), eq_ws, float)), |(_, _, f)| {
        Command::SetI1(f)
    });
    let i2 = map(tuple((tag_no_case("I2"), eq_ws, float)), |(_, _, f)| {
        Command::SetI2(f)
    });
    preceded(set_ws, alt((i1, i2)))(input)
}

/// `set J1` and `unset J2`
fn cmd_set_jx<'a>(input: &'a str) -> IResult<&str, Command<'a>> {
    let set_j1 = value(Command::SetJ1(true), preceded(set_ws, tag_no_case("J1")));
    let set_j2 = value(Command::SetJ2(true), preceded(set_ws, tag_no_case("J2")));
    let unset_j1 = value(Command::SetJ1(false), preceded(unset_ws, tag_no_case("J1")));
    let unset_j2 = value(Command::SetJ2(false), preceded(unset_ws, tag_no_case("J2")));

    alt((set_j1, set_j2, unset_j1, unset_j2))(input)
}

/// `set UIO1`, `unset UIO2` and same for `UIO3`
fn cmd_set_uiox(input: &str) -> IResult<&str, Command> {
    let set_uio1 = value(
        Command::SetUio1(true),
        preceded(set_ws, tag_no_case("UIO1")),
    );
    let set_uio2 = value(
        Command::SetUio2(true),
        preceded(set_ws, tag_no_case("UIO2")),
    );
    let set_uio3 = value(
        Command::SetUio3(true),
        preceded(set_ws, tag_no_case("UIO3")),
    );
    let unset_uio1 = value(
        Command::SetUio1(false),
        preceded(unset_ws, tag_no_case("UIO1")),
    );
    let unset_uio2 = value(
        Command::SetUio2(false),
        preceded(unset_ws, tag_no_case("UIO2")),
    );
    let unset_uio3 = value(
        Command::SetUio3(false),
        preceded(unset_ws, tag_no_case("UIO3")),
    );
    alt((
        set_uio1, set_uio2, set_uio3, unset_uio1, unset_uio2, unset_uio3,
    ))(input)
}

/// `set CLOCK = 3.6864MHz`
fn cmd_set_clock(input: &str) -> IResult<&str, Command> {
    let clock = tag_no_case("CLOCK");
    map(
        tuple((set_ws, clock, eq_ws, alt((frequency_hz, float_hz)))),
        |(_, _, _, hertz)| Command::SetClock(hertz),
    )(input)
}

/// A bare number, read as Hertz.
fn float_hz(input: &str) -> IResult<&str, f64> {
    double(input)
}

/// `1kHz`, `36.9 kHz`, `1000Hz`, `1.5MHz`
///
/// The `Hz` is is what tells a frequency from a half-period in cycles.
fn frequency_hz(input: &str) -> IResult<&str, f64> {
    let kilo = value(1_000.0_f64, tag_no_case("k"));
    let mega = value(1_000_000.0_f64, tag_no_case("M"));
    map(
        tuple((double, ws_opt, opt(alt((kilo, mega))), tag_no_case("hz"))),
        |(number, _, multiplier, _)| number * multiplier.unwrap_or(1.0),
    )(input)
}

/// `square UIO1 = 250`, `square uio2 100`, `square UIO1 = 1kHz`
fn cmd_square_uio(input: &str) -> IResult<&str, Command> {
    let uio1 = value(1_u8, tag_no_case("UIO1"));
    let uio2 = value(2_u8, tag_no_case("UIO2"));
    let uio3 = value(3_u8, tag_no_case("UIO3"));
    let pin = alt((uio1, uio2, uio3));
    let sep = alt((eq_ws, ws));
    // A frequency is a number too so it needs to be tried first otherwise the
    // plain cycle count would leave the Hz behind.
    let as_frequency = map(frequency_hz, WaveAmount::Frequency);
    let as_cycles = map(nr_dec_usize, WaveAmount::Cycles);
    let amount = alt((as_frequency, as_cycles));
    map(
        tuple((terminated(tag_no_case("square"), ws), pin, sep, amount)),
        |(_, pin, _, amount)| Command::SquareUio(pin, amount),
    )(input)
}

/// `scope`, and nothing after it: the same as `show scope`. Anything after
/// it would be a [`cmd_scope_setting`].
fn cmd_scope(input: &str) -> IResult<&str, Command> {
    let nothing_more = verify(rest, |rest: &str| rest.trim().is_empty());
    value(
        Command::Show(Part::Scope),
        terminated(tag_no_case("scope"), nothing_more),
    )(input)
}

/// `500us`, `1 ms`, `0.2s`, `2ms/div`: seconds per division.
fn time_per_div(input: &str) -> IResult<&str, f64> {
    let unit = alt((
        value(1e-3, tag_no_case("ms")),
        value(1e-6, tag_no_case("us")),
        value(1e-6, tag("\u{b5}s")),
        value(1.0, tag_no_case("s")),
    ));
    map(
        tuple((double, ws_opt, unit, opt(tag_no_case("/div")))),
        |(number, _, unit, _)| number * unit,
    )(input)
}

/// All of the rest, as probes: `AO1 AO2 UIO1`, `AO1, FF.3`.
fn probes(input: &str) -> IResult<&str, Vec<Probe>> {
    let probes: Option<Vec<Probe>> = input
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|name| !name.is_empty())
        .map(Probe::parse)
        .collect();
    match probes {
        Some(probes) if !probes.is_empty() => Ok(("", probes)),
        _ => Err(nom::Err::Error((input, nom::error::ErrorKind::Verify))),
    }
}

/// `on`, `off`, or a probe to trigger on.
fn trigger_setting(input: &str) -> IResult<&str, ScopeSetting> {
    let on = value(ScopeSetting::Trigger(true), tag_no_case("on"));
    let off = value(ScopeSetting::Trigger(false), tag_no_case("off"));
    let probe = |input| match probes(input) {
        Ok((rest, probes)) if probes.len() == 1 => Ok((rest, ScopeSetting::TriggerOn(probes[0]))),
        _ => Err(nom::Err::Error((input, nom::error::ErrorKind::Verify))),
    };
    alt((on, off, probe))(input)
}

/// `scope auto`, `scope 500us`, `scope trigger on|off|AO2`,
/// `scope AO1 AO2 UIO1 FF.3`
fn cmd_scope_setting(input: &str) -> IResult<&str, Command> {
    let auto = value(ScopeSetting::Auto, tag_no_case("auto"));
    let per_div = map(time_per_div, ScopeSetting::PerDiv);
    let trigger = preceded(terminated(tag_no_case("trigger"), ws), trigger_setting);
    let probes = map(probes, ScopeSetting::Probes);
    map(
        preceded(
            terminated(tag_no_case("scope"), ws),
            alt((auto, trigger, per_div, probes)),
        ),
        Command::ScopeSetting,
    )(input)
}

/// `show blub`
fn cmd_show(input: &str) -> IResult<&str, Command> {
    map(
        tuple((tag_no_case("show"), ws, parse_part)),
        |(_, _, part)| Command::Show(part),
    )(input)
}

/// `quit`
fn cmd_quit(input: &str) -> IResult<&str, Command> {
    let quit = tag_no_case("quit");
    let exit = tag_no_case("exit");
    value(Command::Quit, alt((quit, exit)))(input)
}

/// `next N`
fn cmd_next(input: &str) -> IResult<&str, Command> {
    let next = tag_no_case("next");
    map(preceded(next, opt(preceded(ws, nr_dec_usize))), |nr| {
        Command::Next(nr.unwrap_or(1))
    })(input)
}

pub fn parse_cmd(input: &str) -> IResult<&str, Command> {
    let cmd = alt((
        cmd_load_prgm,
        cmd_flash,
        cmd_set_input_reg,
        cmd_set_irg,
        cmd_set_temp,
        cmd_set_ix,
        cmd_set_jx,
        cmd_set_uiox,
        cmd_set_clock,
        cmd_square_uio,
        cmd_scope_setting,
        cmd_scope,
        cmd_show,
        cmd_next,
        cmd_quit,
    ));
    complete(delimited(ws_opt, cmd, ws_opt))(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_load_prgm_test() {
        let parse = cmd_load_prgm;
        use Command::*;

        assert!(parse("loadx/a b c/z").is_err());
        assert!(parse("load").is_err());
        assert_eq!(parse("load x/y/z"), Ok(("", LoadProgram("x/y/z"))));
        assert_eq!(parse("load x/a b c/z"), Ok(("", LoadProgram("x/a b c/z"))));
        assert_eq!(
            parse("load \tx/a b c/z"),
            Ok(("", LoadProgram("x/a b c/z")))
        );
        assert_eq!(
            parse("load \t x/a b c/z"),
            Ok(("", LoadProgram("x/a b c/z")))
        );
        assert_eq!(parse("load\tx/a b c/z"), Ok(("", LoadProgram("x/a b c/z"))));
    }

    #[test]
    fn cmd_flash_test() {
        let parse = parse_cmd;
        use Command::*;

        assert_eq!(parse("flash"), Ok(("", Flash(None))));
        assert_eq!(parse("flash  "), Ok(("", Flash(None))));
        assert_eq!(parse("FLASH COM3"), Ok(("", Flash(Some("COM3")))));
        assert_eq!(
            parse("flash /dev/ttyUSB0 "),
            Ok(("", Flash(Some("/dev/ttyUSB0"))))
        );
    }

    #[test]
    fn cmd_set_input_reg_test() {
        let parse = cmd_set_input_reg;
        use Command::*;
        use InputRegister::*;

        assert_eq!(parse("fC =9"), Ok(("", SetInputReg(Fc, 9))));
        assert_eq!(parse("set fC = 0x12"), Ok(("", SetInputReg(Fc, 0x12))));
        assert_eq!(parse("sEt FF = 0b10"), Ok(("", SetInputReg(Ff, 0b10))));
        assert!(parse("set FB = 0x11").is_err());
    }

    #[test]
    fn cmd_set_irg_test() {
        let parse = cmd_set_irg;
        use Command::*;

        assert_eq!(parse("set irg = 0xA3"), Ok(("", SetIrg(0xA3))));
        assert_eq!(parse("set IRG = 0xA3"), Ok(("", SetIrg(0xA3))));
        assert_eq!(parse("set IRG=0x00"), Ok(("", SetIrg(0x00))));
        assert!(parse("IRG=0x00").is_err());
    }

    #[test]
    fn cmd_set_ix_test() {
        let parse = cmd_set_ix;
        use Command::*;

        assert_eq!(parse("set i1 = 1.1"), Ok(("", SetI1(1.1))));
        assert_eq!(parse("set i2 = 2.2"), Ok(("", SetI2(2.2))));
        assert!(parse("i2 = 2.2").is_err());
        assert!(parse("I=0x00").is_err());
    }

    #[test]
    fn cmd_set_jx_test() {
        let parse = cmd_set_jx;
        use Command::*;

        assert_eq!(parse("set J1"), Ok(("", SetJ1(true))));
        assert_eq!(parse("set j2"), Ok(("", SetJ2(true))));
        assert_eq!(parse("unset j1"), Ok(("", SetJ1(false))));
        assert_eq!(parse("unset J2"), Ok(("", SetJ2(false))));
        assert_eq!(parse("set j2 = true"), Ok((" = true", SetJ2(true))));
        assert!(parse("I2").is_err());
    }

    #[test]
    fn cmd_next_works() {
        let parse = cmd_next;
        use Command::*;

        assert_eq!(parse("next"), Ok(("", Next(1))));
        assert_eq!(parse("next "), Ok((" ", Next(1))));
        assert_eq!(parse("next 10"), Ok(("", Next(10))));
        assert_eq!(parse("next\t123456789"), Ok(("", Next(123456789))));
        assert_eq!(parse("next  42x"), Ok(("x", Next(42))));
    }

    #[test]
    fn cmd_set_uiox_test() {
        let parse = cmd_set_uiox;
        use Command::*;

        assert_eq!(parse("set uIO1"), Ok(("", SetUio1(true))));
        assert_eq!(parse("set UiO2"), Ok(("", SetUio2(true))));
        assert_eq!(parse("set UIo3"), Ok(("", SetUio3(true))));
        assert_eq!(parse("UNset uIO1"), Ok(("", SetUio1(false))));
        assert_eq!(parse("UNset UiO2"), Ok(("", SetUio2(false))));
        assert_eq!(parse("UNset UIo3"), Ok(("", SetUio3(false))));
        assert!(parse("UIO1").is_err());
    }

    #[test]
    fn cmd_show_test() {
        let parse = cmd_show;
        use Command::*;

        assert_eq!(parse("show memory"), Ok(("", Show(Part::Memory))));
        assert_eq!(parse("show register"), Ok(("", Show(Part::RegisterBlock))));
        assert!(parse("show foo").is_err());
    }

    #[test]
    fn cmd_quit_test() {
        let parse = cmd_quit;
        use Command::*;

        assert_eq!(parse("quit"), Ok(("", Quit)));
        assert_eq!(parse("exit"), Ok(("", Quit)));
    }

    #[test]
    fn parse_cmd_test() {
        let parse = parse_cmd;
        use Command::*;
        use InputRegister::*;

        assert_eq!(parse("load path"), Ok(("", LoadProgram("path"))));
        assert_eq!(parse("fD = 0xFE"), Ok(("", SetInputReg(Fd, 0xFE))));
        assert_eq!(parse("set IRG = 0b10101101"), Ok(("", SetIrg(0b10101101))));
        assert_eq!(parse("set TEMP = 1.234"), Ok(("", SetTemp(1.234))));
        assert_eq!(parse("set I1 = 5.678"), Ok(("", SetI1(5.678))));
        assert_eq!(parse("set I2 = 8.765"), Ok(("", SetI2(8.765))));
        assert_eq!(parse("set J1\t"), Ok(("", SetJ1(true))));
        assert_eq!(parse("set J2"), Ok(("", SetJ2(true))));
        assert_eq!(parse("unset J1"), Ok(("", SetJ1(false))));
        assert_eq!(parse("unset J2"), Ok(("", SetJ2(false))));
        assert_eq!(parse("set UIO1"), Ok(("", SetUio1(true))));
        assert_eq!(parse("scope"), Ok(("", Show(Part::Scope))));
        assert_eq!(parse(" SCOPE "), Ok(("", Show(Part::Scope))));
        assert_eq!(parse("show scope"), Ok(("", Show(Part::Scope))));
        assert_eq!(
            parse("scope auto"),
            Ok(("", ScopeSetting(super::ScopeSetting::Auto)))
        );
        assert_eq!(
            parse("scope 500us"),
            Ok(("", ScopeSetting(super::ScopeSetting::PerDiv(500e-6))))
        );
        assert_eq!(
            parse("scope 2 ms/div"),
            Ok(("", ScopeSetting(super::ScopeSetting::PerDiv(2e-3))))
        );
        assert_eq!(
            parse("scope 0.5s"),
            Ok(("", ScopeSetting(super::ScopeSetting::PerDiv(0.5))))
        );
        assert_eq!(
            parse("scope trigger off"),
            Ok(("", ScopeSetting(super::ScopeSetting::Trigger(false))))
        );
        assert_eq!(
            parse("scope trigger uio1"),
            Ok((
                "",
                ScopeSetting(super::ScopeSetting::TriggerOn(
                    Probe::parse("UIO1").unwrap()
                ))
            ))
        );
        assert_eq!(
            parse("scope AO1 ao2, UIO1 FF.3"),
            Ok((
                "",
                ScopeSetting(super::ScopeSetting::Probes(
                    ["AO1", "AO2", "UIO1", "FF.3"]
                        .iter()
                        .map(|name| Probe::parse(name).unwrap())
                        .collect()
                ))
            ))
        );
        // Something the scope does not know is not the plain `scope`.
        assert!(parse("scope fast").is_err());
        assert!(parse("scope AO1 AO7").is_err());
        assert_eq!(parse("\tset UIO2"), Ok(("", SetUio2(true))));
        assert_eq!(parse("set UIO3"), Ok(("", SetUio3(true))));
        assert_eq!(parse("unset UIO1"), Ok(("", SetUio1(false))));
        assert_eq!(parse("unset UIO2 "), Ok(("", SetUio2(false))));
        assert_eq!(parse("unset UIO3"), Ok(("", SetUio3(false))));
        use WaveAmount::*;
        assert_eq!(
            parse("square UIO1 = 250"),
            Ok(("", SquareUio(1, Cycles(250))))
        );
        assert_eq!(
            parse("square uio2 100"),
            Ok(("", SquareUio(2, Cycles(100))))
        );
        assert_eq!(parse("SQUARE UIO3=1"), Ok(("", SquareUio(3, Cycles(1)))));
        assert_eq!(parse("square UIO1 0"), Ok(("", SquareUio(1, Cycles(0)))));
        assert_eq!(
            parse("square UIO1 = 1000Hz"),
            Ok(("", SquareUio(1, Frequency(1000.0))))
        );
        assert_eq!(
            parse("square UIO1 = 1kHz"),
            Ok(("", SquareUio(1, Frequency(1000.0))))
        );
        assert_eq!(
            parse("set CLOCK = 3.6864MHz"),
            Ok(("", SetClock(3_686_400.0)))
        );
        assert_eq!(parse("set clock = 1000"), Ok(("", SetClock(1000.0))));
        assert_eq!(Frequency(1000.0).half_period(7_372_800.0), 3686);
        assert_eq!(Cycles(250).half_period(7_372_800.0), 250);
        assert!(parse("square UIO4 = 1").is_err());
        assert!(parse("square UIO1").is_err());
        assert_eq!(parse(" show memory"), Ok(("", Show(Part::Memory))));
        assert_eq!(parse("quit"), Ok(("", Quit)));
    }
}
