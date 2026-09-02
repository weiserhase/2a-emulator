//! Everything needed for the right side of the TUI.
use emulator_2a_lib::machine::RegisterNumber;
use tui::{
    buffer::Buffer,
    layout::Rect,
    style::Style,
    widgets::{StatefulWidget, Widget},
};
use unicode_width::UnicodeWidthStr;

use std::ops::Deref;

mod command_help;
mod keybinding_help;
mod program_display;
mod program_info;

use crate::{helpers, tui::Tui};
pub use command_help::CommandHelpWidget;
pub use keybinding_help::{KeybindingHelpState, KeybindingHelpWidget};
pub use program_display::{ProgramDisplayState, ProgramDisplayWidget};
pub use program_info::ProgramInfoWidget;

pub const HEADER_HEIGHT: u16 = 1;

/// Widget for displaying additional usage information.
///
/// # Example
///
/// ```text
/// ━╸Info╺━━━━━━━━━━━━━━━━━━━━━━━━━━━━
/// Program:     11-simple-addition.asm
/// Frequency:                  7.41MHz
/// Measured Frequency:          0.00Hz
/// State:                      Running
/// ━╸Program╺━━━━━━━━━━━━━━━━━━━━━━━━━
/// >    CLR R0
///      CLR R1
///  LOOP:
///      LD R0, (0xFC)
///      LD R1, (0xFD)
///      ADD R0, R1
///      ST (0xFF), R0
///      JR LOOP
///
/// ━╸Keybindings╺━━━━━━━━━━━━━━━━━━━━━
/// Clock                         Enter
/// Toggle autorun               CTRL+A
/// Toggle asm step              CTRL+W
/// Reset                        CTRL+R
/// Edge interrupt               CTRL+E
/// Continue                     CTRL+L
/// Quit                         CTRL+D
/// ━╸Commands╺━━━━━━━━━━━━━━━━━━━━━━━━
/// load PATH          Load asm program
/// set …             Change a settings
/// unset …        Unset a bool setting
/// show …       Select part to display
/// quit               Exit the program
/// ───────────────────────────────────
/// ```
pub struct ProgramHelpSidebar;

impl StatefulWidget for ProgramHelpSidebar {
    /// Input registers FC, FD, FE, FF.
    type State = Tui;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        if area.height == 0 {
            return;
        }
        // Render the bottom line
        buf.set_string(
            area.left(),
            area.bottom() - 1,
            "─".repeat(area.width as usize),
            *helpers::DIMMED,
        );
        // Hand out the remaining lines, fixed size widgets first. A terminal
        // that is too short to show everything - the command help grows by
        // six lines while a `set` is being typed - thus only clips the
        // command help and the program display, both of which shrink
        // gracefully, instead of dropping lines of the info widget.
        let current_input: String = state.input_field.current().iter().collect();
        let mut left = area.height - 1;
        let info_height = ProgramInfoWidget::calculate_height().min(left);
        left -= info_height;
        let keybinding_help_height = KeybindingHelpWidget::calculate_height().min(left);
        left -= keybinding_help_height;
        let command_help_height = CommandHelpWidget::calculate_height(&current_input).min(left);
        left -= command_help_height;
        // Whatever is left over goes to the program display
        let program_display_height = left;

        // Render the widgets from the top down
        let mut y = area.y;
        let info_area = Rect {
            y,
            height: info_height,
            ..area
        };
        ProgramInfoWidget::from(state).render(info_area, buf);
        y += info_height;
        let program_display_area = Rect {
            y,
            height: program_display_height,
            ..area
        };
        ProgramDisplayWidget(*state.machine().registers().get(RegisterNumber::R3)).render(
            program_display_area,
            buf,
            &mut state.program_display_state,
        );
        y += program_display_height;
        let keybinding_help_area = Rect {
            y,
            height: keybinding_help_height,
            ..area
        };
        KeybindingHelpWidget.render(keybinding_help_area, buf, &mut state.keybinding_state);
        y += keybinding_help_height;
        let command_help_area = Rect {
            y,
            height: command_help_height,
            ..area
        };
        CommandHelpWidget(&current_input).render(command_help_area, buf);
    }
}

/// A widget for displaying a two-part string.
///
/// The parts are seperated by whitespaces to maximize the
/// distance between the two and fill the available area.
///
/// Both parts can be styled differently.
struct SpacedStr<'l, 'r> {
    left: &'l str,
    right: &'r str,
    left_style: Style,
    right_style: Style,
}

