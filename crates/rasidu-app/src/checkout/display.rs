//! Customer display: a second window that mirrors the bill, the total, the offers and the UPI QR code.
//! It shows no location data.

use std::cell::RefCell;
use std::time::Duration;

use slint::{CloseRequestResponse, ComponentHandle, Model, Timer, TimerMode};

use crate::app::{model, sync_model, toast, with};
use crate::money::{fmt_money, fmt_qty, line_value};
use crate::{AppWindow, Checkout, CustomerDisplay, DisplayLine, Pay, Sell, Shell, Theme};

thread_local! {
    static WINDOW: RefCell<Option<CustomerDisplay>> = const { RefCell::new(None) };
    static TIMER: Timer = Timer::default();
    static FULL: RefCell<bool> = const { RefCell::new(false) };
    /// (bill number, total, change) of the sale that completed last. The display thanks the customer.
    static THANKS: RefCell<Option<(String, String, String)>> = const { RefCell::new(None) };
}

fn window() -> Option<CustomerDisplay> {
    WINDOW.with(|w| w.borrow().as_ref().map(|d| d.clone_strong()))
}

pub fn is_open() -> bool {
    WINDOW.with(|w| w.borrow().is_some())
}

/// One line for the customer: (name, "2 strip × 45.00", total). Pure, for tests.
pub fn line_text(
    name: &str,
    display_qty: i64,
    unit: &str,
    unit_price: i64,
    total: i64,
) -> (String, String, String) {
    let detail = format!(
        "{} {} × ₹{}",
        fmt_qty(display_qty),
        unit,
        fmt_money(unit_price)
    );
    (name.to_string(), detail, format!("₹{}", fmt_money(total)))
}

fn lines() -> Vec<DisplayLine> {
    with(|s| {
        let preview = s.preview.as_ref();
        s.cart
            .lines
            .iter()
            .map(|l| {
                let pl = preview.and_then(|p| p.lines.iter().find(|pl| pl.key == l.key));
                let unit_price =
                    line_value(pl.map(|p| p.unit_price).unwrap_or(l.price), l.unit_factor());
                let total = match preview {
                    Some(p) if pl.is_some() => {
                        let part = format!("{}#", l.key);
                        p.lines
                            .iter()
                            .filter(|x| x.key == l.key || x.key.starts_with(&part))
                            .fold(0i64, |a, x| a.saturating_add(x.total))
                    }
                    _ => line_value(l.price, l.qty),
                };
                let name = if l.name.is_empty() {
                    "…"
                } else {
                    l.name.as_str()
                };
                let (name, detail, total) =
                    line_text(name, l.display_qty(), l.display_unit(), unit_price, total);
                DisplayLine {
                    name: name.into(),
                    detail: detail.into(),
                    total: total.into(),
                }
            })
            .collect()
    })
}

/// Copies the state of the checkout to the display window. It does nothing when the window is closed.
pub fn update(ui: &AppWindow) {
    let Some(d) = window() else { return };
    // The app must stop when the user closes the main window.
    if !ui.window().is_visible() {
        close(ui);
        return;
    }
    let main_theme = ui.global::<Theme>();
    let theme = d.global::<Theme>();
    if theme.get_dark() != main_theme.get_dark() {
        theme.set_dark(main_theme.get_dark());
    }
    let co = ui.global::<Checkout>();
    let sell = ui.global::<Sell>();
    let rows = lines();
    let empty = rows.is_empty();
    if !sync_model(&d.get_lines(), &rows) {
        d.set_lines(model(rows));
    }
    d.set_store_name(ui.global::<Shell>().get_store_name());
    d.set_item_count(co.get_item_count());
    d.set_total(co.get_total());
    d.set_savings(sell.get_savings());
    let offers: Vec<slint::SharedString> = sell.get_offers().iter().collect();
    if !sync_model(&d.get_offers(), &offers) {
        d.set_offers(model(offers));
    }
    d.set_customer_name(if sell.get_has_customer() {
        sell.get_customer_name()
    } else {
        "".into()
    });
    // The QR code shows only while the payment dialog shows it.
    let pay = ui.global::<Pay>();
    let has_qr = ui.global::<Shell>().get_modal() == "payment" && pay.get_has_qr();
    if has_qr {
        d.set_qr(pay.get_qr());
    }
    d.set_has_qr(has_qr);
    d.set_qr_amount(pay.get_remaining());
    let thanks = if empty {
        THANKS.with(|t| t.borrow().clone())
    } else {
        None
    };
    let (bill, total, change) = thanks.unwrap_or_default();
    d.set_thanks_bill(bill.into());
    d.set_thanks_total(total.into());
    d.set_thanks_change(change.into());
}

