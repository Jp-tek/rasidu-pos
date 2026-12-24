//! ESC/POS command bytes.

use crate::layout::Size;

/// ESC @: initialize the printer.
pub const INIT: &[u8] = &[0x1B, 0x40];
/// Line feed.
pub const LF: u8 = 0x0A;
/// ESC a 0: align left.
pub const ALIGN_LEFT: &[u8] = &[0x1B, 0x61, 0x00];
/// ESC a 1: align center.
pub const ALIGN_CENTER: &[u8] = &[0x1B, 0x61, 0x01];
/// GS V 66 0: feed to the cut position and make a partial cut.
pub const PARTIAL_CUT: &[u8] = &[0x1D, 0x56, 0x42, 0x00];

/// The largest QR payload in bytes that this crate sends.
/// QR version 40 with error correction level M holds 2331 bytes.
pub const QR_MAX_BYTES: usize = 2331;

/// ESC E n: bold on or off.
pub fn bold(on: bool) -> &'static [u8] {
    if on {
        &[0x1B, 0x45, 0x01]
    } else {
        &[0x1B, 0x45, 0x00]
    }
}

/// GS ! n: character size.
pub(crate) fn size(size: Size) -> [u8; 3] {
    let n = match size {
        Size::Normal => 0x00,
        Size::Tall => 0x01,
        Size::Double => 0x11,
    };
    [0x1D, 0x21, n]
}

/// ESC 3 n: line spacing in dots.
pub fn line_spacing(dots: u8) -> [u8; 3] {
    [0x1B, 0x33, dots]
}

/// The most rows of one GS v 0 command. Some printers have a small buffer.
const RASTER_BAND_ROWS: u32 = 128;

/// GS v 0: prints a raster image. Tall images go in bands of 128 rows.
/// Returns an empty vector for an image that is not valid.
pub fn raster(image: &crate::template::MonoImage) -> Vec<u8> {
    if !image.is_valid() {
        return Vec::new();
    }
    let rb = image.row_bytes();
    let mut out = Vec::with_capacity(image.bits.len() + 16);
    let mut y = 0u32;
    while y < image.height {
        let rows = (image.height - y).min(RASTER_BAND_ROWS);
        out.extend_from_slice(&[
            0x1D,
            0x76,
            0x30,
            0x00,
            (rb & 0xFF) as u8,
            ((rb >> 8) & 0xFF) as u8,
            (rows & 0xFF) as u8,
            ((rows >> 8) & 0xFF) as u8,
        ]);
        let start = y as usize * rb;
        let end = start + rows as usize * rb;
        out.extend_from_slice(&image.bits[start..end]);
        y += rows;
    }
    out
}

/// The CODE128 data characters that this crate sends: printable ASCII except "{"
/// (the code set escape of ESC/POS).
pub fn code128_data(data: &str) -> String {
    data.chars()
        .filter(|c| (' '..='~').contains(c) && *c != '{')
        .take(60)
        .collect()
}

/// GS k 73: a CODE128 barcode (code set B) with the text under it.
/// The module width is 2 dots when the barcode fits `dots`, else 1 dot.
/// Returns an empty vector for empty data.
pub fn code128(data: &str, dots: u32) -> Vec<u8> {
    let d = code128_data(data);
    if d.is_empty() {
        return Vec::new();
    }
    // Start, data, check and stop symbols are 11 modules each; the stop has 2 more.
    let modules = 11 * (d.len() as u32 + 3) + 2 + 20;
    let module_w: u8 = if modules * 2 <= dots { 2 } else { 1 };
    let mut out = vec![
        0x1D,
        0x68,
        60, // GS h: height 60 dots
        0x1D,
        0x77,
        module_w, // GS w: module width
        0x1D,
        0x48,
        0x02, // GS H 2: text under the barcode
        0x1D,
        0x6B,
        73, // GS k m=73: CODE128
        (d.len() + 2) as u8,
        b'{',
        b'B',
    ];
    out.extend_from_slice(d.as_bytes());
    out.push(LF);
    out
}

/// ESC d n: print and feed n lines.
pub fn feed(lines: u8) -> [u8; 3] {
    [0x1B, 0x64, lines]
}

