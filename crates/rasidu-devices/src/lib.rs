//! rasidu-devices: printers and other point-of-sale devices.
//!
//! This crate has no dependency on other workspace crates. It takes plain
//! structs and gives bytes or text:
//!
//! - Thermal receipts in ESC/POS for 58 mm and 80 mm paper (HW-01), with a
//!   plain text preview of the same layout.
//! - A printable A4/A5 HTML invoice for the print fallback (HW-02).
//! - A4/A5 page layout that prints through the printer driver on Windows
//!   (laser and inkjet printers), with no print dialog.
//! - The cash drawer kick through the receipt printer (HW-03).
//! - Barcode and shelf labels in TSPL and ZPL (HW-05), in portrait or
//!   landscape, and labels in a grid on a sheet for a normal printer.
//! - The shift close (Z) report on thermal paper and on A4/A5 sheets.
//! - Raw transport to system printers, network printers and device paths.
//!
//! Money is in micros (1 INR = 1_000_000). Quantity is in milli units
//! (1 unit = 1000). The crate does not use floating point numbers for money.

#![forbid(unsafe_op_in_unsafe_fn)]

mod code128;
mod error;
mod escpos;
mod gdi;
mod html;
mod label;
mod label_sheet;
mod layout;
mod page;
mod receipt;
mod template;
mod templated;
pub mod text;
mod transport;
mod zreport;
mod zreport_page;

pub use error::DeviceError;
pub use escpos::{drawer_kick_bytes, drawer_kick_bytes_for, qr_code as escpos_qr_code, DrawerPin};
pub use gdi::{print_pages, print_pages_on, PrintedPaper};
pub use html::{escape_html, render_invoice_html, render_invoice_html_page, PageSize};
pub use label::{
    clean_barcode, is_ean13, label_size_mm, render_label_tspl, render_label_zpl, LabelDoc,
    LABEL_MAX_H_MM, LABEL_MAX_W_MM, LABEL_MIN_H_MM, LABEL_MIN_W_MM,
};
pub use label_sheet::{
    cells as sheet_cells, grid as sheet_grid, layout_label_sheets, render_sheets_html, sheet_count,
    SheetCell, SheetGrid, SheetPaper, SheetSpec, SHEET_MAX_MM, SHEET_MIN_MM,
};
pub use layout::PaperWidth;
pub use page::{layout_invoice, layout_text, page_mm, Align, Page, PageOp};
pub use receipt::{
    render_receipt_escpos, render_receipt_text, ReceiptDoc, ReceiptLine, ReceiptPayment, ReceiptTax,
};
pub use template::{
    FontSize, FontSpec, HeaderAlign, LineSpacing, MonoImage, ReceiptTemplate, STANDARD_TEMPLATE,
};
pub use templated::{layout_invoice_with, render_receipt_escpos_with, render_receipt_text_with};
pub use transport::{
    list_system_printers, open_html_for_print, send_raw, PrinterTarget, DEFAULT_RAW_PORT,
};
pub use zreport::{
    render_zreport_escpos, render_zreport_escpos_with, render_zreport_text,
    render_zreport_text_with, ZFontSize, ZModeRow, ZReport, ZReportOptions, Z_DEFAULT_TITLE,
};
pub use zreport_page::{layout_zreport, render_zreport_html_page};

#[cfg(test)]
mod tests;
