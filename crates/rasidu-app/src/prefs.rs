//! Local UI preferences. A small JSON file in the data directory.

use std::path::{Path, PathBuf};

use rasidu_devices::{PageSize, SheetPaper, SheetSpec, ZFontSize, ZReportOptions};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub dark: bool,
    /// Empty = save receipts to files. Other values: a system printer name, `host:port`, or a file or serial path.
    pub printer: String,
    /// "58", "80", "A4" or "A5" (half an A4 sheet).
    pub paper: String,
    /// A4 and A5: open the system print dialog for each print.
    /// false = print directly through the printer driver (Windows).
    pub print_dialog: bool,
    /// Label printer target. Empty = save label commands to files.
    pub label_printer: String,
    /// The label output: "TSPL" or "ZPL" (a label printer), or "SHEET" (a normal
    /// printer: the labels print in a grid on a sheet). Other values = "TSPL".
    pub label_lang: String,
    /// "50x25" (empty = 50x25), "38x25", "50x30", "75x50", "100x50" or "custom".
    pub label_size: String,
    /// The custom label size in millimetres, as the user reads the label.
    pub label_w_mm: u32,
    pub label_h_mm: u32,
    /// The label goes through the label printer turned 90 degrees. On a sheet,
    /// the label cell turns and the text stays upright.
    pub label_landscape: bool,
    /// The sheet of the "SHEET" output: "A4" (empty = A4), "A5" or "custom".
    pub sheet_paper: String,
    /// The custom sheet size in millimetres (portrait).
    pub sheet_w_mm: f32,
    pub sheet_h_mm: f32,
    pub sheet_landscape: bool,
    /// The empty border on each side of the sheet in millimetres.
    pub sheet_margin_mm: f32,
    /// The space between two labels on the sheet in millimetres.
    pub sheet_gap_mm: f32,
    /// The paper of the Z report: "" = same as the bills, "A4", "A5", "80" or "58".
    pub z_paper: String,
    /// The Z report on A4 or A5 prints in landscape.
    pub z_landscape: bool,
    /// The text size of the Z report on a sheet: "small", "" (normal) or "large".
    pub z_font: String,
    /// The title of the Z report. Empty = the default title.
    pub z_title: String,
    /// The sections of the Z report. All are on by default.
    pub z_header: bool,
    pub z_details: bool,
    pub z_modes: bool,
    pub z_summary: bool,
    pub z_cash: bool,
    pub z_signatures: bool,
    pub z_footer: bool,
    /// Copies of the Z report: 1 or 2.
    pub z_copies: u8,
    /// "light", "dark" or "system". Empty = use `dark` (old files).
    pub theme: String,
    /// Compact density. It fits 1024 x 768 screens.
    pub compact: bool,
    /// Font scale: 1.0, 1.1 or 1.25. 0 = 1.0.
    pub font_scale: f32,
    pub reduce_motion: bool,
    /// The sidebar shows as an icon rail.
    pub rail: bool,
    /// The user closed the first-day checklist on the home screen.
    pub checklist_closed: bool,
    /// Time of the last backup (RFC 3339) and its file path.
    pub last_backup_at: String,
    pub last_backup_path: String,
    /// Check GitHub for a new version one minute after the start and every 6 hours. On by default.
    pub auto_update: bool,
    /// Time of the last update check (RFC 3339) and its result text.
    pub update_checked_at: String,
    pub update_result: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            dark: false,
            printer: String::new(),
            paper: String::new(),
            print_dialog: false,
            label_printer: String::new(),
            label_lang: String::new(),
            label_size: String::new(),
            label_w_mm: 0,
            label_h_mm: 0,
            label_landscape: false,
            sheet_paper: String::new(),
            sheet_w_mm: 0.0,
            sheet_h_mm: 0.0,
            sheet_landscape: false,
            sheet_margin_mm: DEFAULT_SHEET_MARGIN_MM,
            sheet_gap_mm: DEFAULT_SHEET_GAP_MM,
            z_paper: String::new(),
            z_landscape: false,
            z_font: String::new(),
            z_title: String::new(),
            z_header: true,
            z_details: true,
            z_modes: true,
            z_summary: true,
            z_cash: true,
            z_signatures: true,
            z_footer: true,
            z_copies: 1,
            theme: String::new(),
            compact: false,
            font_scale: 0.0,
            reduce_motion: false,
            rail: false,
            checklist_closed: false,
            last_backup_at: String::new(),
            last_backup_path: String::new(),
            auto_update: true,
            update_checked_at: String::new(),
            update_result: String::new(),
        }
    }
}

