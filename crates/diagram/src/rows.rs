//! Setting things out in rows of columns, for the kinds that go on over more than one row
//! where a picture would grow too wide (a timeline, a journey).

use std::ops::Range;

/// How many columns at least `least` wide, `gap` apart, fit across `width`: one at least.
pub(crate) fn fitting(width: f32, least: f32, gap: f32) -> usize {
    let width = if width.is_finite() { width } else { 720.0 };
    (((width + gap) / (least + gap)).floor() as usize).max(1)
}

/// The rows things in groups (`groups`, each thing's group in order) are set out in, `fit` to a
/// row at most. A group is kept on one row where it fits on one, and one longer than a row is
/// shared out evenly over as few rows as it needs, unless keeping groups whole takes more rows
/// than filling each row would: then each row is filled. Things in no group are one group.
pub(crate) fn rows(groups: &[Option<usize>], fit: usize) -> Vec<Range<usize>> {
    let fit = fit.max(1);
    let kept = kept_whole(groups, fit);
    if kept.len() <= groups.len().div_ceil(fit) {
        return kept;
    }
    (0..groups.len()).step_by(fit).map(|start| start..(start + fit).min(groups.len())).collect()
}

/// The rows of [`rows`] that keep each group whole where it fits on one.
fn kept_whole(groups: &[Option<usize>], fit: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut current = 0..0;
    let mut start = 0;
    while start < groups.len() {
        let group = groups[start];
        let end = groups[start..].iter().position(|other| *other != group).map_or(groups.len(), |n| start + n);
        let length = end - start;
        if current.len() + length <= fit {
            current.end = end;
        } else {
            if !current.is_empty() {
                out.push(current);
            }
            // As many to each row as the rows can share evenly; the last stays open for more.
            let per = length.div_ceil(length.div_ceil(fit));
            let mut from = start;
            while end - from > per {
                out.push(from..from + per);
                from += per;
            }
            current = from..end;
        }
        start = end;
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// How wide each of `across` columns is in `width`, between `least` and `most`.
pub(crate) fn column_width(width: f32, across: usize, gap: f32, (least, most): (f32, f32)) -> f32 {
    let width = if width.is_finite() { width } else { 720.0 };
    let across = across.max(1);
    ((width - gap * (across - 1) as f32) / across as f32).clamp(least, most).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_keep_a_section_together_and_share_out_a_long_one() {
        let none = [None; 9];
        assert_eq!(rows(&none, 4), [0..3, 3..6, 6..9], "nine in rows of three, even");
        assert_eq!(rows(&none[..8], 4), [0..4, 4..8]);
        assert_eq!(rows(&none[..3], 4), [Range { start: 0, end: 3 }]);
        let grouped = [Some(0), Some(0), Some(1), Some(1), Some(1), Some(2), Some(2)];
        assert_eq!(rows(&grouped, 4), [0..4, 4..7], "kept whole they would take a row more: rows are filled");
        let pairs = [Some(0), Some(0), Some(1), Some(1), Some(2), Some(2), Some(2)];
        assert_eq!(rows(&pairs, 4), [0..4, 4..7], "no section is cut");
        assert_eq!(rows(&pairs, 5), [0..4, 4..7], "no section is cut, though more would fit");
        assert_eq!(rows(&grouped, 7), [Range { start: 0, end: 7 }]);
        let long = [Some(0), Some(1), Some(1), Some(1), Some(1), Some(1), Some(2)];
        assert_eq!(rows(&long, 3), [0..1, 1..4, 4..7], "a section longer than a row goes on over the next");
        assert_eq!(rows(&long, 4), [0..4, 4..7]);
        assert_eq!(rows(&[], 3), Vec::<Range<usize>>::new());
        assert_eq!(rows(&none, 0).len(), 9, "one to a row at least");
        assert_eq!(fitting(728.0, 150.0, 16.0), 4);
        assert_eq!(fitting(f32::NAN, 150.0, 16.0), 4);
        assert_eq!(fitting(10.0, 150.0, 16.0), 1);
        assert_eq!(column_width(728.0, 3, 16.0, (150.0, 220.0)), 220.0, "few periods are as wide as a column may be");
        assert_eq!(column_width(728.0, 4, 16.0, (150.0, 220.0)), 170.0);
        assert_eq!(column_width(100.0, 1, 16.0, (150.0, 220.0)), 150.0);
    }
}
