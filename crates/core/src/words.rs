//! Numbers and names as the app writes them.

use std::fmt::Display;

/// `n` of `what`: `1 question`, `3 questions`.
#[must_use]
pub fn counted<N: Display + Copy + PartialEq + From<u8>>(n: N, what: &str) -> String {
    let plural = if n == N::from(1) { "" } else { "s" };
    format!("{n} {what}{plural}")
}

/// A count of tokens, short: `840`, `39.6k`, `1.2M`, `1.5B`.
#[must_use]
pub fn compact(count: u64) -> String {
    // A unit is taken once the count rounds to a thousand of the one below, so 999,960 is "1.0M", never "1000.0k".
    if count >= 999_950_000 {
        format!("{:.1}B", count as f64 / 1e9)
    } else if count >= 999_950 {
        format!("{:.1}M", count as f64 / 1e6)
    } else if count >= 1_000 {
        format!("{:.1}k", count as f64 / 1e3)
    } else {
        count.to_string()
    }
}

/// `text` with a capital.
#[must_use]
pub fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_read_well() {
        let short = [840, 12_400, 999_960, 3_100_000, 999_960_000, 1_549_400_000, 12_300_000_000].map(compact);
        assert_eq!(short, ["840", "12.4k", "1.0M", "3.1M", "1.0B", "1.5B", "12.3B"]);
        assert_eq!((counted(1_u32, "change"), counted(0_u32, "change")), ("1 change".into(), "0 changes".into()));
    }
}
