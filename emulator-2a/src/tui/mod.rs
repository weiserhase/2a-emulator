//! Everything necessary to run the Terminal User Interface.
use crossterm::{
    event::{
        DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyModifiers as Mod,
        MouseButton, MouseEvent,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use emulator_2a_lib::{
    compiler::{ByteCode, Translator},
    machine::{mr2i::Mr2iProgram, Architecture, State, StepMode},
};
use log::{trace, warn};
use scopeguard::defer;
use tui::{backend::CrosstermBackend, Terminal};

use std::{
    io::{Stdout, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

mod board_info_sidebar;
pub mod display;
pub mod events;
pub mod input;
pub mod interface;
mod notification;
mod program_help_sidebar;
pub mod show_widgets;
mod supervisor_wrapper;

use crate::{
    args::InteractiveArgs,
    error::Error,
    helpers::{self, dur_sub},
};
pub use board_info_sidebar::BoardInfoSidebarWidget;
use events::Events;
use input::{Command, InputRegister, InputState, ScopeSetting};
use interface::Interface;
pub use notification::{NotificationState, NotificationWidget};
pub use program_help_sidebar::{KeybindingHelpState, ProgramDisplayState, ProgramHelpSidebar};
pub use supervisor_wrapper::{MachineState, MachineWidget, Part};

pub type Backend = CrosstermBackend<Stdout>;
type AbortEmulation = bool;

const FRAMES_PER_SECOND: u64 = 24;
const DURATION_BETWEEN_FRAMES: Duration = Duration::from_micros(1_000_000 / FRAMES_PER_SECOND);

/// A program as it was read when it was loaded.
enum LoadedProgram {
    /// An assembled program for the Minirechner 2a.
    Mr2a(ByteCode),
    /// A microprogram for the Minirechner 2i.
    Mr2i(Mr2iProgram),
}

/// The Terminal User Interface (TUI)
pub struct Tui {
    /// State for the [`MachineWidget`].
    /// It contains the [`Machine`](emulator_2a_lib::machine::Machine)
    /// which contains the [`RawMachine`](emulator_2a_lib::machine::RawMachine).
    machine: MachineState,
    /// Event iterator.
    events: Events,
    /// State for the input field at the bottom of the TUI.
    /// This is needed to draw the [`InputWidget`](crate::tui::input::InputWidget).
    input_field: InputState,
    /// State for the
    /// [`KeybindingHelpWidget`](program_help_sidebar::KeybindingHelpWidget).
    keybinding_state: KeybindingHelpState,
    /// State for the
    /// [`ProgramDisplayWidget`](program_help_sidebar::KeybindingHelpWidget).
    program_display_state: ProgramDisplayState,
    /// Measured frequency derived in the main loop
    measured_freq: f32,
    /// State for the notification area.
    notification_state: NotificationState,
    /// The program the machine runs, as it was read when it was loaded.
    program: Option<LoadedProgram>,
    /// Reject programs with assembler warnings (`--strict`).
    strict: bool,
    /// How many of the machine's supervision warnings were already shown.
    shown_supervision_warnings: usize,
}

impl Tui {
    /// Creates a new Tui and shows it.
    pub fn new(args: &InteractiveArgs) -> Result<Self, Error> {
        let strict = args.init.strict;
        let mut notification_state = NotificationState::empty();
        let (mut machine, program_display_state, program) = match args.program.as_ref() {
            Some(path) if Architecture::of_file(path) == Architecture::Mr2i => {
                let program = helpers::read_mr2i_file(path)?;
                let display = ProgramDisplayState::from_microprogram(&program);
                (
                    MachineState::new_with_microprogram(&args.init, path, program.clone()),
                    display,
                    Some(LoadedProgram::Mr2i(program)),
                )
            }
            Some(path) => {
                let bytecode = compile_program(path, strict)?;
                notification_state.current = assembler_warnings_notification(&bytecode);
                (
                    MachineState::new_with_program(&args.init, path, bytecode.clone()),
                    ProgramDisplayState::from_bytecode(&bytecode),
                    Some(LoadedProgram::Mr2a(bytecode)),
                )
            }
            None => (
                MachineState::new(&args.init),
                ProgramDisplayState::empty(),
                None,
            ),
        };
        machine.set_clock_frequency(args.clock);
        let events = Events::new();
        let input_field = InputState::new();
        let keybinding_state = KeybindingHelpState::init();
        let measured_freq = 0.0;
        Ok(Tui {
            machine,
            events,
            input_field,
            keybinding_state,
            program_display_state,
            measured_freq,
            notification_state,
            program,
            strict,
            shown_supervision_warnings: 0,
        })
    }
    /// Create a new TUI from the given command line arguments
    /// and start it immidiately.
    pub fn run_with_args(args: &InteractiveArgs) -> Result<(), Error> {
        let mut tui = Tui::new(args)?;
        if args.scope {
            tui.machine.show(Part::Scope);
        }
        tui.run()
    }
    /// Run the main loop.
    pub fn run(mut self) -> Result<(), Error> {
        // This tries to clean everything even if the program panics.
        defer! {
            disable_raw_mode().map_err(Error::crossterm_exit).ok();
            let mut stdout = ::std::io::stdout();
            execute!(stdout, LeaveAlternateScreen).ok();
        }
        // Initialize backend.
        let mut stdout = ::std::io::stdout();
        execute!(stdout, EnterAlternateScreen).map_err(Error::crossterm_init)?;
        enable_raw_mode().map_err(Error::crossterm_init)?;
        let crossterm_backend: Backend = CrosstermBackend::new(stdout);
        let mut backend = Terminal::new(crossterm_backend).map_err(Error::tui_init)?;
        // Clear the terminal and hide the cursor
        backend.clear()?;
        backend.hide_cursor()?;
        // Prepare for main loop
        let mut last_draw;
        // Loop until exit is requested
        loop {
            let mut executed_cycles = 0;
            last_draw = Instant::now();
            // Update interface state
            self.maintain();
            // Handle one event and exit if necessary
            if self.handle_event() {
                trace!("Quitting application");
                // Quit
                break;
            }
            // Next draw of the machine
            backend.draw(|mut f| {
                let area = f.size();
                f.render_stateful_widget(Interface, area, &mut self);
            })?;
            // Wait or calculate, depending on auto_run_mode
            if self.machine.auto_run_mode {
                // Do some calculations between frames
                while last_draw.elapsed() < DURATION_BETWEEN_FRAMES
                    && executed_cycles < (self.machine.clock_frequency() as u64) / FRAMES_PER_SECOND
                {
                    // Let the machine do some work
                    // At least one, so a halted machine cannot stall the loop.
                    executed_cycles += self.machine.trigger_key_clock().max(1) as u64;
                }
                thread::sleep(dur_sub(DURATION_BETWEEN_FRAMES, last_draw.elapsed()));
            } else if last_draw.elapsed() < DURATION_BETWEEN_FRAMES {
                thread::sleep(DURATION_BETWEEN_FRAMES - last_draw.elapsed());
            }
            self.measured_freq =
                1e6 * executed_cycles as f32 / last_draw.elapsed().as_micros() as f32;
        }
        backend.clear()?;
        backend.show_cursor()?;
        Ok(())
    }
    /// Get a reference to the underlying machine.
    pub const fn machine(&self) -> &MachineState {
        &self.machine
    }
    /// Handle one single event in the queue.
    /// Returns whether to abort emulation or not.
    fn handle_event(&mut self) -> AbortEmulation {
        if let Some(event) = self.events.next_key() {
            // If some notification exist, clear that
            if !self.notification_state.is_empty() {
                self.notification_state.clear();
                return false;
            }
            use KeyCode::*;
            trace!("{:?}", event);
            if event.modifiers == Mod::CONTROL {
                match event.code {
                    // Deliberately inert. The terminal is in raw mode, so this
                    // arrives as an ordinary key event rather than as SIGINT,
                    // and a mistyped Ctrl+C used to throw away a session that
                    // was halfway through an experiment. Leaving is an explicit
                    // `quit`, which is also the only way out documented in the
                    // command help.
                    Char('c') => {
                        self.notification_state.current =
                            Some("Press CTRL+D or type `quit` to leave the emulator.".to_string());
                        false
                    }
                    // The conventional end-of-input key, and the only one that
                    // leaves now that Ctrl+C does not.
                    Char('d') => true,
                    Char('a') => {
                        self.machine.toggle_auto_run_mode();
                        false
                    }
                    Char('w') => {
                        self.machine.toggle_step_mode();
                        false
                    }
                    Char('e') => {
                        self.machine.trigger_key_interrupt();
                        self.keybinding_state.int_pressed();
                        false
                    }
                    Char('r') => {
                        self.machine.cpu_reset();
                        self.keybinding_state.reset_pressed();
                        false
                    }
                    Char('l') => {
                        self.machine.trigger_key_continue();
                        self.keybinding_state.continue_pressed();
                        false
                    }
                    _ => {
                        warn!("TUI cannot handle event {:?}", event);
                        false
                    }
                }
            } else {
                match event.code {
                    Enter => {
                        if self.input_field.is_empty() {
                            self.machine.trigger_key_clock();
                            self.keybinding_state.clk_pressed();
                            false
                        } else {
                            self.handle_input()
                        }
                    }
                    Home | End | Tab | BackTab | Backspace | Left | Right | Up | Down | Delete
                    | Char(_) => {
                        self.input_field.handle(event);
                        false
                    }
                    _ => {
                        warn!("TUI cannot handle event {:?}", event);
                        false
                    }
                }
            }
        } else {
            false
        }
    }
    /// Handle the input field after an 'Enter'.
    fn handle_input(&mut self) -> AbortEmulation {
        self.input_field.handle(KeyEvent {
            code: KeyCode::Enter,
            modifiers: Mod::empty(),
        });
        let last_cmd = self.input_field.last_cmd();
        if let Some(cmd) = last_cmd {
            trace!("Command entered: {:?}", cmd);
            match cmd {
                Command::LoadProgram(path) => {
                    let path = path.to_owned();
                    match self.load_program(path) {
                        Ok(()) => {}
                        Err(e) => self.warn_about_failed_load(e),
                    }
                }
                Command::Flash(port) => {
                    let port = port.map(str::to_owned);
                    self.notification_state.current = Some(self.flash(port.as_deref()));
                }
                Command::SetInputReg(InputRegister::Fc, val) => self.machine.set_input_fc(val),
                Command::SetInputReg(InputRegister::Fd, val) => self.machine.set_input_fd(val),
                Command::SetInputReg(InputRegister::Fe, val) => self.machine.set_input_fe(val),
                Command::SetInputReg(InputRegister::Ff, val) => self.machine.set_input_ff(val),
                Command::SetIrg(val) => self.machine.set_digital_input1(val),
                Command::SetTemp(val) => self.machine.set_temp(val),
                Command::SetI1(val) => self.machine.set_analog_input1(val),
                Command::SetI2(val) => self.machine.set_analog_input2(val),
                Command::SetJ1(val) => self.machine.set_jumper1(val),
                Command::SetJ2(val) => self.machine.set_jumper2(val),
                Command::SetUio1(val) => {
                    self.machine.clear_uio_square(1);
                    self.machine.set_universal_input_output1(val)
                }
                Command::SetUio2(val) => {
                    self.machine.clear_uio_square(2);
                    self.machine.set_universal_input_output2(val)
                }
                Command::SetUio3(val) => {
                    self.machine.clear_uio_square(3);
                    self.machine.set_universal_input_output3(val)
                }
                Command::SquareUio(pin, amount) => {
                    let half_period = amount.half_period(self.machine.clock_frequency());
                    self.machine.set_uio_square(pin, half_period)
                }
                Command::SetClock(hertz) => self.machine.set_clock_frequency(hertz),
                Command::Show(part) => self.machine.show(part),
                Command::Next(cycles) => {
                    for _ in 0..cycles {
                        self.machine.trigger_key_clock();
                    }
                }
                Command::ScopeSetting(setting) => {
                    match setting {
                        ScopeSetting::Auto => self.machine.scope().set_auto(None),
                        ScopeSetting::PerDiv(seconds) => self.machine.scope().set_per_div(seconds),
                        ScopeSetting::Trigger(on) => self.machine.scope().set_trigger(on),
                        ScopeSetting::TriggerOn(probe) => {
                            self.machine.scope().set_trigger_probe(probe)
                        }
                        ScopeSetting::Probes(probes) => self.machine.set_scope_probes(probes),
                    }
                    self.machine.show(Part::Scope);
                }
                Command::Quit => return true,
            }
        } else {
            warn!("Invalid input: {:?}", self.input_field.last());
            self.notification_state.current = self
                .input_field
                .last()
                .map(|text| format!("Invalid input:\n> {}", text));
        }
        false
    }
    fn maintain(&mut self) {
        self.notify_about_supervision_warnings();
        // Update keybinding state to reflect machine state
        let architecture = self.machine.architecture();
        self.keybinding_state.set_architecture(architecture);
        // The 2i has neither STOP nor an interrupt controller: its keys
        // always reach the CPU.
        let continue_possible =
            architecture == Architecture::Mr2i || self.machine.state() == State::Stopped;
        self.keybinding_state
            .set_continue_possible(continue_possible);
        let edge_int_possible =
            architecture == Architecture::Mr2i || self.machine.bus().is_key_edge_int_enabled();
        self.keybinding_state
            .set_edge_int_possible(edge_int_possible);
        let asm_step_on = self.machine.step_mode() == StepMode::Assembly;
        self.keybinding_state.set_asm_step_on(asm_step_on);
        let autorun_on = self.machine.auto_run_mode;
        self.keybinding_state.set_autorun_on(autorun_on);
    }
    /// Load the program at `path`: a `.2i` file is a microprogram for the
    /// Minirechner 2i, anything else assembly for the 2a. The board switches
    /// to the design the program needs.
    pub fn load_program<P: Into<PathBuf>>(&mut self, path: P) -> Result<(), Error> {
        let path = path.into();
        if Architecture::of_file(&path) == Architecture::Mr2i {
            let program = helpers::read_mr2i_file(&path)?;
            self.program_display_state = ProgramDisplayState::from_microprogram(&program);
            self.machine.load_microprogram(path, program.clone());
            self.program = Some(LoadedProgram::Mr2i(program));
            return Ok(());
        }
        let bytecode = compile_program(&path, self.strict)?;
        self.notification_state.current = assembler_warnings_notification(&bytecode);
        // Update the program display state
        self.program_display_state = ProgramDisplayState::from_bytecode(&bytecode);
        // Load the program into the machine
        self.machine.load_program(path, bytecode.clone());
        self.program = Some(LoadedProgram::Mr2a(bytecode));
        Ok(())
    }
    /// Write the loaded program onto a real Minirechner and start it there.
    ///
    /// Sends the program as it was assembled when it was loaded, so the board
    /// runs what the emulator runs even if the file changed since. Blocks
    /// until the board is done. Returns what to tell the user.
    #[cfg(feature = "minirechner")]
    fn flash(&self, port: Option<&str>) -> String {
        use crate::minirechner::{open_board, Upload};

        let (upload, what) = match &self.program {
            Some(LoadedProgram::Mr2a(program)) => (
                Upload {
                    program: Some(program),
                    run: true,
                    ..Upload::default()
                },
                format!("{} program bytes", program.bytes().count()),
            ),
            Some(LoadedProgram::Mr2i(program)) => (
                Upload {
                    mr2i: Some(program),
                    run: true,
                    ..Upload::default()
                },
                format!("{} microprogram words", program.defined_words().count()),
            ),
            None => return "Nothing to flash:\n\nLoad a program first.".to_string(),
        };
        let flashed = open_board(port).and_then(|(mut board, port)| {
            upload.perform(&mut board)?;
            Ok(format!(
                "Flashed {} onto the board:\n\n{}\non {}\n\nThe CPU was started.",
                what,
                board.info(),
                port
            ))
        });
        flashed.unwrap_or_else(|error| {
            warn!("Failed to flash program: {}", error);
            format!("Failed to flash the program:\n\n{}", error)
        })
    }
    #[cfg(not(feature = "minirechner"))]
    fn flash(&self, _port: Option<&str>) -> String {
        "This emulator was built without support for the real Minirechner.".to_string()
    }
    /// Show the supervision warnings the machine raised since the last call.
    ///
    /// A reset or a newly loaded program clears the machine's warnings, which
    /// starts the count over.
    fn notify_about_supervision_warnings(&mut self) {
        let warnings = self.machine.supervision_warnings();
        if warnings.len() < self.shown_supervision_warnings {
            self.shown_supervision_warnings = 0;
        }
        let new = &warnings[self.shown_supervision_warnings..];
        if new.is_empty() {
            return;
        }
        let mut text = String::from("Warning! The real Minirechner would not stop here:\n");
        for warning in new {
            text.push_str(&format!("\n{}\n", warning));
        }
        self.shown_supervision_warnings = warnings.len();
        // Keep a notification that is still open, like the load warnings.
        self.notification_state.current = Some(match self.notification_state.current.take() {
            Some(open) => format!("{}\n{}", open, text),
            None => text,
        });
    }
    fn warn_about_failed_load(&mut self, error: Error) {
        warn!("Failed to run program: {}", error);
        let warning = format!("Failed to load program:\n\n{}", error);
        self.notification_state.current = Some(warning);
    }
}

/// Read and compile the program at `path`, rejecting warnings if `strict`.
fn compile_program(path: &Path, strict: bool) -> Result<ByteCode, Error> {
    let bytecode = Translator::compile(&helpers::read_asm_file(path)?);
    if strict && !bytecode.warnings.is_empty() {
        let warnings = bytecode.warnings.iter().map(ToString::to_string).collect();
        return Err(Error::StrictWarnings(warnings));
    }
    Ok(bytecode)
}

/// A notification listing the assembler warnings of `bytecode`, if any.
fn assembler_warnings_notification(bytecode: &ByteCode) -> Option<String> {
    if bytecode.warnings.is_empty() {
        return None;
    }
    let mut text = String::from("Warning! The program was loaded, but:\n");
    for warning in &bytecode.warnings {
        text.push_str(&format!("\n{}\n", warning));
    }
    Some(text)
}