/// Returns true when the QR payload has a length that the printer accepts.
pub fn qr_fits(len: usize) -> bool {
    len > 0 && len <= QR_MAX_BYTES
}

/// Builds the GS ( k command sequence for a model 2 QR code.
///
/// The sequence selects model 2, sets the module size (1 to 16) and error
/// correction level M, stores the data and prints it. It returns an empty
/// vector when the data is empty or too long.
pub fn qr_code(data: &[u8], module_size: u8) -> Vec<u8> {
    if !qr_fits(data.len()) {
        return Vec::new();
    }
    let module = module_size.clamp(1, 16);
    let store_len = data.len() + 3;
    let p_l = (store_len & 0xFF) as u8;
    let p_h = ((store_len >> 8) & 0xFF) as u8;
    let mut out = Vec::with_capacity(data.len() + 40);
    // Function 165: select model 2.
    out.extend_from_slice(&[0x1D, 0x28, 0x6B, 0x04, 0x00, 0x31, 0x41, 0x32, 0x00]);
    // Function 167: module size.
    out.extend_from_slice(&[0x1D, 0x28, 0x6B, 0x03, 0x00, 0x31, 0x43, module]);
    // Function 169: error correction level M (49).
    out.extend_from_slice(&[0x1D, 0x28, 0x6B, 0x03, 0x00, 0x31, 0x45, 0x31]);
    // Function 180: store the data in the symbol storage area.
    out.extend_from_slice(&[0x1D, 0x28, 0x6B, p_l, p_h, 0x31, 0x50, 0x30]);
    out.extend_from_slice(data);
    // Function 181: print the stored symbol.
    out.extend_from_slice(&[0x1D, 0x28, 0x6B, 0x03, 0x00, 0x31, 0x51, 0x30]);
    out
}

/// The cash drawer connector pin that the printer pulses.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum DrawerPin {
    /// Connector pin 2 (the usual drawer).
    #[default]
    Pin2,
    /// Connector pin 5 (a second drawer on some printers).
    Pin5,
}

/// Returns ESC p for the given pin: a 50 ms on pulse and a 500 ms off time.
pub fn drawer_kick_bytes_for(pin: DrawerPin) -> Vec<u8> {
    let m = match pin {
        DrawerPin::Pin2 => 0x00,
        DrawerPin::Pin5 => 0x01,
    };
    vec![0x1B, 0x70, m, 0x19, 0xFA]
}

/// Returns ESC p for pin 2, the usual cash drawer pin.
pub fn drawer_kick_bytes() -> Vec<u8> {
    drawer_kick_bytes_for(DrawerPin::Pin2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_length_bytes() {
        let data = vec![b'a'; 300];
        let cmd = qr_code(&data, 6);
        let store = [0x1D, 0x28, 0x6B];
        // The fourth command is the store command.
        let pos = cmd
            .windows(8)
            .position(|w| w[..3] == store && w[5..8] == [0x31, 0x50, 0x30])
            .unwrap_or(usize::MAX);
        assert_ne!(pos, usize::MAX);
        let len = usize::from(cmd[pos + 3]) + 256 * usize::from(cmd[pos + 4]);
        assert_eq!(len, 303);
        assert_eq!(&cmd[pos + 8..pos + 8 + 300], &data[..]);
        assert_eq!(
            &cmd[cmd.len() - 8..],
            &[0x1D, 0x28, 0x6B, 0x03, 0x00, 0x31, 0x51, 0x30]
        );
        assert_eq!(cmd.len(), 9 + 8 + 8 + 8 + 300 + 8);
    }

    #[test]
    fn qr_small_and_limits() {
        let cmd = qr_code(b"upi://pay?pa=x@y", 6);
        assert_eq!(cmd[25 + 3], 19);
        assert_eq!(cmd[25 + 4], 0);
        assert!(qr_code(b"", 6).is_empty());
        assert!(qr_code(&vec![b'a'; QR_MAX_BYTES + 1], 6).is_empty());
    }

    #[test]
    fn drawer_kick() {
        assert_eq!(drawer_kick_bytes(), vec![0x1B, 0x70, 0x00, 0x19, 0xFA]);
        assert_eq!(drawer_kick_bytes_for(DrawerPin::Pin5)[2], 0x01);
    }
}