/// The label size presets: (id, width mm, height mm). The first one is the default.
pub const LABEL_SIZES: [(&str, u32, u32); 5] = [
    ("50x25", 50, 25),
    ("38x25", 38, 25),
    ("50x30", 50, 30),
    ("75x50", 75, 50),
    ("100x50", 100, 50),
];
pub const DEFAULT_SHEET_MARGIN_MM: f32 = 8.0;
pub const DEFAULT_SHEET_GAP_MM: f32 = 2.0;
/// The largest sheet margin in millimetres.
pub const MAX_SHEET_MARGIN_MM: f32 = 50.0;
/// The largest gap between labels on a sheet in millimetres.
pub const MAX_SHEET_GAP_MM: f32 = 30.0;

/// A millimetre value in the range. A value that is not a number gives `default`.
fn mm_in(v: f32, max: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, max)
    } else {
        default
    }
}

impl Prefs {
    /// The label output: "TSPL", "ZPL" or "SHEET".
    pub fn label_output(&self) -> &'static str {
        match self.label_lang.as_str() {
            "ZPL" => "ZPL",
            "SHEET" => "SHEET",
            _ => "TSPL",
        }
    }

    /// The label size in millimetres (width, height) as the user reads the label.
    /// An unknown preset gives 50 x 25 mm. A custom size stays in the limits of
    /// the label printer layout (10 to 200 mm wide, 10 to 300 mm high).
    pub fn label_size_mm(&self) -> (u32, u32) {
        if self.label_size == "custom" {
            return rasidu_devices::label_size_mm(self.label_w_mm, self.label_h_mm);
        }
        let (_, w, h) = LABEL_SIZES
            .iter()
            .find(|(id, _, _)| *id == self.label_size)
            .copied()
            .unwrap_or(LABEL_SIZES[0]);
        (w, h)
    }

    /// The sheet for the "SHEET" output, turned to the print orientation.
    pub fn sheet_paper(&self) -> SheetPaper {
        match self.sheet_paper.as_str() {
            "A5" => SheetPaper::standard(PageSize::A5, self.sheet_landscape),
            "custom" => {
                let (w, h) = if self.sheet_w_mm > 0.0 && self.sheet_h_mm > 0.0 {
                    (self.sheet_w_mm, self.sheet_h_mm)
                } else {
                    (210.0, 297.0)
                };
                SheetPaper::custom(w, h, self.sheet_landscape)
            }
            _ => SheetPaper::standard(PageSize::A4, self.sheet_landscape),
        }
    }

    /// The sheet margin in millimetres (0 to 50).
    pub fn sheet_margin(&self) -> f32 {
        mm_in(
            self.sheet_margin_mm,
            MAX_SHEET_MARGIN_MM,
            DEFAULT_SHEET_MARGIN_MM,
        )
    }

    /// The gap between labels on the sheet in millimetres (0 to 30).
    pub fn sheet_gap(&self) -> f32 {
        mm_in(self.sheet_gap_mm, MAX_SHEET_GAP_MM, DEFAULT_SHEET_GAP_MM)
    }

    /// The title, the sections, the text size and the copies of the Z report.
    pub fn z_options(&self) -> ZReportOptions {
        ZReportOptions {
            title: self.z_title.trim().to_string(),
            show_header: self.z_header,
            show_details: self.z_details,
            show_modes: self.z_modes,
            show_summary: self.z_summary,
            show_cash: self.z_cash,
            show_signatures: self.z_signatures,
            show_footer: self.z_footer,
            font: match self.z_font.as_str() {
                "small" => ZFontSize::Small,
                "large" => ZFontSize::Large,
                _ => ZFontSize::Normal,
            },
            copies: self.z_copies.clamp(1, 2),
        }
    }

    /// The label sheet settings. A landscape label has a turned cell.
    pub fn sheet_spec(&self) -> SheetSpec {
        let (w, h) = self.label_size_mm();
        let (cw, ch) = if self.label_landscape { (h, w) } else { (w, h) };
        SheetSpec {
            paper: self.sheet_paper(),
            margin_mm: self.sheet_margin(),
            gap_mm: self.sheet_gap(),
            label_w_mm: cw as f32,
            label_h_mm: ch as f32,
        }
    }
}

