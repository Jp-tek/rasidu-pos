//! UPI deep link for the dynamic QR (SELL-08).
use crate::money::mul_div_round;
use rasidu_api::Micros;

fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'@' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Builds `upi://pay?pa=...&pn=...&am=...&cu=INR&tn=...`. The amount has two decimals.
pub fn upi_uri(vpa: &str, payee_name: &str, amount: Micros, note: &str) -> String {
    let paise = mul_div_round(amount.max(0), 1, 10_000);
    let mut uri = format!(
        "upi://pay?pa={}&pn={}&am={}.{:02}&cu=INR",
        encode(vpa),
        encode(payee_name),
        paise / 100,
        paise % 100
    );
    if !note.is_empty() {
        uri.push_str(&format!("&tn={}", encode(note)));
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uri() {
        assert_eq!(
            upi_uri(
                "shop@upi",
                "Sri Stores",
                1_234_500_000,
                "Bill HYD/2526/000001"
            ),
            "upi://pay?pa=shop@upi&pn=Sri%20Stores&am=1234.50&cu=INR&tn=Bill%20HYD%2F2526%2F000001"
        );
        assert_eq!(
            upi_uri("a@b", "X", 5_000_000, ""),
            "upi://pay?pa=a@b&pn=X&am=5.00&cu=INR"
        );
    }
}
