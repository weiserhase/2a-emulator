use emulator_2a_lib::{
    compiler::ByteCode,
    machine::{mr2i::Mr2iProgram, AnyMachine, Architecture, Machine, RegisterNumber, StepMode},
};
use tui::{
    buffer::Buffer,
    layout::{Margin, Rect},
    style::Style,
    widgets::{StatefulWidget, Widget},
};

use std::{
    ops::{Deref, DerefMut},
    path::PathBuf,
};

use crate::{
    args::InitialMachineConfiguration,
    helpers,
    scope::{
        probe::Probe,
        screen::{Recording, Scope, ScopeScreen},
        SAMPLE_RATE,
    },
    tui::{
        display::Display,
        show_widgets::{MemoryWidget, RegisterBlockWidget, RegisterLine},
        BoardInfoSidebarWidget,
    },
};

const ONE_SPACE: u16 = 1;
const BYTE_WIDTH: u16 = 8;
const OUTPUT_REGISTER_WIDGET_WIDTH: u16 = 2 * BYTE_WIDTH + ONE_SPACE;
const OUTPUT_REGISTER_WIDGET_HEIGHT: u16 = 3;
const INPUT_REGISTER_WIDGET_WIDTH: u16 = 4 * BYTE_WIDTH + 3 * ONE_SPACE;
const INPUT_REGISTER_WIDGET_HEIGHT: u16 = 3;
const BOARD_INFO_SIDEBAR_WIDGET_WIDTH: u16 = 20;
/// The register block: a name, a space and eight bits, then a gap.
const REGISTER_BLOCK_WIDGET_WIDTH: u16 = 3 + BYTE_WIDTH + 2 * ONE_SPACE;
/// The narrowest the memory display works with, next to the registers.
const MEMORY_WIDGET_MIN_WIDTH: u16 = 50;
const SHOW_PART_START_Y_OFFSET: u16 =
    INPUT_REGISTER_WIDGET_HEIGHT + OUTPUT_REGISTER_WIDGET_HEIGHT + 2 * ONE_SPACE;

/// Widget for drawing the machine.
///
/// # Example
///
/// ```text
/// Outputs:
/// 00001011 00000000
///       FF       FE
///
/// Inputs:
/// 00000000 00000000 00001010 00000001
///       FF       FE       FD       FC
///
/// Registers:
/// R0 00000001
/// R1 00001010
/// R2 00000000
/// PC 00000101
/// FR 00000000
/// SP 00000000
/// R6 00000001
/// R7 11111100
/// ```
pub struct MachineWidget;

/// State necessary to draw the [`MachineWidget`] widget.
pub struct MachineState {
    /// The machine that is drawn, a Minirechner 2a or 2i.
    pub machine: AnyMachine,
    /// The part currently displayed by the TUI.
    pub part: Part,
    /// Counting draw cycles.
    pub draw_counter: usize,
    /// Is the auto run mode active?
    pub auto_run_mode: bool,
    /// Half-period, in clock cycles, of a square wave driven onto UIO1..UIO3.
    /// `None` leaves the pin under manual control.
    uio_squares: [Option<usize>; 3],
    /// Clock cycles counted since a square wave was last (re)configured.
    uio_square_cycle: usize,
    /// Clock edges emulated since the session started.
    ///
    /// Deliberately not [`uio_square_cycle`](Self::uio_square_cycle), which
    /// restarts whenever a wave is reconfigured. This one only ever counts up,
    /// so the oscilloscope keeps a single consistent time axis.
    cycle: usize,
    /// The oscilloscope of the `show scope` part, once it was asked for.
    scope: Option<EmbeddedScope>,
    /// Whether the machine was clocked by hand since autorun was last on.
    /// The oscilloscope then shows the newest samples and the current levels,
    /// so that every step shows on it.
    stepping: bool,
    /// The clock frequency of the emulated machine, in Hertz.
    clock_frequency: f64,
    /// Currenly active program.
    program: Option<PathBuf>,
}

/// Displayable parts.
///
/// These parts have a widget implementation and can be rendered by the TUI.
/// Selecting these parts can be done using the `show ...` command interactively.
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub enum Part {
    RegisterBlock,
    Memory,
    /// The oscilloscope on the analog output AO1.
    Scope,
}

