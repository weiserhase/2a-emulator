//! Everything related to drawing the [`RegisterBlockWidget`].
use tui::{buffer::Buffer, layout::Rect, style::Style, widgets::Widget};

use crate::{helpers, tui::display::Display};

/// One line of the register block.
pub enum RegisterLine {
    /// A register: its name, its content and whether the user cannot
    /// influence it directly, which dims it.
    Byte {
        name: String,
        content: u8,
        dimmed: bool,
    },
    /// Anything else, e.g. the flags of the 2i.
    Text(String),
}

impl RegisterLine {
    pub fn byte(name: String, content: u8, dimmed: bool) -> Self {
        RegisterLine::Byte {
            name,
            content,
            dimmed,
        }
    }

    pub fn text(text: String) -> Self {
        RegisterLine::Text(text)
    }
}

/// A widget for displaying the RegisterBlock.
pub struct RegisterBlockWidget(pub Vec<RegisterLine>);

impl Widget for RegisterBlockWidget {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.height == 0 {
            return;
        }
        buf.set_string(area.left(), area.top(), "Registers:", *helpers::DIMMED);
        for (index, line) in self.0.iter().enumerate() {
            let y = area.top() + 1 + index as u16;
            if y >= area.bottom() {
                break;
            }
            match line {
                RegisterLine::Byte {
                    name,
                    content,
                    dimmed,
                } => {
                    // Dimm the register if the user cannot influence it's value and
                    // make it bold if the former does not apply and the content is not zero.
                    let style = if *dimmed {
                        *helpers::DIMMED
                    } else if *content == 0 {
                        Style::default()
                    } else {
                        *helpers::BOLD
                    };
                    buf.set_string(area.left(), y, name, style);
                    buf.set_string(area.left() + 3, y, content.display(), style);
                }
                RegisterLine::Text(text) => {
                    buf.set_stringn(area.left(), y, text, area.width as usize, *helpers::DIMMED);
                }
            }
        }
    }
}