impl<'l, 'r> SpacedStr<'l, 'r> {
    /// Create a spaced string from two strings.
    pub fn from(left: &'l str, right: &'r str) -> Self {
        SpacedStr {
            left,
            right,
            left_style: Style::default(),
            right_style: Style::default(),
        }
    }
    /// Set the left style.
    pub fn left_style<S: Deref<Target = Style>>(mut self, style: &S) -> Self {
        self.left_style = **style;
        self
    }
    /// Set the right style.
    pub fn right_style<S: Deref<Target = Style>>(mut self, style: &S) -> Self {
        self.right_style = **style;
        self
    }
}

impl Widget for SpacedStr<'_, '_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let total_width = area.width as usize;
        let left_len = self.left.len() as u16;
        let right_len = self.right.len() as u16;
        // Always display as much of the left part as possible.
        buf.set_stringn(
            area.left(),
            area.top(),
            self.left,
            total_width,
            self.left_style,
        );
        // Display the right part, if possible
        let left_end = area.left() + left_len;
        if right_len > 0 {
            let right_start = area.right().saturating_sub(right_len).max(left_end + 1);
            let space_left = area.right().saturating_sub(right_start);
            buf.set_stringn(
                right_start,
                area.top(),
                self.right,
                space_left as usize,
                self.right_style,
            );
        }
    }
}

/// Move `area` down to the next line, shrinking it accordingly.
///
/// Returns `false` if the area has no line left, in which case `area` is
/// left untouched. Widgets use this to stop drawing instead of running past
/// the area they were given.
fn advance_line(area: &mut Rect) -> bool {
    if area.height <= 1 {
        return false;
    }
    area.y += 1;
    area.height -= 1;
    true
}

/// Create a header.
///
/// # Example
///
/// ```
/// let header = make_header("Main", 10);
/// assert_eq!(header, String::from("━╸Main╺━━━"));
/// ```
fn make_header(title: &str, width: u16) -> String {
    let mut ret = String::from("━╸");
    ret += title;
    ret += "╺";
    ret += &"━".repeat((width as usize).saturating_sub(ret.width()));
    ret
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tui::{buffer::Buffer, layout::Rect, widgets::StatefulWidget};

    use super::{ProgramDisplayState, ProgramHelpSidebar};
    use crate::{
        args::InteractiveArgs,
        tui::{
            interface::{MINIMUM_ALLOWED_HEIGHT, MINIMUM_ALLOWED_WIDTH, RIGHT_SIDEBAR_WIDTH},
            Tui,
        },
    };

    /// Every prefix that makes the command help widget change its height.
    const INPUTS: &[&str] = &[
        "", "load ", "set ", "unset ", "square ", "record ", "show ", "next ",
    ];

    /// A [`Tui`] displaying a program long enough to fill any sidebar.
    fn tui_with_long_program(input: &str) -> Tui {
        let args = InteractiveArgs {
            program: None,
            clock: 7_372_800.0,
            init: Default::default(),
        };
        let mut tui = Tui::new(&args).expect("creating the tui failed");
        tui.program_display_state = ProgramDisplayState {
            lines: (0..100)
                .map(|idx| (idx..idx + 1, format!("line {}", idx)))
                .collect(),
            current_top_line_idx: 0,
        };
        for c in input.chars() {
            tui.input_field.handle(KeyEvent {
                modifiers: KeyModifiers::empty(),
                code: KeyCode::Char(c),
            });
        }
        tui
    }

    /// The sidebar must stay inside the area it was given, no matter how
    /// tall the terminal is or how much the command help wants to show.
    #[test]
    fn sidebar_stays_inside_its_area() {
        for height in 0..=MINIMUM_ALLOWED_HEIGHT + 4 {
            for input in INPUTS {
                let mut tui = tui_with_long_program(input);
                let terminal = Rect::new(0, 0, MINIMUM_ALLOWED_WIDTH, height);
                let mut buf = Buffer::empty(terminal);
                let area = Rect {
                    x: terminal.right() - RIGHT_SIDEBAR_WIDTH,
                    width: RIGHT_SIDEBAR_WIDTH,
                    ..terminal
                };
                ProgramHelpSidebar.render(area, &mut buf, &mut tui);
            }
        }
    }
}