fn file(dir: &Path) -> PathBuf {
    dir.join("ui_prefs.json")
}

pub fn load(dir: &Path) -> Prefs {
    std::fs::read_to_string(file(dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(dir: &Path, prefs: &Prefs) {
    if let Ok(s) = serde_json::to_string_pretty(prefs) {
        let _ = std::fs::write(file(dir), s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_file_loads_with_the_old_behaviour() {
        // A file from before the label settings.
        let old = r#"{"dark":false,"printer":"Canon LBP6030","paper":"A5","label_printer":"","label_lang":"ZPL","theme":"light"}"#;
        let p: Prefs = serde_json::from_str(old).expect("old prefs");
        assert_eq!(p.label_output(), "ZPL");
        assert_eq!(p.label_size_mm(), (50, 25));
        assert!(!p.label_landscape && !p.sheet_landscape);
        assert_eq!((p.sheet_margin_mm, p.sheet_gap_mm), (8.0, 2.0));
        assert_eq!(p.sheet_paper(), SheetPaper::standard(PageSize::A4, false));
        assert_eq!(p.paper, "A5");
        // An empty file gives the defaults.
        let e: Prefs = serde_json::from_str("{}").expect("empty");
        assert_eq!(e, Prefs::default());
        assert_eq!(e.label_output(), "TSPL");
    }

    #[test]
    fn old_file_checks_for_updates_automatically() {
        // A file from before the updater has no update keys. The automatic check is on.
        let old = r#"{"dark":true,"theme":"dark","compact":true,"last_backup_at":"2026-12-01T10:00:00+05:30"}"#;
        let p: Prefs = serde_json::from_str(old).expect("old prefs");
        assert!(p.auto_update);
        assert!(p.update_checked_at.is_empty() && p.update_result.is_empty());
        assert!(Prefs::default().auto_update);
        // The switch off survives a save and a load.
        let off = Prefs {
            auto_update: false,
            ..Prefs::default()
        };
        let text = serde_json::to_string(&off).expect("json");
        let back: Prefs = serde_json::from_str(&text).expect("back");
        assert!(!back.auto_update);
    }

    #[test]
    fn full_file_round_trips() {
        let p = Prefs {
            printer: "Canon LBP6030".into(),
            label_printer: "Canon LBP6030".into(),
            label_lang: "SHEET".into(),
            label_size: "custom".into(),
            label_w_mm: 60,
            label_h_mm: 40,
            label_landscape: true,
            sheet_paper: "custom".into(),
            sheet_w_mm: 100.0,
            sheet_h_mm: 150.0,
            sheet_landscape: true,
            sheet_margin_mm: 5.5,
            sheet_gap_mm: 0.0,
            ..Prefs::default()
        };
        let dir = std::env::temp_dir().join(format!("rasidu-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        save(&dir, &p);
        let back = load(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(back, p);
        assert_eq!(back.label_output(), "SHEET");
        assert_eq!(back.label_size_mm(), (60, 40));
        let spec = back.sheet_spec();
        // The landscape label turns the cell. The landscape sheet is 150 x 100.
        assert_eq!((spec.label_w_mm, spec.label_h_mm), (40.0, 60.0));
        assert_eq!((spec.paper.width_mm, spec.paper.height_mm), (150.0, 100.0));
        assert_eq!((spec.margin_mm, spec.gap_mm), (5.5, 0.0));
    }

    #[test]
    fn sizes_resolve_and_stay_in_limits() {
        let mut p = Prefs::default();
        for (id, w, h) in LABEL_SIZES {
            p.label_size = id.into();
            assert_eq!(p.label_size_mm(), (w, h));
        }
        p.label_size = "unknown".into();
        assert_eq!(p.label_size_mm(), (50, 25));
        p.label_size = "custom".into();
        p.label_w_mm = 500;
        p.label_h_mm = 2;
        assert_eq!(p.label_size_mm(), (200, 10));
        p.sheet_paper = "custom".into();
        assert_eq!(p.sheet_paper(), SheetPaper::custom(210.0, 297.0, false));
        p.sheet_w_mm = 20.0;
        p.sheet_h_mm = 900.0;
        assert_eq!(
            (p.sheet_paper().width_mm, p.sheet_paper().height_mm),
            (50.0, 500.0)
        );
        p.sheet_paper = "A5".into();
        p.sheet_landscape = true;
        assert_eq!(p.sheet_paper().width_mm, 210.0);
        p.sheet_margin_mm = 80.0;
        p.sheet_gap_mm = -1.0;
        assert_eq!((p.sheet_margin(), p.sheet_gap()), (50.0, 0.0));
    }

    #[test]
    fn old_file_gives_the_default_z_report_settings() {
        // A file from before the Z report settings (A5 bills on a laser printer).
        let old = r#"{"dark":false,"printer":"Canon LBP6030","paper":"A5","print_dialog":false,"label_lang":"SHEET","sheet_paper":"A4","theme":"light"}"#;
        let p: Prefs = serde_json::from_str(old).expect("old prefs");
        assert_eq!(p.z_paper, "");
        assert!(!p.z_landscape);
        assert_eq!(p.z_copies, 1);
        assert_eq!(p.z_options(), ZReportOptions::default());
        assert_eq!(p.z_options().title(), rasidu_devices::Z_DEFAULT_TITLE);
        assert!(
            p.z_header
                && p.z_details
                && p.z_modes
                && p.z_summary
                && p.z_cash
                && p.z_signatures
                && p.z_footer
        );
    }

    #[test]
    fn z_report_settings_round_trip_and_stay_in_limits() {
        let p = Prefs {
            z_paper: "A4".into(),
            z_landscape: true,
            z_font: "large".into(),
            z_title: "  Day end  ".into(),
            z_header: false,
            z_signatures: false,
            z_copies: 2,
            ..Prefs::default()
        };
        let dir = std::env::temp_dir().join(format!("rasidu-prefs-z-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        save(&dir, &p);
        let text = std::fs::read_to_string(dir.join("ui_prefs.json")).unwrap_or_default();
        let back = load(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("\"z_paper\": \"A4\"") && text.contains("\"z_copies\": 2"));
        assert_eq!(back, p);
        let o = back.z_options();
        assert_eq!(o.title(), "Day end");
        assert_eq!(o.font, ZFontSize::Large);
        assert!(!o.show_header && !o.show_signatures && o.show_cash);
        assert_eq!(o.copies(), 2);
        let wild = Prefs {
            z_copies: 9,
            z_font: "huge".into(),
            ..Prefs::default()
        };
        assert_eq!(wild.z_options().copies, 2);
        assert_eq!(wild.z_options().font, ZFontSize::Normal);
    }
}