/// The oscilloscope shown as a [`Part`]: what its probes recorded, and its
/// settings.
#[derive(Debug)]
struct EmbeddedScope {
    recording: Recording,
    /// The cycle the next sample is due at. Samples are spaced in emulated
    /// time, so that times on the screen are the machine's.
    next_sample: f64,
    cycles_per_sample: f64,
    scope: Scope,
}

impl EmbeddedScope {
    fn new(probes: Vec<Probe>, cycle: usize, clock: f64, scope: Scope) -> Self {
        EmbeddedScope {
            recording: Recording::new(probes, SAMPLE_RATE),
            next_sample: cycle as f64,
            cycles_per_sample: clock / SAMPLE_RATE,
            scope,
        }
    }

    /// Record the probes for every sample due before the clock edge `until`.
    ///
    /// Called before each edge, with the levels that hold until it.
    fn sample(&mut self, until: usize, machine: &AnyMachine) {
        if self.next_sample >= until as f64 {
            return;
        }
        let values: Vec<f32> = self
            .recording
            .probes()
            .iter()
            .map(|probe| probe.read(machine.bus()))
            .collect();
        while self.next_sample < until as f64 {
            self.recording.push(values.iter().copied());
            self.next_sample += self.cycles_per_sample;
        }
    }
}

impl MachineState {
    /// Create a new MachineState.
    ///
    /// The given [`InitialMachineConfiguration`] is used to configure the underlying
    /// [`Machine`]. Initially the additional displayed part is the [`Part::RegisterBlock`].
    pub fn new(conf: &InitialMachineConfiguration) -> Self {
        MachineState::with_machine(
            AnyMachine::new(Architecture::Mr2a, conf.clone().into()),
            None,
        )
    }
    /// Create a new MachineState around `machine`, which runs `program`.
    fn with_machine(machine: AnyMachine, program: Option<PathBuf>) -> Self {
        MachineState {
            part: Part::RegisterBlock,
            machine,
            draw_counter: 0,
            auto_run_mode: false,
            uio_squares: [None; 3],
            uio_square_cycle: 0,
            cycle: 0,
            scope: None,
            stepping: false,
            clock_frequency: emulator_2a_lib::machine::DEFAULT_CLOCK_FREQUENCY,
            program,
        }
    }
    /// Create a new MachineState with a program.
    ///
    /// The difference between this and [`new`] is, that the program will be loaded
    /// before the configuration is applied. This allows the configuration to apply
    /// input register values.
    pub fn new_with_program<P: Into<PathBuf>>(
        conf: &InitialMachineConfiguration,
        path: P,
        program: ByteCode,
    ) -> Self {
        let machine = Machine::new_with_program(conf.clone().into(), program);
        MachineState::with_machine(machine.into(), Some(path.into()))
    }
    /// Create a new MachineState running a Minirechner 2i microprogram.
    pub fn new_with_microprogram<P: Into<PathBuf>>(
        conf: &InitialMachineConfiguration,
        path: P,
        program: Mr2iProgram,
    ) -> Self {
        let mut machine = AnyMachine::new(Architecture::Mr2i, conf.clone().into());
        machine.load_mr2i(program);
        MachineState::with_machine(machine, Some(path.into()))
    }
    /// Select another part for display.
    ///
    /// The oscilloscope starts recording AO1 the first time it is shown, and
    /// keeps doing so, so that it still knows the signal when shown again.
    pub fn show(&mut self, part: Part) {
        if part == Part::Scope {
            self.scope();
        }
        self.part = part;
    }

    /// The oscilloscope's settings, starting it on AO1 if it is not running.
    pub fn scope(&mut self) -> &mut Scope {
        let (cycle, clock) = (self.cycle, self.clock_frequency);
        &mut self
            .scope
            .get_or_insert_with(|| {
                EmbeddedScope::new(vec![Probe::AO1], cycle, clock, Scope::new(SAMPLE_RATE))
            })
            .scope
    }

    /// Probe `probes` with the oscilloscope from now on, keeping its settings.
    ///
    /// What the previous probes recorded is dropped.
    pub fn set_scope_probes(&mut self, probes: Vec<Probe>) {
        let settings = self.scope().clone();
        self.scope = Some(EmbeddedScope::new(
            probes,
            self.cycle,
            self.clock_frequency,
            settings,
        ));
    }

    /// The clock frequency of the emulated machine, in Hertz.
    pub fn clock_frequency(&self) -> f64 {
        self.clock_frequency
    }

