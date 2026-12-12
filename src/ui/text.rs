//! Width-based line splitting shared by desktop presentation code.

use std::ops::Range;

/// Fill from the suffix so a tracker's identifying tail stays on the final line.
pub(super) fn tail_ranges(
    text: &str,
    width: f32,
    measure: impl Fn(Range<usize>) -> f32,
) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut end = text.len();
    while end > 0 {
        let mut start = end;
        for (index, _) in text[..end].char_indices().rev() {
            if start < end && measure(index..end) > width {
                break;
            }
            start = index;
        }
        ranges.push(start..end);
        end = start;
    }
    ranges.reverse();
    ranges
}

pub(super) fn firmware_lines(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> String {
    wrap_phrases(&text.replace('.', ".|"), width, measure)
}

pub(super) fn wrap_phrases(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> String {
    let mut rows = Vec::new();
    for sentence in text.split('\n') {
        let mut row = String::new();
        for phrase in sentence.split('|') {
            let start = row.len();
            row.push_str(phrase);
            if measure(&row) <= width {
                continue;
            }
            row.truncate(start);
            if measure(phrase) <= width {
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
                row.push_str(phrase);
            } else {
                for (index, character) in phrase.char_indices() {
                    let start = row.len();
                    row.push(character);
                    if start > 0 && measure(&row) > width {
                        row.truncate(start);
                        let cut = line_carry(&row, &phrase[index..], width, &measure);
                        let carry = row.split_off(cut);
                        rows.push(std::mem::replace(&mut row, carry));
                        row.push(character);
                    }
                }
            }
        }
        rows.push(row);
    }
    rows.join("\n")
}

fn line_carry(row: &str, next: &str, width: f32, measure: &impl Fn(&str) -> f32) -> usize {
    const NO_START: &str = ".、。，．）」』ー…ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮ";
    let serial_char = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let run_start = row.trim_end_matches(serial_char).len();
    let run_end = next.len() - next.trim_start_matches(serial_char).len();
    let mut cut = row.len();
    if (1..row.len()).contains(&run_start)
        && run_end > 0
        && measure(&format!("{}{}", &row[run_start..], &next[..run_end])) <= width
    {
        cut = run_start;
    }
    while row[cut..]
        .chars()
        .chain(next.chars())
        .next()
        .is_some_and(|character| NO_START.contains(character))
    {
        let Some((index, _)) = row[..cut].char_indices().next_back() else {
            break;
        };
        if index == 0 {
            break;
        }
        cut = index;
    }
    let first = next.chars().next().unwrap_or_default();
    if measure(&format!("{}{first}", &row[cut..])) <= width {
        cut
    } else {
        row.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_lines_fill_from_the_tail_and_keep_each_character() {
        for width in [4, 7, 12] {
            let text = "SYNTHETIC-1234567890";
            let ranges = tail_ranges(text, width as f32, |range| range.len() as f32);
            let lines: Vec<_> = ranges.iter().map(|range| &text[range.clone()]).collect();
            assert_eq!(lines.concat(), text);
            assert!(lines.iter().all(|line| line.len() <= width));
            assert!(lines.iter().skip(1).all(|line| line.len() == width));
            assert_eq!(lines.last().unwrap().len(), width);
        }
        assert!(tail_ranges("", 10.0, |_| 0.0).is_empty());
    }

    #[test]
    fn serial_tail_measurement_can_use_different_font_weights() {
        let text = "AAAAA1234";
        let ranges = tail_ranges(text, 8.0, |range| {
            text[range]
                .chars()
                .map(|c| if c.is_ascii_digit() { 2.0 } else { 1.0 })
                .sum()
        });
        assert_eq!(ranges, [0..5, 5..9]);
    }

    #[test]
    fn firmware_prefers_the_period_boundary_and_splits_an_oversize_part() {
        let measure = |text: &str| text.chars().count() as f32;
        assert_eq!(firmware_lines("12.345.6789", 7.0, measure), "12.345.\n6789");
        assert_eq!(
            firmware_lines("12345678.90", 5.0, measure),
            "12345\n678.\n90"
        );
    }

    #[test]
    fn firmware_keeps_periods_with_preceding_digits_at_width_boundaries() {
        let measure = |text: &str| text.chars().count() as f32;
        assert_eq!(firmware_lines("1.2.3000.4", 4.0, measure), "1.2.\n300\n0.4");
        for text in ["1.2.3000.4", "1234.5", "12.345678.90", "1.2345."] {
            for width in 2..=10 {
                let wrapped = firmware_lines(text, width as f32, measure);
                assert_eq!(wrapped.replace('\n', ""), text);
                for line in wrapped.lines() {
                    assert!(measure(line) <= width as f32, "{text}: {wrapped:?}");
                    assert!(!line.starts_with('.'), "{text}: {wrapped:?}");
                }
            }
        }

        let weighted = |text: &str| {
            text.chars()
                .map(|character| if character == '.' { 0.5 } else { 2.0 })
                .sum::<f32>()
        };
        for width in [3.0, 4.5, 8.0] {
            let text = "1.2.3000.4";
            let wrapped = firmware_lines(text, width, weighted);
            assert_eq!(wrapped.replace('\n', ""), text);
            for line in wrapped.lines() {
                assert!(weighted(line) <= width, "{width}: {wrapped:?}");
                assert!(!line.starts_with('.'), "{width}: {wrapped:?}");
            }
        }
    }

    #[test]
    fn oversize_phrases_obey_kinsoku_and_keep_short_serial_runs_whole() {
        let measure = |text: &str| text.chars().count() as f32;
        for text in [
            "日本語、です",
            "胸の高さから、|トラッカー1（…AB-12）の|位置を|確認してください",
        ] {
            let wrapped = wrap_phrases(text, 8.0, measure);
            assert_eq!(wrapped.replace('\n', ""), text.replace('|', ""));
            for line in wrapped.lines() {
                assert!(measure(line) <= 8.0);
                assert!(!line.starts_with(['、', '。', '）', 'ー', '…', 'っ']));
            }
        }
        assert_eq!(
            wrap_phrases("日本語、です", 3.0, measure),
            "日本\n語、で\nす"
        );
        assert_eq!(
            wrap_phrases("故障しました、ABCDの", 9.0, measure),
            "故障しました、\nABCDの"
        );
    }
}