/// A sale completed: the display thanks the customer until the next bill starts.
pub fn sale_done(ui: &AppWindow, bill_no: &str, total: i64, change: i64) {
    THANKS.with(|t| {
        *t.borrow_mut() = Some((
            bill_no.to_string(),
            fmt_money(total),
            if change > 0 {
                fmt_money(change)
            } else {
                String::new()
            },
        ))
    });
    update(ui);
}

/// A new bill started: remove the thank-you message.
pub fn bill_started() {
    THANKS.with(|t| *t.borrow_mut() = None);
}

fn close(ui: &AppWindow) {
    TIMER.with(|t| t.stop());
    if let Some(d) = WINDOW.with(|w| w.borrow_mut().take()) {
        let _ = d.hide();
    }
    ui.global::<Sell>().set_display_open(false);
}

fn open(ui: &AppWindow) {
    let d = match CustomerDisplay::new() {
        Ok(d) => d,
        Err(e) => {
            toast(ui, &format!("The customer display cannot open: {e}"), 2);
            return;
        }
    };
    let weak = ui.as_weak();
    d.window().on_close_requested(move || {
        // The window closes later: a window cannot remove itself in its own callback.
        let weak = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                close(&ui);
            }
        });
        CloseRequestResponse::KeepWindowShown
    });
    let weak_d = d.as_weak();
    d.on_toggle_fullscreen(move || {
        if let Some(d) = weak_d.upgrade() {
            let full = FULL.with(|f| {
                let mut f = f.borrow_mut();
                *f = !*f;
                *f
            });
            d.window().set_fullscreen(full);
        }
    });
    FULL.with(|f| *f.borrow_mut() = false);
    if let Err(e) = d.show() {
        toast(ui, &format!("The customer display cannot open: {e}"), 2);
        return;
    }
    WINDOW.with(|w| *w.borrow_mut() = Some(d));
    ui.global::<Sell>().set_display_open(true);
    update(ui);
    // The timer copies the changes that have no direct call, such as the QR code and the theme.
    let weak = ui.as_weak();
    TIMER.with(|t| {
        t.start(TimerMode::Repeated, Duration::from_millis(350), move || {
            if let Some(ui) = weak.upgrade() {
                update(&ui);
            }
        });
    });
    toast(
        ui,
        "The customer display is open. Move it to the second screen. F11 fills the screen.",
        0,
    );
}

pub fn toggle(ui: &AppWindow) {
    if is_open() {
        close(ui);
    } else {
        open(ui);
    }
}

pub fn wire(ui: &AppWindow) {
    let weak = ui.as_weak();
    ui.global::<Sell>().on_display_toggle(move || {
        if let Some(ui) = weak.upgrade() {
            toggle(&ui);
            ui.invoke_refocus();
        }
    });
}

/// Debug builds: saves the content of the display window as a BMP file.
#[cfg(debug_assertions)]
pub fn snapshot(path: &str) {
    let Some(d) = window() else { return };
    let Ok(buf) = d.window().take_snapshot() else {
        return;
    };
    let (w, h) = (buf.width() as usize, buf.height() as usize);
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    let px = buf.as_slice();
    for y in (0..h).rev() {
        for x in 0..w {
            let p = px[y * w + x];
            out.extend_from_slice(&[p.b, p.g, p.r]);
        }
        out.resize(out.len() + row - w * 3, 0);
    }
    let _ = std::fs::write(path, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_text_is_for_the_customer() {
        let (name, detail, total) = line_text("Dolo 650", 2000, "strip", 45_000_000, 90_000_000);
        assert_eq!(name, "Dolo 650");
        assert_eq!(detail, "2 strip × ₹45.00");
        assert_eq!(total, "₹90.00");
    }
}