    /// Set the clock frequency of the emulated machine, in Hertz.
    ///
    /// This changes no emulated behaviour — the machine is driven by cycles,
    /// not by time. It sets how cycles are reported as time, how fast autorun
    /// paces itself, and how a square wave given as a frequency is converted
    /// into cycles.
    pub fn set_clock_frequency(&mut self, clock_frequency: f64) {
        if clock_frequency > 0.0 {
            self.clock_frequency = clock_frequency;
            self.machine.set_clock_frequency(clock_frequency);
            if let Some(embedded) = &mut self.scope {
                embedded.cycles_per_sample = clock_frequency / SAMPLE_RATE;
            }
        }
    }

    /// Drive a square wave onto UIO `pin` (1, 2 or 3).
    ///
    /// `half_period` is the number of clock cycles the pin is held at each
    /// level, so a full period is twice that. A `half_period` of zero stops
    /// the wave and leaves the pin where it is.
    pub fn set_uio_square(&mut self, pin: u8, half_period: usize) {
        if let Some(slot) = self.uio_squares.get_mut(pin as usize - 1) {
            *slot = if half_period == 0 {
                None
            } else {
                Some(half_period)
            };
            self.uio_square_cycle = 0;
        }
    }

    /// Stop driving a square wave onto UIO `pin`, if one is running.
    ///
    /// Used when the user sets the pin by hand, which has to win over the
    /// generator; otherwise the next clock edge would immediately overwrite it.
    pub fn clear_uio_square(&mut self, pin: u8) {
        if let Some(slot) = self.uio_squares.get_mut(pin as usize - 1) {
            *slot = None;
        }
    }

    /// Press the CLK key: one clock edge, or in instruction step mode the
    /// rest of the current instruction (2a) or microinstruction (2i).
    /// Returns the number of clock edges.
    ///
    /// This deliberately shadows [`AnyMachine::trigger_key_clock`], which is
    /// otherwise reachable through this type's [`Deref`] impl. Inherent
    /// methods take precedence over `Deref`, so every existing caller picks
    /// this up and no clock edge can bypass the wave generator or the
    /// oscilloscope. That is also why the library steps through the
    /// instruction with our own clock: every edge has to drive the square
    /// waves and count towards the time the oscilloscope shows.
    pub fn trigger_key_clock(&mut self) -> usize {
        let MachineState {
            machine,
            uio_squares,
            uio_square_cycle,
            cycle,
            scope,
            ..
        } = self;
        let mut edge = |machine: &mut AnyMachine| {
            clock_edge(machine, uio_squares, uio_square_cycle, cycle, scope)
        };
        let edges = match machine.step_mode() {
            StepMode::Real => {
                edge(machine);
                1
            }
            StepMode::Assembly => machine.step_instruction(edge),
        };
        if !self.auto_run_mode {
            self.stepping = true;
        }
        edges
    }

    pub fn toggle_auto_run_mode(&mut self) {
        self.auto_run_mode = !self.auto_run_mode;
        if self.auto_run_mode {
            self.stepping = false;
        }
    }

    pub fn toggle_step_mode(&mut self) {
        let new_mode = match self.machine.step_mode() {
            StepMode::Real => StepMode::Assembly,
            StepMode::Assembly => StepMode::Real,
        };
        self.machine.set_step_mode(new_mode);
    }

    /// Load an assembled program, switching the board to the 2a if needed.
    pub fn load_program(&mut self, path: PathBuf, bytecode: ByteCode) {
        self.machine.load_mr2a(bytecode);
        self.program = Some(path);
    }

    /// Load a microprogram, switching the board to the 2i if needed.
    pub fn load_microprogram(&mut self, path: PathBuf, program: Mr2iProgram) {
        self.machine.load_mr2i(program);
        self.program = Some(path);
    }

    /// Where the program display should point: the PC on the 2a, the address
    /// of the current word on the 2i.
    pub fn program_position(&self) -> Option<u8> {
        match &self.machine {
            AnyMachine::Mr2a(machine) => Some(*machine.registers().get(RegisterNumber::R3)),
            AnyMachine::Mr2i(machine) => machine.current_word().map(|(address, _)| address as u8),
        }
    }

    pub fn program_path(&self) -> Option<&PathBuf> {
        self.program.as_ref()
    }
}

