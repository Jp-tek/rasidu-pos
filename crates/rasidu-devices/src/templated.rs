//! Receipt and bill rendering with a [`ReceiptTemplate`].

use crate::html::PageSize;
use crate::layout::{to_escpos_with, to_text_chars, EscOptions, PaperWidth};
use crate::page::Page;
use crate::receipt::{build_receipt_with, thermal_chars, ReceiptDoc};
use crate::template::{LineSpacing, MonoImage, ReceiptTemplate};

/// The ESC 3 line spacing in dots. Normal sends no command (printer default).
fn spacing_dots(s: LineSpacing) -> Option<u8> {
    match s {
        LineSpacing::Compact => Some(22),
        LineSpacing::Normal => None,
        LineSpacing::Relaxed => Some(44),
    }
}

/// ESC/POS bytes of the receipt with the template. All copies are in the output.
/// Each copy has its own feed and cut.
pub fn render_receipt_escpos_with(
    doc: &ReceiptDoc,
    width: PaperWidth,
    tpl: &ReceiptTemplate,
    logo: Option<&MonoImage>,
) -> Vec<u8> {
    let tpl = tpl.clone().clamped();
    let l = build_receipt_with(doc, width, &tpl, logo);
    let one = to_escpos_with(
        &l.blocks,
        width,
        EscOptions {
            line_spacing: spacing_dots(tpl.line_spacing),
            feed_lines: tpl.feed_lines,
            cut: tpl.cut,
        },
    );
    one.repeat(usize::from(tpl.copies))
}

/// The plain text preview of the receipt with the template (one copy).
pub fn render_receipt_text_with(
    doc: &ReceiptDoc,
    width: PaperWidth,
    tpl: &ReceiptTemplate,
) -> String {
    let tpl = tpl.clone().clamped();
    let l = build_receipt_with(doc, width, &tpl, None);
    to_text_chars(&l.blocks, thermal_chars(width, &tpl))
}

/// The A4 or A5 sheets of the bill with the template (one copy).
pub fn layout_invoice_with(
    doc: &ReceiptDoc,
    size: PageSize,
    tpl: &ReceiptTemplate,
    logo: Option<&MonoImage>,
) -> Vec<Page> {
    crate::page::layout_invoice_tpl(doc, size, &tpl.clone().clamped(), logo)
}
