//! A printer-neutral layout model and its two renderers (ESC/POS and text).

use crate::escpos;
use crate::template::MonoImage;
use crate::text::{columns, key_value, pad, wrap, Align};

/// Paper width of a thermal receipt printer.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum PaperWidth {
    /// 58 mm paper: 32 characters in font A.
    Mm58,
    /// 80 mm paper: 48 characters in font A.
    #[default]
    Mm80,
}

impl PaperWidth {
    /// Returns the number of font A characters on one line.
    pub fn chars(self) -> usize {
        match self {
            PaperWidth::Mm58 => 32,
            PaperWidth::Mm80 => 48,
        }
    }

    /// The printable width in dots at 203 dpi.
    pub fn dots(self) -> u32 {
        match self {
            PaperWidth::Mm58 => 384,
            PaperWidth::Mm80 => 576,
        }
    }

    pub(crate) fn qr_module_size(self) -> u8 {
        match self {
            PaperWidth::Mm58 => 5,
            PaperWidth::Mm80 => 6,
        }
    }
}

/// Character size of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Size {
    #[default]
    Normal,
    /// Double height, normal width. The line width does not change.
    Tall,
    /// Double height and double width. The line holds half the characters.
    Double,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Style {
    pub bold: bool,
    pub size: Size,
}

impl Style {
    pub const NORMAL: Style = Style {
        bold: false,
        size: Size::Normal,
    };
    pub const BOLD: Style = Style {
        bold: true,
        size: Size::Normal,
    };
    pub const TALL_BOLD: Style = Style {
        bold: true,
        size: Size::Tall,
    };
    pub const DOUBLE_BOLD: Style = Style {
        bold: true,
        size: Size::Double,
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Block {
    /// One printed line. The text is ASCII and fits the line width of its size.
    Line(String, Style),
    /// A QR code with ASCII data and a caption.
    Qr(String),
    /// A raster image (the logo), already at the printer dot width. Printed centered.
    Raster(MonoImage),
    /// A CODE128 barcode with printable ASCII data. Printed centered.
    Barcode(String),
}

/// Printer options of one ESC/POS document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EscOptions {
    /// ESC 3 n line spacing in dots. `None` = the printer default.
    pub line_spacing: Option<u8>,
    /// Lines to feed before the cut.
    pub feed_lines: u8,
    pub cut: bool,
}

impl Default for EscOptions {
    fn default() -> Self {
        EscOptions {
            line_spacing: None,
            feed_lines: 4,
            cut: true,
        }
    }
}

/// Collects blocks for one printed document.
pub(crate) struct Layout {
    width: usize,
    /// Space characters at the left of each line.
    margin: usize,
    pub blocks: Vec<Block>,
}

impl Layout {
    pub fn new(width: PaperWidth) -> Self {
        Layout {
            width: width.chars(),
            margin: 0,
            blocks: Vec::new(),
        }
    }

    /// A layout with `chars` characters per line. `margin` of them are spaces at the left.
    pub fn with_chars(chars: usize, margin: usize) -> Self {
        let chars = chars.max(8);
        let margin = margin.min(chars / 4);
        Layout {
            width: chars - margin,
            margin,
            blocks: Vec::new(),
        }
    }

    pub fn width_for(&self, style: Style) -> usize {
        match style.size {
            Size::Double => (self.width / 2).max(1),
            _ => self.width,
        }
    }

    pub fn push(&mut self, line: String, style: Style) {
        let line = if self.margin == 0 || line.is_empty() {
            line
        } else {
            // A double-size space is two characters wide.
            let n = if style.size == Size::Double {
                self.margin.div_ceil(2)
            } else {
                self.margin
            };
            format!("{}{line}", " ".repeat(n))
        };
        self.blocks.push(Block::Line(line, style));
    }

    /// Wraps the text and centers each line.
    pub fn center(&mut self, text: &str, style: Style) {
        let w = self.width_for(style);
        for l in wrap(text, w) {
            self.push(pad(&l, w, Align::Center), style);
        }
    }

    /// Wraps the text at the left edge.
    pub fn left(&mut self, text: &str, style: Style) {
        let w = self.width_for(style);
        for l in wrap(text, w) {
            self.push(l, style);
        }
    }

    /// Adds lines from a pre-wrapped list.
    pub fn lines(&mut self, lines: Vec<String>, style: Style) {
        for l in lines {
            self.push(l, style);
        }
    }

    pub fn kv(&mut self, left: &str, right: &str, style: Style) {
        let w = self.width_for(style);
        let lines = key_value(left, right, w);
        self.lines(lines, style);
    }

    /// Adds a column row. When a cell does not fit, the row changes to a
    /// left text and a right value.
    pub fn row(&mut self, cells: &[(&str, usize, Align)], style: Style) {
        if let Some(line) = columns(cells) {
            self.push(line, style);
            return;
        }
        let n = cells.len();
        if n == 0 {
            return;
        }
        let left: Vec<&str> = cells[..n - 1]
            .iter()
            .map(|c| c.0)
            .filter(|t| !t.is_empty())
            .collect();
        self.kv(&left.join(" "), cells[n - 1].0, style);
    }