/// Emulate a clock edge, driving any configured square waves first and
/// sampling the oscilloscope.
fn clock_edge(
    machine: &mut AnyMachine,
    uio_squares: &[Option<usize>; 3],
    uio_square_cycle: &mut usize,
    cycle: &mut usize,
    scope: &mut Option<EmbeddedScope>,
) {
    for (index, half_period) in uio_squares.iter().enumerate() {
        let half_period = match half_period {
            Some(half_period) => *half_period,
            None => continue,
        };
        // Start low, so the first edge a program sees is a rising one.
        let level = (*uio_square_cycle / half_period) % 2 == 1;
        match index {
            0 => machine.set_universal_input_output1(level),
            1 => machine.set_universal_input_output2(level),
            2 => machine.set_universal_input_output3(level),
            _ => unreachable!("there are only three UIO pins"),
        }
    }
    *uio_square_cycle = uio_square_cycle.wrapping_add(1);
    // Before the edge: the levels now hold until it.
    let until = cycle.wrapping_add(1);
    if let Some(embedded) = scope {
        embedded.sample(until, machine);
    }
    machine.trigger_clock_edge();
    *cycle = until;
}

/// The registers of `machine` as the register block shows them.
fn register_lines(machine: &AnyMachine) -> Vec<RegisterLine> {
    match machine {
        AnyMachine::Mr2a(machine) => machine
            .registers()
            .content()
            .iter()
            .enumerate()
            .map(|(index, content)| {
                let name = match index {
                    3 => "PC".to_owned(),
                    4 => "FR".to_owned(),
                    5 => "SP".to_owned(),
                    i => format!("R{}", i),
                };
                // The user cannot influence these directly
                RegisterLine::byte(name, *content, index > 3)
            })
            .collect(),
        AnyMachine::Mr2i(machine) => {
            let mut lines: Vec<_> = machine
                .registers()
                .iter()
                .enumerate()
                .map(|(index, content)| RegisterLine::byte(format!("R{}", index), *content, false))
                .collect();
            let flags = machine.flags();
            lines.push(RegisterLine::text(format!(
                "C{} Z{} N{}",
                flags.carry as u8, flags.zero as u8, flags.negative as u8
            )));
            lines.push(RegisterLine::text(format!("IFQ {}", machine.ifq() as u8)));
            lines
        }
    }
}

impl MachineWidget {
    /// Renders the [`OutputRegisterWidget`] correctly.
    fn render_output_registers(&self, area: Rect, buf: &mut Buffer, state: &mut MachineState) {
        // Fetch output register values
        let out_fe = state.machine.bus().output_fe();
        let out_ff = state.machine.bus().output_ff();
        // Calculate area
        let inner_area = Rect {
            width: OUTPUT_REGISTER_WIDGET_WIDTH,
            height: OUTPUT_REGISTER_WIDGET_HEIGHT,
            ..area
        };
        // Draw!
        OutputRegisterWidget.render(inner_area, buf, &mut (out_fe, out_ff));
    }
    /// Renders the [`InputRegisterWidget`] corretly.
    fn render_input_registers(&self, area: Rect, buf: &mut Buffer, state: &mut MachineState) {
        // Fetch input register values
        let in_fc = state.machine.bus().read(0xFC);
        let in_fd = state.machine.bus().read(0xFD);
        let in_fe = state.machine.bus().read(0xFE);
        let in_ff = state.machine.bus().read(0xFF);
        // Calculate area
        let inner_area = Rect {
            y: area.y + OUTPUT_REGISTER_WIDGET_HEIGHT + ONE_SPACE,
            width: INPUT_REGISTER_WIDGET_WIDTH,
            height: INPUT_REGISTER_WIDGET_HEIGHT,
            ..area
        };
        // Draw!
        InputRegisterWidget.render(inner_area, buf, &mut (in_fc, in_fd, in_fe, in_ff));
    }
    /// Renders the [`BoardInfoSidebarWidget`] correctly.
    fn render_board_info_sidebar(&self, area: Rect, buf: &mut Buffer, state: &mut MachineState) {
        if area.width > INPUT_REGISTER_WIDGET_WIDTH + BOARD_INFO_SIDEBAR_WIDGET_WIDTH {
            // Actually draw the information
            let sidebar_area = Rect {
                x: area.x + area.width - BOARD_INFO_SIDEBAR_WIDGET_WIDTH,
                width: BOARD_INFO_SIDEBAR_WIDGET_WIDTH,
                ..area
            };
            BoardInfoSidebarWidget.render(sidebar_area, buf, state)
        } else {
            // There's not enough space. Show a hint, that not everything is displayed.
            buf.set_string(area.right() - 3, area.bottom() - 1, "...", *helpers::DIMMED);
        }
    }
}

