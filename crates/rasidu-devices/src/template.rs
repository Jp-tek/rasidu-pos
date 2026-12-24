//! Receipt and bill templates: what a printed bill shows and how it looks.
//!
//! One template applies to thermal paper (58 mm, 80 mm) and to sheets (A5, A4).
//! `ReceiptTemplate::default()` is the built-in "Standard" template. It gives the
//! same output as the receipt before templates existed.

use serde::{Deserialize, Serialize};

/// The name of the built-in template. The user cannot change or delete it.
pub const STANDARD_TEMPLATE: &str = "Standard";

/// A text size. Thermal printers have fixed fonts, so the sizes map to
/// normal, double height (Large) and double size (XLarge). `Small` is normal size on thermal paper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FontSize {
    Small,
    #[default]
    Normal,
    Large,
    XLarge,
}

impl FontSize {
    /// All values, for the settings choice list.
    pub const ALL: [FontSize; 4] = [
        FontSize::Small,
        FontSize::Normal,
        FontSize::Large,
        FontSize::XLarge,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FontSize::Small => "Small",
            FontSize::Normal => "Normal",
            FontSize::Large => "Large",
            FontSize::XLarge => "Extra large",
        }
    }

    pub fn from_name(s: &str) -> Option<FontSize> {
        FontSize::ALL.into_iter().find(|f| f.name() == s)
    }

    /// The scale for sheets (A4 and A5), relative to the base text size.
    pub fn scale(self) -> f32 {
        match self {
            FontSize::Small => 0.85,
            FontSize::Normal => 1.0,
            FontSize::Large => 1.25,
            FontSize::XLarge => 1.6,
        }
    }
}

/// The size and weight of the text of one part of the bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSpec {
    pub size: FontSize,
    pub bold: bool,
}

impl FontSpec {
    pub const fn new(size: FontSize, bold: bool) -> Self {
        FontSpec { size, bold }
    }
}

/// The alignment of the shop header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum HeaderAlign {
    Left,
    #[default]
    Center,
}

/// The space between lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LineSpacing {
    Compact,
    #[default]
    Normal,
    Relaxed,
}

impl LineSpacing {
    /// The factor for the line height on sheets.
    pub fn factor(self) -> f32 {
        match self {
            LineSpacing::Compact => 0.9,
            LineSpacing::Normal => 1.0,
            LineSpacing::Relaxed => 1.2,
        }
    }
}

/// A receipt or bill template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReceiptTemplate {
    pub name: String,

    // The shop header.
    pub show_store_name: bool,
    pub show_logo: bool,
    /// The path of a PNG or JPG file. The app reads it and gives a [`MonoImage`].
    pub logo_path: String,
    /// The logo width in percent of the paper width (10 to 100).
    pub logo_width_pct: u8,
    pub show_address: bool,
    pub show_phone: bool,
    pub show_gstin: bool,
    pub show_dl: bool,
    pub show_header_text: bool,
    pub header_align: HeaderAlign,
    /// Replaces the shop header text of the billing settings when it is not empty.
    pub header_text: String,

    // The bill details.
    pub show_title: bool,
    pub show_cashier: bool,
    pub show_customer: bool,
    pub show_customer_phone: bool,
    pub show_customer_gstin: bool,
    pub show_place_of_supply: bool,
    pub show_patient: bool,

    // The item table. The item name and the amount always show.
    pub col_hsn: bool,
    pub col_qty: bool,
    pub col_rate: bool,
    pub col_mrp: bool,
    pub col_discount: bool,
    pub col_tax: bool,
    pub col_batch: bool,

    // The sections.
    pub show_item_count: bool,
    pub show_tax_summary: bool,
    pub show_savings: bool,
    pub show_payments: bool,
    pub show_change: bool,
    pub show_signatory: bool,
    pub show_upi_qr: bool,
    pub show_bill_barcode: bool,
    pub show_footer: bool,
    /// Replaces the shop footer text of the billing settings when it is not empty.
    pub footer_text: String,

    // The fonts.
    pub font_store_name: FontSpec,
    pub font_header: FontSpec,
    pub font_details: FontSpec,
    pub font_items: FontSpec,
    pub font_totals: FontSpec,
    pub font_grand_total: FontSpec,
    pub font_footer: FontSpec,

    // The page.
    pub line_spacing: LineSpacing,
    /// The margin on sheets in millimetres (5 to 25).
    pub margin_mm: u8,
    /// Space characters at the left of each thermal line (0 to 8).
    pub thermal_left_margin: u8,
    /// Characters on one line of 58 mm paper. 0 = 32.
    pub chars_58: u8,
    /// Characters on one line of 80 mm paper. 0 = 48.
    pub chars_80: u8,
    /// Printed copies of each bill (1 to 3).
    pub copies: u8,
    /// Empty lines before the paper cut (0 to 10).
    pub feed_lines: u8,
    pub cut: bool,
}