    pub fn rule(&mut self, c: char) {
        let line: String = std::iter::repeat_n(c, self.width).collect();
        self.push(line, Style::NORMAL);
    }

    pub fn blank(&mut self) {
        self.push(String::new(), Style::NORMAL);
    }

    pub fn qr(&mut self, data: String) {
        self.blocks.push(Block::Qr(data));
    }

    /// Adds the logo. An image that is not valid prints nothing, but the text
    /// preview shows "[LOGO]" so that the user sees where the logo goes.
    pub fn raster(&mut self, image: MonoImage) {
        self.blocks.push(Block::Raster(image));
    }

    pub fn barcode(&mut self, data: String) {
        self.blocks.push(Block::Barcode(data));
    }
}

/// Renders blocks as plain text. Double-size lines are centered again on the
/// full width so that the preview looks like the print.
pub(crate) fn to_text(blocks: &[Block], width: PaperWidth) -> String {
    to_text_chars(blocks, width.chars())
}

/// Renders blocks as plain text for a line of `w` characters.
pub(crate) fn to_text_chars(blocks: &[Block], w: usize) -> String {
    let mut out = String::new();
    for b in blocks {
        match b {
            Block::Line(text, style) => {
                let line = if style.size == Size::Double {
                    pad(text.trim(), w, Align::Center)
                } else {
                    text.clone()
                };
                out.push_str(line.trim_end());
                out.push('\n');
            }
            Block::Qr(_) => {
                out.push_str(pad("[UPI QR]", w, Align::Center).trim_end());
                out.push('\n');
            }
            Block::Raster(_) => {
                out.push_str(pad("[LOGO]", w, Align::Center).trim_end());
                out.push('\n');
            }
            Block::Barcode(data) => {
                out.push_str(pad(&format!("[BARCODE {data}]"), w, Align::Center).trim_end());
                out.push('\n');
            }
        }
    }
    out
}

/// Renders blocks as ESC/POS bytes: init, content, feed and partial cut.
pub(crate) fn to_escpos(blocks: &[Block], width: PaperWidth) -> Vec<u8> {
    to_escpos_with(blocks, width, EscOptions::default())
}

/// Renders blocks as ESC/POS bytes with printer options.
pub(crate) fn to_escpos_with(blocks: &[Block], width: PaperWidth, opts: EscOptions) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(blocks.len() * (width.chars() + 4) + 64);
    out.extend_from_slice(escpos::INIT);
    if let Some(n) = opts.line_spacing {
        out.extend_from_slice(&escpos::line_spacing(n));
    }
    let mut current = Style::NORMAL;
    for b in blocks {
        match b {
            Block::Line(text, style) => {
                if style.bold != current.bold {
                    out.extend_from_slice(escpos::bold(style.bold));
                }
                if style.size != current.size {
                    out.extend_from_slice(&escpos::size(style.size));
                }
                current = *style;
                // The text is ASCII already. Filter again to make sure that no
                // control byte reaches the printer.
                out.extend(text.bytes().filter(|b| (0x20..0x7F).contains(b)));
                out.push(escpos::LF);
            }
            Block::Qr(data) => {
                if current != Style::NORMAL {
                    out.extend_from_slice(escpos::bold(false));
                    out.extend_from_slice(&escpos::size(Size::Normal));
                    current = Style::NORMAL;
                }
                out.extend_from_slice(escpos::ALIGN_CENTER);
                out.extend(escpos::qr_code(data.as_bytes(), width.qr_module_size()));
                out.extend_from_slice(escpos::ALIGN_LEFT);
            }
            Block::Raster(image) => {
                if image.is_valid() {
                    out.extend_from_slice(escpos::ALIGN_CENTER);
                    out.extend(escpos::raster(image));
                    out.extend_from_slice(escpos::ALIGN_LEFT);
                }
            }
            Block::Barcode(data) => {
                if current != Style::NORMAL {
                    out.extend_from_slice(escpos::bold(false));
                    out.extend_from_slice(&escpos::size(Size::Normal));
                    current = Style::NORMAL;
                }
                out.extend_from_slice(escpos::ALIGN_CENTER);
                out.extend(escpos::code128(data, width.dots()));
                out.extend_from_slice(escpos::ALIGN_LEFT);
            }
        }
    }
    if current != Style::NORMAL {
        out.extend_from_slice(escpos::bold(false));
        out.extend_from_slice(&escpos::size(Size::Normal));
    }
    if opts.feed_lines > 0 {
        out.extend_from_slice(&escpos::feed(opts.feed_lines));
    }
    if opts.cut {
        out.extend_from_slice(escpos::PARTIAL_CUT);
    }
    out
}