/// Draw the input register content.
///
/// # Example
/// ```
/// Inputs:
/// 00000000 00000000 00010100 00001010
///       FF       FE       FD       FC
/// ```
struct InputRegisterWidget;

impl StatefulWidget for InputRegisterWidget {
    /// Input registers FC, FD, FE, FF.
    type State = (u8, u8, u8, u8);

    fn render(self, area: Rect, buf: &mut Buffer, (fc, fd, fe, ff): &mut Self::State) {
        // Some helper constants
        const LABEL_OFFSET: u16 = 6;
        const BYTE_SPACE: u16 = BYTE_WIDTH + ONE_SPACE;
        // Make sure everything is fine. This should never fail, as
        // the interface does not draw unless a certain size is available.
        debug_assert!(area.width >= INPUT_REGISTER_WIDGET_WIDTH);
        debug_assert!(area.height >= INPUT_REGISTER_WIDGET_HEIGHT);
        // Display the "Inputs" header
        buf.set_string(area.x, area.y, "Inputs:", *helpers::DIMMED);
        // Display all the registers in binary
        render_byte(buf, area.x, area.y + 1, *ff);
        render_byte(buf, area.x + BYTE_SPACE, area.y + 1, *fe);
        render_byte(buf, area.x + 2 * BYTE_SPACE, area.y + 1, *fd);
        render_byte(buf, area.x + 3 * BYTE_SPACE, area.y + 1, *fc);
        buf.set_string(area.x + LABEL_OFFSET, area.y + 2, "FF", *helpers::DIMMED);
        buf.set_string(
            area.x + LABEL_OFFSET + BYTE_SPACE,
            area.y + 2,
            "FE",
            *helpers::DIMMED,
        );
        buf.set_string(
            area.x + LABEL_OFFSET + 2 * BYTE_SPACE,
            area.y + 2,
            "FD",
            *helpers::DIMMED,
        );
        buf.set_string(
            area.x + LABEL_OFFSET + 3 * BYTE_SPACE,
            area.y + 2,
            "FC",
            *helpers::DIMMED,
        );
    }
}

/// Draw the output register content.
///
/// # Example
/// ```
/// Outputs:
/// 00011110 00000000
///       FF       FE
/// ```
struct OutputRegisterWidget;

impl StatefulWidget for OutputRegisterWidget {
    /// Output registers FE and FF
    type State = (u8, u8);

    fn render(self, area: Rect, buf: &mut Buffer, (fe, ff): &mut Self::State) {
        // Make sure everything is fine. This should never fail, as
        // the interface does not draw unless a certain size is available.
        debug_assert!(area.width >= OUTPUT_REGISTER_WIDGET_WIDTH);
        debug_assert!(area.height >= OUTPUT_REGISTER_WIDGET_HEIGHT);
        buf.set_string(area.x, area.x, "Outputs:", *helpers::DIMMED);
        render_byte(buf, area.x, area.y + 1, *ff);
        render_byte(buf, area.x + 9, area.y + 1, *fe);
        buf.set_string(area.x + 6, area.y + 2, "FF", *helpers::DIMMED);
        buf.set_string(area.x + 15, area.y + 2, "FE", *helpers::DIMMED);
    }
}

impl StatefulWidget for MachineWidget {
    type State = MachineState;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        // Leave some space between the border and everything else
        let area = area.inner(&Margin {
            vertical: 1,
            horizontal: 1,
        });
        // Render all the different parts interface.
        self.render_output_registers(area, buf, state);
        self.render_input_registers(area, buf, state);
        self.render_board_info_sidebar(area, buf, state);
        // Calculate remaining space
        let show_top = area.top() + SHOW_PART_START_Y_OFFSET;
        let show_area = Rect {
            y: show_top,
            height: area.bottom().saturating_sub(show_top),
            width: area.width.saturating_sub(BOARD_INFO_SIDEBAR_WIDGET_WIDTH),
            ..area
        };
        // The registers always stay in view, on the left; the selected part
        // goes next to them. Only the memory display, which needs the room,
        // takes the whole width when there is not enough for both.
        let beside = Rect {
            x: show_area.x + REGISTER_BLOCK_WIDGET_WIDTH,
            width: show_area.width.saturating_sub(REGISTER_BLOCK_WIDGET_WIDTH),
            ..show_area
        };
        let registers_fit = state.part != Part::Memory || beside.width >= MEMORY_WIDGET_MIN_WIDTH;
        if registers_fit {
            RegisterBlockWidget(register_lines(&state.machine)).render(show_area, buf);
        }
        let part_area = if registers_fit { beside } else { show_area };