impl Default for ReceiptTemplate {
    /// The built-in "Standard" template: the look of the receipt before templates.
    fn default() -> Self {
        ReceiptTemplate {
            name: STANDARD_TEMPLATE.to_string(),
            show_store_name: true,
            show_logo: false,
            logo_path: String::new(),
            logo_width_pct: 50,
            show_address: true,
            show_phone: true,
            show_gstin: true,
            show_dl: true,
            show_header_text: true,
            header_align: HeaderAlign::Center,
            header_text: String::new(),
            show_title: true,
            show_cashier: true,
            show_customer: true,
            show_customer_phone: true,
            show_customer_gstin: true,
            show_place_of_supply: true,
            show_patient: true,
            col_hsn: true,
            col_qty: true,
            col_rate: true,
            col_mrp: true,
            col_discount: true,
            col_tax: true,
            col_batch: true,
            show_item_count: true,
            show_tax_summary: true,
            show_savings: true,
            show_payments: true,
            show_change: true,
            show_signatory: true,
            show_upi_qr: false,
            show_bill_barcode: false,
            show_footer: true,
            footer_text: String::new(),
            font_store_name: FontSpec::new(FontSize::XLarge, true),
            font_header: FontSpec::new(FontSize::Normal, false),
            font_details: FontSpec::new(FontSize::Normal, false),
            font_items: FontSpec::new(FontSize::Normal, false),
            font_totals: FontSpec::new(FontSize::Normal, false),
            font_grand_total: FontSpec::new(FontSize::Large, true),
            font_footer: FontSpec::new(FontSize::Normal, false),
            line_spacing: LineSpacing::Normal,
            margin_mm: 8,
            thermal_left_margin: 0,
            chars_58: 0,
            chars_80: 0,
            copies: 1,
            feed_lines: 4,
            cut: true,
        }
    }
}

impl ReceiptTemplate {
    /// Puts every number in its allowed range. Use it after the user edits a template
    /// or after a file load.
    pub fn clamped(mut self) -> Self {
        self.logo_width_pct = self.logo_width_pct.clamp(10, 100);
        self.margin_mm = self.margin_mm.clamp(5, 25);
        self.thermal_left_margin = self.thermal_left_margin.min(8);
        if self.chars_58 != 0 {
            self.chars_58 = self.chars_58.clamp(24, 48);
        }
        if self.chars_80 != 0 {
            self.chars_80 = self.chars_80.clamp(32, 72);
        }
        self.copies = self.copies.clamp(1, 3);
        self.feed_lines = self.feed_lines.min(10);
        self
    }

    /// True for the built-in template.
    pub fn is_standard(&self) -> bool {
        self.name == STANDARD_TEMPLATE
    }
}

/// A black and white image (the shop logo), ready for a printer.
/// Rows are top to bottom. Each row has `(width + 7) / 8` bytes. The high bit is
/// the left pixel. 1 = black.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MonoImage {
    pub width: u32,
    pub height: u32,
    pub bits: Vec<u8>,
}

impl MonoImage {
    /// The bytes of one row.
    pub fn row_bytes(&self) -> usize {
        (self.width as usize).div_ceil(8)
    }

    /// True when the size and the data agree and the image is not empty.
    pub fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.bits.len() == self.row_bytes() * self.height as usize
    }

    /// Returns the pixel at (x, y). Outside the image = white.
    pub fn get(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let i = y as usize * self.row_bytes() + (x / 8) as usize;
        self.bits.get(i).is_some_and(|b| b & (0x80 >> (x % 8)) != 0)
    }

    /// Makes an image from grey pixels (0 = black, 255 = white), row by row.
    /// Pixels darker than the middle grey become black.
    pub fn from_gray(width: u32, height: u32, gray: &[u8]) -> MonoImage {
        let mut img = MonoImage {
            width,
            height,
            bits: Vec::new(),
        };
        let rb = img.row_bytes();
        img.bits = vec![0; rb * height as usize];
        for y in 0..height as usize {
            for x in 0..width as usize {
                if gray.get(y * width as usize + x).copied().unwrap_or(255) < 128 {
                    img.bits[y * rb + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        img
    }

    /// Scales the image to a new width with the same aspect ratio (nearest pixel).
    pub fn scaled_to_width(&self, width: u32) -> MonoImage {
        if !self.is_valid() || width == 0 {
            return MonoImage::default();
        }
        let height =
            ((u64::from(self.height) * u64::from(width)) / u64::from(self.width)).max(1) as u32;
        let mut gray = vec![255u8; width as usize * height as usize];
        for y in 0..height {
            let sy = (u64::from(y) * u64::from(self.height) / u64::from(height)) as u32;
            for x in 0..width {
                let sx = (u64::from(x) * u64::from(self.width) / u64::from(width)) as u32;
                if self.get(sx, sy) {
                    gray[y as usize * width as usize + x as usize] = 0;
                }
            }
        }
        MonoImage::from_gray(width, height, &gray)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_json_keeps_defaults_for_missing_keys() {
        let t: ReceiptTemplate =
            serde_json::from_str(r#"{"name":"Mine","col_hsn":false}"#).unwrap_or_default();
        assert_eq!(t.name, "Mine");
        assert!(!t.col_hsn);
        assert!(t.col_rate);
        assert_eq!(t.font_store_name, FontSpec::new(FontSize::XLarge, true));
    }

    #[test]
    fn clamped_limits_numbers() {
        let t = ReceiptTemplate {
            copies: 0,
            margin_mm: 99,
            chars_80: 5,
            ..ReceiptTemplate::default()
        }
        .clamped();
        assert_eq!((t.copies, t.margin_mm, t.chars_80), (1, 25, 32));
    }

    #[test]
    fn mono_image_from_gray_and_scale() {
        let img = MonoImage::from_gray(10, 2, &[0u8; 20]);
        assert!(img.is_valid());
        assert_eq!(img.row_bytes(), 2);
        assert!(img.get(9, 1));
        assert!(!img.get(10, 1));
        let s = img.scaled_to_width(20);
        assert_eq!((s.width, s.height), (20, 4));
        assert!(s.get(19, 3));
    }
}
