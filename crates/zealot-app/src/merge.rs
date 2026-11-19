//! Three-way line merge for item bodies (Spec R15, Design §4).
//!
//! Both sides' edits are diffed by line against their common ancestor. Edits
//! to different lines both land. Two insertions at the same place, such as
//! two paragraphs appended to the end of a Journal, both survive: the side
//! that reached the hub first comes first. Edits to the same existing lines
//! are a conflict, which the caller settles by edit time.

/// One side's change to the base: replace base lines `start..end` with
/// `lines`. An insertion has `start == end`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk<'a> {
    start: usize,
    end: usize,
    lines: Vec<&'a str>,
}

fn split(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// The hunks that turn `base` into `side`, in base order.
fn hunks<'a>(base: &[&'a str], side: &[&'a str]) -> Vec<Hunk<'a>> {
    let prefix = base.iter().zip(side).take_while(|(a, b)| a == b).count();
    let suffix = base[prefix..]
        .iter()
        .rev()
        .zip(side[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let a = &base[prefix..base.len() - suffix];
    let b = &side[prefix..side.len() - suffix];

    // Longest common subsequence of the middle, by dynamic programming.
    let (n, m) = (a.len(), b.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }

    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut open: Option<Hunk> = None;
    let close = |open: &mut Option<Hunk<'a>>, out: &mut Vec<Hunk<'a>>| {
        if let Some(h) = open.take() {
            out.push(h);
        }
    };
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            close(&mut open, &mut out);
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            let h = open.get_or_insert(Hunk {
                start: prefix + i,
                end: prefix + i,
                lines: Vec::new(),
            });
            h.lines.push(b[j]);
            j += 1;
        } else {
            let h = open.get_or_insert(Hunk {
                start: prefix + i,
                end: prefix + i,
                lines: Vec::new(),
            });
            h.end = prefix + i + 1;
            i += 1;
        }
    }
    close(&mut open, &mut out);
    out
}

fn overlaps(a: &Hunk, b: &Hunk) -> bool {
    if a.start == a.end && b.start == b.end {
        return false; // two insertions: both kept
    }
    if a.start == a.end {
        return b.start < a.start && a.start < b.end;
    }
    if b.start == b.end {
        return a.start < b.start && b.start < a.end;
    }
    a.start < b.end && b.start < a.end
}

/// Merge `ours` (what the hub holds) and `theirs` (the incoming edit), both
/// made from `base`. `None` when both changed the same lines differently.
pub fn merge3(base: &str, ours: &str, theirs: &str) -> Option<String> {
    if ours == theirs || theirs == base {
        return Some(ours.to_string());
    }
    if ours == base {
        return Some(theirs.to_string());
    }
    let base_lines = split(base);
    let mut ours_h = hunks(&base_lines, &split(ours));
    let mut theirs_h = hunks(&base_lines, &split(theirs));

    // Identical edits on both sides count once.
    theirs_h.retain(|t| !ours_h.contains(t));
    for o in &ours_h {
        if theirs_h.iter().any(|t| overlaps(o, t)) {
            return None;
        }
    }

    // Order: by base position; at the same point an insertion goes before a
    // replacement, and ours (arrived first) before theirs.
    let mut all: Vec<(usize, bool, u8, Hunk)> = ours_h
        .drain(..)
        .map(|h| (h.start, h.start != h.end, 0u8, h))
        .chain(
            theirs_h
                .drain(..)
                .map(|h| (h.start, h.start != h.end, 1u8, h)),
        )
        .collect();
    all.sort_by_key(|(start, replaces, side, _)| (*start, *replaces, *side));

    let mut out: Vec<&str> = Vec::new();
    let mut at = 0;
    for (_, _, _, h) in &all {
        out.extend_from_slice(&base_lines[at..h.start.max(at)]);
        out.extend_from_slice(&h.lines);
        at = at.max(h.end);
    }
    out.extend_from_slice(&base_lines[at..]);
    Some(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::merge3;

    #[test]
    fn two_appends_both_survive_in_arrival_order() {
        let base = "# Journal\n\nMorning.";
        let ours = "# Journal\n\nMorning.\n\nFrom the phone.";
        let theirs = "# Journal\n\nMorning.\n\nFrom the Mac.";
        assert_eq!(
            merge3(base, ours, theirs).unwrap(),
            "# Journal\n\nMorning.\n\nFrom the phone.\n\nFrom the Mac."
        );
    }

    #[test]
    fn appends_with_trailing_newline() {
        let base = "a\n";
        assert_eq!(merge3(base, "a\nb\n", "a\nc\n").unwrap(), "a\nb\nc\n");
    }

    #[test]
    fn append_and_earlier_edit_both_land() {
        let base = "one\ntwo\nthree";
        let ours = "one\ntwo\nthree\nphone";
        let theirs = "ONE\ntwo\nthree\nmac";
        assert_eq!(
            merge3(base, ours, theirs).unwrap(),
            "ONE\ntwo\nthree\nphone\nmac"
        );
    }

    #[test]
    fn same_line_changed_both_sides_conflicts() {
        assert_eq!(merge3("one\ntwo", "one\nTWO", "one\n2"), None);
    }

    #[test]
    fn identical_edits_count_once() {
        assert_eq!(
            merge3("a\nb\nc", "a\nB\nc\nx", "a\nB\nc").as_deref(),
            Some("a\nB\nc\nx")
        );
    }

    #[test]
    fn one_side_unchanged_takes_the_other() {
        assert_eq!(merge3("a", "a", "b").as_deref(), Some("b"));
        assert_eq!(merge3("a", "b", "a").as_deref(), Some("b"));
    }

    #[test]
    fn deletion_and_distant_edit() {
        let base = "1\n2\n3\n4\n5";
        assert_eq!(
            merge3(base, "1\n3\n4\n5", "1\n2\n3\n4\nfive").as_deref(),
            Some("1\n3\n4\nfive")
        );
    }

    #[test]
    fn insertion_inside_a_replaced_range_conflicts() {
        assert_eq!(merge3("1\n2\n3\n4", "1\nX\n4", "1\n2\nnew\n3\n4"), None);
    }
}