        match state.part {
            Part::Memory => {
                let memory = state.machine.bus().memory();
                MemoryWidget(memory).render(part_area, buf)
            }
            // Nothing besides the registers.
            Part::RegisterBlock => {}
            Part::Scope => {
                let machine = &state.machine;
                let embedded = state.scope.as_mut().expect("shown scopes are started");
                let picture = if state.stepping {
                    let now: Vec<f32> = embedded
                        .recording
                        .probes()
                        .iter()
                        .map(|probe| probe.read(machine.bus()))
                        .collect();
                    embedded.scope.picture_now(&embedded.recording, &now)
                } else {
                    embedded.scope.picture(&embedded.recording)
                };
                ScopeScreen {
                    scope: &embedded.scope,
                    picture: &picture,
                }
                .render(part_area, buf)
            }
        }

        // Update draw_counter
        state.draw_counter = state.draw_counter.overflowing_add(1).0;
    }
}

/// Render the given `byte` at the given `x`/`y` position.
///
/// The [`Display`] trait is used to convert the `byte` to a String.
/// If the `byte` is zero, it will be rendered with the default [`Style`].
/// If not it will be rendered in bold.
fn render_byte(buf: &mut Buffer, x: u16, y: u16, byte: u8) {
    let style = if byte == 0 {
        Style::default()
    } else {
        *helpers::BOLD
    };
    let string = byte.display();
    buf.set_string(x, y, string, style)
}

impl Deref for MachineState {
    type Target = AnyMachine;
    fn deref(&self) -> &Self::Target {
        &self.machine
    }
}

