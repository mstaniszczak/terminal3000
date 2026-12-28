//! The line diff that shows what a change does to a file, in the form of a
//! unified diff without file names.

use std::fmt::Write as _;

/// Unchanged lines shown around a change.
const CONTEXT: usize = 3;
/// Most lines that are searched for as added or removed. A change larger than
/// that is shown as all old lines and then all new ones, which bounds the
/// memory of the search.
const MAX_DISTANCE: usize = 2000;
/// Most characters shown of a line: a settings file may be one long line, and
/// hold secrets.
const WIDTH: usize = 200;
/// Characters shown before the place where a long changed line differs.
const LEAD: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Same,
    Old,
    New,
}

/// What stands for each line of the two files, in order.
fn script(old: &[&str], new: &[&str]) -> Vec<Line> {
    let front = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let back = old[front..]
        .iter()
        .rev()
        .zip(new[front..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&old[front..old.len() - back], &new[front..new.len() - back]);
    let mut lines = vec![Line::Same; front];
    match shortest(a, b) {
        Some(middle) => lines.extend(middle),
        None => {
            lines.extend(std::iter::repeat_n(Line::Old, a.len()));
            lines.extend(std::iter::repeat_n(Line::New, b.len()));
        }
    }
    lines.extend(std::iter::repeat_n(Line::Same, back));
    lines
}

/// The shortest way from `a` to `b` (Myers), or `None` if it is longer than
/// [`MAX_DISTANCE`].
fn shortest(a: &[&str], b: &[&str]) -> Option<Vec<Line>> {
    let (n, m) = (a.len().cast_signed(), b.len().cast_signed());
    let max = (a.len() + b.len()).min(MAX_DISTANCE).cast_signed();
    // `reach[k]` is how far into `a` a path on the diagonal `k` has come.
    let offset = max + 1;
    let mut reach = vec![0isize; (2 * offset + 1).cast_unsigned()];
    let at = |k: isize| (k + offset).cast_unsigned();
    // The diagonals -d..=d as they were before the step `d`.
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=max {
        trace.push(reach[at(-d)..=at(d)].to_vec());
        let mut k = -d;
        while k <= d {
            let mut x = if k == -d || (k != d && reach[at(k - 1)] < reach[at(k + 1)]) {
                reach[at(k + 1)]
            } else {
                reach[at(k - 1)] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x.cast_unsigned()] == b[y.cast_unsigned()] {
                x += 1;
                y += 1;
            }
            reach[at(k)] = x;
            if x >= n && y >= m {
                return Some(walk_back(&trace, n, m));
            }
            k += 2;
        }
    }
    None
}

fn walk_back(trace: &[Vec<isize>], n: isize, m: isize) -> Vec<Line> {
    let mut lines = Vec::new();
    let (mut x, mut y) = (n, m);
    for (d, reach) in trace.iter().enumerate().skip(1).rev() {
        let d = d.cast_signed();
        let k = x - y;
        let value = |k: isize| reach[(k + d).cast_unsigned()];
        let down = k == -d || (k != d && value(k - 1) < value(k + 1));
        let from = if down { k + 1 } else { k - 1 };
        let (from_x, from_y) = (value(from), value(from) - from);
        // Back over the equal lines to just after the one step.
        let turn_x = if down { from_x } else { from_x + 1 };
        while x > turn_x {
            lines.push(Line::Same);
            x -= 1;
        }
        lines.push(if down { Line::New } else { Line::Old });
        (x, y) = (from_x, from_y);
    }
    lines.extend(std::iter::repeat_n(Line::Same, x.max(0).cast_unsigned()));
    lines.reverse();
    lines
}

/// For each entry of `script` where in its line the change is, in characters: up
/// to where an old line and the new one that took its place are the same, and 0
/// for every other line.
fn places(script: &[Line], old: &[&str], new: &[&str]) -> Vec<usize> {
    let mut places = vec![0; script.len()];
    // The lines of the block of changes being gone over, and the next line of
    // each file.
    let (mut olds, mut news) = (Vec::new(), Vec::new());
    let (mut old_at, mut new_at) = (0, 0);
    for (at, line) in script.iter().chain([&Line::Same]).enumerate() {
        match line {
            Line::Old => {
                olds.push((at, old.get(old_at)));
                old_at += 1;
            }
            Line::New => {
                news.push((at, new.get(new_at)));
                new_at += 1;
            }
            Line::Same => {
                // The first old line with the first new one, and so on.
                for (&(a, old), &(b, new)) in olds.iter().zip(&news) {
                    let same = old.zip(new).map_or(0, |(old, new)| {
                        old.chars()
                            .zip(new.chars())
                            .take_while(|(a, b)| a == b)
                            .count()
                    });
                    places[a] = same;
                    places[b] = same;
                }
                olds.clear();
                news.clear();
                old_at += 1;
                new_at += 1;
            }
        }
    }
    places
}

/// Writes a line as it is shown: at most [`WIDTH`] characters of it, around
/// `place`, with a mark where something was left out, and without the control
/// characters of the file, which must not reach the console.
///
/// Returns whether something was left out.
fn show(out: &mut String, line: &str, place: usize) -> bool {
    let long = line.chars().nth(WIDTH).is_some();
    let start = if long { place.saturating_sub(LEAD) } else { 0 };
    if start > 0 {
        out.push_str("... ");
    }
    let mut chars = line.chars().skip(start);
    out.extend(chars.by_ref().take(WIDTH).map(|c| match c {
        '\t' => c,
        c if c.is_control() => '?',
        c => c,
    }));
    let more = chars.next().is_some();
    if more {
        out.push_str(" ...");
    }
    start > 0 || more
}

/// The changes from `before` to `after`, with some lines around each; empty if
/// the lines are the same. Line ends and a byte order mark are not shown, and
/// of a long line only the part around the change.
pub fn diff(before: &str, after: &str) -> String {
    diff_cut(before, after).0
}

/// [`diff`], and whether a line that changed is shown in part only: then more
/// of that line may differ than can be seen.
pub fn diff_cut(before: &str, after: &str) -> (String, bool) {
    let lines = |text| str::lines(text).collect::<Vec<_>>();
    let old = lines(before.strip_prefix('\u{feff}').unwrap_or(before));
    let new = lines(after.strip_prefix('\u{feff}').unwrap_or(after));
    let script = script(&old, &new);
    let places = places(&script, &old, &new);
    let changes: Vec<usize> = (0..script.len())
        .filter(|&at| script[at] != Line::Same)
        .collect();
    let mut out = String::new();
    let mut cut = false;
    // How many lines of each file came before `done`.
    let (mut done, mut old_at, mut new_at) = (0, 0, 0);
    let mut next = 0;
    while let Some(&first) = changes.get(next) {
        // Changes whose surroundings touch are one hunk.
        let mut last = first;
        while let Some(&change) = changes.get(next)
            && change - last <= 2 * CONTEXT + 1
        {
            last = change;
            next += 1;
        }
        let start = first.saturating_sub(CONTEXT).max(done);
        let end = (last + 1 + CONTEXT).min(script.len());
        // Between hunks all lines are the same.
        old_at += start - done;
        new_at += start - done;
        let hunk = &script[start..end];
        let count = |other| hunk.iter().filter(|&&line| line != other).count();
        let (olds, news) = (count(Line::New), count(Line::Old));
        // A side without lines is named by the line it comes after.
        let number = |at: usize, count: usize| at + usize::from(count > 0);
        // Writing into a `String` cannot fail.
        let _ = writeln!(
            out,
            "@@ -{},{olds} +{},{news} @@",
            number(old_at, olds),
            number(new_at, news)
        );
        for (line, &place) in hunk.iter().zip(&places[start..end]) {
            let (mark, text) = match line {
                Line::Same => (' ', old.get(old_at)),
                Line::Old => ('-', old.get(old_at)),
                Line::New => ('+', new.get(new_at)),
            };
            old_at += usize::from(*line != Line::New);
            new_at += usize::from(*line != Line::Old);
            out.push(mark);
            let part = show(&mut out, text.copied().unwrap_or_default(), place);
            cut |= part && *line != Line::Same;
            out.push('\n');
        }
        done = end;
    }
    (out, cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_files_have_no_diff() {
        assert_eq!(diff("", ""), "");
        assert_eq!(diff("a\nb\n", "a\nb\n"), "");
        assert_eq!(diff("\u{feff}a\r\n", "a\n"), "");
    }

    #[test]
    fn a_new_file_is_all_added() {
        assert_eq!(diff("", "{\n}\n"), "@@ -0,0 +1,2 @@\n+{\n+}\n");
        assert_eq!(diff("a\n", ""), "@@ -1,1 +0,0 @@\n-a\n");
    }

    #[test]
    fn a_change_is_shown_with_the_lines_around_it() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        assert_eq!(
            diff(old, "1\n2\n3\n4\nfive\n6\n7\n8\n9\n"),
            "@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8\n"
        );
        assert_eq!(
            diff(old, "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n"),
            "@@ -7,3 +7,4 @@\n 7\n 8\n 9\n+10\n"
        );
    }

    #[test]
    fn far_apart_changes_are_hunks_of_their_own() {
        let old: Vec<String> = (1..=30).map(|n| n.to_string()).collect();
        let mut new = old.clone();
        new.insert(20, "added".to_owned());
        new.remove(2);
        assert_eq!(
            diff(&old.join("\n"), &new.join("\n")),
            "@@ -1,6 +1,5 @@\n 1\n 2\n-3\n 4\n 5\n 6\n\
             @@ -18,6 +17,7 @@\n 18\n 19\n 20\n+added\n 21\n 22\n 23\n"
        );
    }

    #[test]
    fn the_way_between_two_files_is_the_shortest() {
        assert_eq!(
            diff("a\nb\nc\na\nb\nb\na\n", "c\nb\na\nb\na\nc\n")
                .lines()
                .filter(|line| line.starts_with(['-', '+']))
                .count(),
            5
        );
    }

    #[test]
    fn a_change_too_large_to_search_is_shown_in_full() {
        let old: String = (0..MAX_DISTANCE).map(|n| format!("old {n}\n")).collect();
        let new: String = (0..MAX_DISTANCE).map(|n| format!("new {n}\n")).collect();
        let shown = diff(&old, &new);
        let lines = |mark| shown.lines().filter(|line| line.starts_with(mark)).count();
        assert_eq!((lines('-'), lines('+')), (MAX_DISTANCE, MAX_DISTANCE));
    }

    #[test]
    fn a_change_that_is_not_shown_whole_is_told() {
        let long = "x".repeat(WIDTH + 1);
        // Only lines that change count, and only when something is left out.
        assert!(!diff_cut("a\n", "b\n").1);
        assert!(!diff_cut(&format!("{long}\na\n"), &format!("{long}\nb\n")).1);
        assert!(diff_cut(&format!("a{long}\n"), &format!("b{long}\n")).1);
        assert!(diff_cut("", &format!("{long}\n")).1);
        assert!(diff_cut(&format!("{long}a\n"), &format!("{long}b\n")).1);
    }

    #[test]
    fn a_long_line_is_cut_around_the_change() {
        // Two bytes to each character, so that a cut by bytes would not do.
        let text = |letter: &str, count| letter.repeat(count);
        let (left, right) = (text("ą", 500), text("ę", 500));
        let old = format!("{left}{right}");
        let new = format!("{left}NEW{right}");
        let shown = diff(&old, &new);
        let around = format!("... {}", text("ą", LEAD));
        assert_eq!(
            shown,
            format!(
                "@@ -1,1 +1,1 @@\n-{around}{} ...\n+{around}NEW{} ...\n",
                text("ę", WIDTH - LEAD),
                text("ę", WIDTH - LEAD - 3),
            )
        );
        // At the start and at the end there is nothing to leave out on one side.
        let shown = diff(&format!("a{left}"), &format!("b{left}"));
        let start = text("ą", WIDTH - 1);
        assert_eq!(
            shown,
            format!("@@ -1,1 +1,1 @@\n-a{start} ...\n+b{start} ...\n")
        );
        let shown = diff(&left, &format!("{left}z"));
        let end = format!("... {}", text("ą", LEAD));
        assert_eq!(shown, format!("@@ -1,1 +1,1 @@\n-{end}\n+{end}z\n"));
    }

    #[test]
    fn a_long_line_that_stays_or_has_no_counterpart_shows_its_start() {
        let long = "ż".repeat(WIDTH + 1);
        let fits = "ż".repeat(WIDTH);
        let cut = format!("{fits} ...");
        assert_eq!(
            diff(
                &format!("{long}\n{fits}\n"),
                &format!("{long}\n{fits}\n{long}\n")
            ),
            format!("@@ -1,2 +1,3 @@\n {cut}\n {fits}\n+{cut}\n")
        );
    }

    #[test]
    fn each_changed_line_is_compared_with_the_one_in_its_place() {
        let long = |mark: &str| format!("{}{mark}", "a".repeat(300));
        let longer = |mark: &str| format!("{}{mark}", "b".repeat(400));
        let shown = diff(
            &format!("{}\n{}\n", long("1"), longer("1")),
            &format!("{}\n{}\nnew\n", long("2"), longer("2")),
        );
        let changed: Vec<&str> = shown.lines().skip(1).collect();
        let end = |letter: &str| format!("... {}", letter.repeat(LEAD));
        assert_eq!(changed.len(), 5, "{shown}");
        for (mark, line) in [('-', end("a") + "1"), ('-', end("b") + "1")] {
            assert!(
                changed.contains(&format!("{mark}{line}").as_str()),
                "{shown}"
            );
        }
        for line in [end("a") + "2", end("b") + "2", "new".to_owned()] {
            assert!(changed.contains(&format!("+{line}").as_str()), "{shown}");
        }
    }

    #[test]
    fn control_characters_do_not_reach_the_console() {
        assert_eq!(diff("", "\ta\u{9b}b\u{7f}"), "@@ -0,0 +1,1 @@\n+\ta?b?\n");
    }
}