impl DerefMut for MachineState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.machine
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emulator_2a_lib::{compiler::Translator, machine::DASR, parser::AsmParser};

    /// A program that does nothing but spin, so that the only thing moving the
    /// UIO pins is the square wave generator.
    const IDLE: &str = "#! mrasm\nLOOP:\n    JR LOOP\n";

    /// A program that ramps the DAC on ORG1 up, one step per iteration.
    const RAMP: &str = "#! mrasm\n    CLR R0\nLOOP:\n    ST (0xF0), R0\n    INC R0\n    JR LOOP\n";

    fn idle_machine() -> MachineState {
        machine_running(IDLE, "<idle>")
    }

    fn machine_running(program: &str, name: &str) -> MachineState {
        let bytecode = Translator::compile(&AsmParser::parse(program).expect("failed to parse"));
        MachineState::new_with_program(&InitialMachineConfiguration::default(), name, bytecode)
    }

    /// Clock `cycles` times, sampling a UIO pin before every edge.
    ///
    /// The pins default to inputs, so what the generator drives shows up
    /// directly in the board's status register.
    fn sample(machine: &mut MachineState, pin: DASR, cycles: usize) -> String {
        let mut levels = String::new();
        for _ in 0..cycles {
            machine.trigger_key_clock();
            levels.push(if machine.bus().board().dasr().contains(pin) {
                '1'
            } else {
                '0'
            });
        }
        levels
    }

    #[test]
    fn the_scope_samples_the_level_before_every_sampled_edge() {
        let mut machine = machine_running(RAMP, "<ramp>");
        // As many samples per second as cycles: one sample per edge.
        machine.set_clock_frequency(SAMPLE_RATE);
        machine.show(Part::Scope);
        let ao1 = |machine: &MachineState| Probe::AO1.read(machine.bus()) as f64;
        let mut expected = Vec::new();
        for _ in 0..64 {
            expected.push(ao1(&machine));
            machine.trigger_key_clock();
        }
        // Half the rate from here on: one sample every other edge.
        machine.set_clock_frequency(2.0 * SAMPLE_RATE);
        for cycle in 0..8 {
            if cycle % 2 == 0 {
                expected.push(ao1(&machine));
            }
            machine.trigger_key_clock();
        }
        let recording = &machine.scope.as_ref().unwrap().recording;
        assert_eq!(recording.tail(0, usize::MAX), expected);
        assert!(
            expected.iter().any(|&volts| volts > 0.0),
            "the ramp never reached the DAC"
        );
    }

    #[test]
    fn an_assembly_step_counts_every_clock_edge_of_the_instruction() {
        let mut machine = idle_machine();
        machine.set_uio_square(1, 4);
        // One sample per clock edge.
        machine.set_clock_frequency(SAMPLE_RATE);
        machine.show(Part::Scope);
        machine.toggle_step_mode();
        assert_eq!(machine.step_mode(), StepMode::Assembly);

        let mut edges = 0;
        // The first press only finishes the reset.
        edges += machine.trigger_key_clock();
        for _ in 0..4 {
            let step = machine.trigger_key_clock();
            // Every `JR` takes five clock edges, not one.
            assert_eq!(step, 5);
            edges += step;
        }
        assert_eq!(machine.cycle, edges);
        assert_eq!(machine.uio_square_cycle, edges);
        let recording = &machine.scope.as_ref().unwrap().recording;
        assert_eq!(recording.len(), edges);
        assert!(machine.stepping);
    }

    #[test]
    fn a_square_wave_toggles_the_pin_every_half_period() {
        let mut machine = idle_machine();
        machine.set_uio_square(1, 4);
        // Starts low, so a program sees a rising edge first.
        assert_eq!(
            sample(&mut machine, DASR::UIO_1, 24),
            "000011110000111100001111"
        );
    }

    #[test]
    fn the_half_period_sets_the_width_of_each_phase() {
        let mut machine = idle_machine();
        machine.set_uio_square(1, 2);
        assert_eq!(sample(&mut machine, DASR::UIO_1, 12), "001100110011");
    }

    #[test]
    fn a_half_period_of_zero_stops_the_wave() {
        let mut machine = idle_machine();
        machine.set_uio_square(1, 4);
        assert_eq!(sample(&mut machine, DASR::UIO_1, 8), "00001111");
        machine.set_uio_square(1, 0);
        // The pin keeps whatever level it had and stops moving.
        assert_eq!(sample(&mut machine, DASR::UIO_1, 8), "11111111");
    }

    #[test]
    fn setting_the_pin_by_hand_cancels_a_running_wave() {
        let mut machine = idle_machine();
        machine.set_uio_square(1, 4);
        assert_eq!(sample(&mut machine, DASR::UIO_1, 8), "00001111");
        // This is what the `set UIO1` / `unset UIO1` commands do: the manual
        // level has to win, or the next clock edge would overwrite it.
        machine.clear_uio_square(1);
        machine.set_universal_input_output1(false);
        assert_eq!(sample(&mut machine, DASR::UIO_1, 8), "00000000");
    }

    #[test]
    fn each_pin_carries_its_own_wave() {
        let mut machine = idle_machine();
        machine.set_uio_square(1, 2);
        machine.set_uio_square(2, 4);
        // UIO3 is left alone entirely.
        let mut levels = (String::new(), String::new(), String::new());
        for _ in 0..8 {
            machine.trigger_key_clock();
            let dasr = *machine.bus().board().dasr();
            levels
                .0
                .push(if dasr.contains(DASR::UIO_1) { '1' } else { '0' });
            levels
                .1
                .push(if dasr.contains(DASR::UIO_2) { '1' } else { '0' });
            levels
                .2
                .push(if dasr.contains(DASR::UIO_3) { '1' } else { '0' });
        }
        assert_eq!(levels.0, "00110011");
        assert_eq!(levels.1, "00001111");
        assert_eq!(levels.2, "00000000");
    }

    #[test]
    fn the_clock_frequency_scales_a_wave_given_as_a_frequency() {
        let mut machine = idle_machine();
        assert_eq!(
            machine.clock_frequency(),
            emulator_2a_lib::machine::DEFAULT_CLOCK_FREQUENCY
        );
        let amount = crate::tui::input::WaveAmount::Frequency(1_000.0);
        // 3686400 / (2 * 1000)
        assert_eq!(amount.half_period(machine.clock_frequency()), 1843);
        // Doubling the clock doubles the cycle count for the same wave.
        machine.set_clock_frequency(7_372_800.0);
        assert_eq!(amount.half_period(machine.clock_frequency()), 3686);
        // A cycle count is not affected by the clock at all.
        let amount = crate::tui::input::WaveAmount::Cycles(250);
        assert_eq!(amount.half_period(machine.clock_frequency()), 250);
    }
}
