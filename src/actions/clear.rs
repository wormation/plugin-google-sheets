use super::{Value, column_number, mapping, number};

const MAX_ROW: u32 = 10_000_000;
const MAX_COLUMN: u32 = 18_278; // ZZZ
const INVALID_RANGE: &str =
    "Enter an A1 cell or range on the selected tab, for example B2 or B2:D10";

pub(super) fn target(
    tab: &str,
    config: &Value,
    field: impl Fn(&str) -> Result<Value, String>,
) -> Result<String, String> {
    // Older clear nodes have no mode. Never widen a partial selection to
    // the whole tab if a draft lost its selector.
    let partial_fields = [
        "clearStartRow",
        "clearRowCount",
        "clearStartColumn",
        "clearColumnCount",
        "clearRange",
    ];
    let mode = match config.get("clearMode") {
        None if partial_fields.iter().all(|key| config.get(key).is_none()) => "sheet",
        Some(Value::String(mode)) => mode.as_str(),
        _ => return Err("Choose what to clear".into()),
    };
    let count = |key: &str, label: &str, remaining: u32| {
        if config.get(key).is_none() {
            Ok(1)
        } else {
            number(&field(key)?, label, 1, remaining)
        }
    };
    let range = match mode {
        "sheet" => match config.get("keepFirstRow") {
            None | Some(Value::Bool(false)) => return Ok(tab.into()),
            // values.clear clips oversized ranges to the actual grid.
            Some(Value::Bool(true)) => format!("2:{MAX_ROW}"),
            _ => return Err("Keep First Row must be a boolean".into()),
        },
        "rows" => {
            let start = number(&field("clearStartRow")?, "Start row", 1, MAX_ROW)?;
            let length = count("clearRowCount", "Number of rows", MAX_ROW - start + 1)?;
            format!("{start}:{}", start + length - 1)
        }
        "columns" => {
            let first = field("clearStartColumn")?;
            let letters = first
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_ascii_uppercase();
            let start = column_number(&letters).ok_or("Enter a start column from A to ZZZ")?;
            let length = count(
                "clearColumnCount",
                "Number of columns",
                MAX_COLUMN - start as u32 + 1,
            )?;
            let last = mapping::letter(start + length as usize - 2);
            format!("{letters}:{last}")
        }
        "range" => {
            let value = field("clearRange")?;
            a1(value.as_str().ok_or(INVALID_RANGE)?).ok_or(INVALID_RANGE)?
        }
        _ => return Err("Choose what to clear".into()),
    };
    Ok(format!("{tab}!{range}"))
}

// Accept local A1 references only. The caller supplies the quoted tab name.
fn reference(input: &str) -> Option<(Option<usize>, Option<u32>)> {
    let input = input.strip_prefix('$').unwrap_or(input);
    let digits = input.trim_start_matches(|c: char| c.is_ascii_uppercase());
    let letters = &input[..input.len() - digits.len()];
    let column = if letters.is_empty() {
        None
    } else {
        Some(column_number(letters)?)
    };
    if digits.is_empty() {
        return column.map(|col| (Some(col), None));
    }
    let digits = if column.is_some() {
        digits.strip_prefix('$').unwrap_or(digits)
    } else {
        digits
    };
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let row = digits.parse::<u32>().ok()?;
    (1..=MAX_ROW).contains(&row).then_some((column, Some(row)))
}

fn a1(input: &str) -> Option<String> {
    let range = input.trim().to_ascii_uppercase();
    let (first, last) = range.split_once(':').unwrap_or((&range, &range));
    let (left, top) = reference(first)?;
    let (right, bottom) = reference(last)?;
    if !range.contains(':') && (left.is_none() || top.is_none()) {
        return None;
    }
    if left.is_some() != right.is_some()
        || left > right
        || top.zip(bottom).is_some_and(|(start, end)| start > end)
    {
        return None;
    }
    Some(range.replace('$', ""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_ranges_only() {
        for (input, expected) in [
            (" b2 ", "B2"),
            ("$A$2:$AA$7", "A2:AA7"),
            ("A2:A", "A2:A"),
            ("B:D", "B:D"),
            ("2:5", "2:5"),
            ("ZZZ10000000", "ZZZ10000000"),
        ] {
            assert_eq!(a1(input).as_deref(), Some(expected));
        }
        for input in [
            "",
            "A",
            "1",
            "A0",
            "A10000001",
            "AAAA1",
            "B2:A5",
            "C4:E2",
            "A1:",
            ":A3",
            "A1:2",
            "A1:B2:C3",
            "Other!B1",
            "'Other'!A1",
            "A1,B2",
            "A1/../",
            "A1:clear",
            "A1?x=1",
            "A$B2",
            "A1%21",
            "A1\nB2",
            "R1C1",
        ] {
            assert_eq!(a1(input), None, "{input}");
        }
    }

    #[test]
    fn invalid_targets_never_clear_the_whole_tab() {
        for config in [
            json!({"clearMode":null}),
            json!({"clearMode":"unknown"}),
            json!({"clearRange":"B2"}),
            json!({"clearColumnCount":"2"}),
            json!({"keepFirstRow":"true"}),
            json!({"clearMode":"rows"}),
            json!({"clearMode":"rows","clearStartRow":"0"}),
            json!({"clearMode":"rows","clearStartRow":10000000,"clearRowCount":2}),
            json!({"clearMode":"rows","clearStartRow":3,"clearRowCount":"1.5"}),
            json!({"clearMode":"columns","clearStartColumn":"A1"}),
            json!({"clearMode":"columns","clearStartColumn":"ZZZ","clearColumnCount":2}),
            json!({"clearMode":"columns","clearStartColumn":"A","clearColumnCount":0}),
            json!({"clearMode":"range","clearRange":""}),
        ] {
            assert!(
                target("'Sales'", &config, |k| Ok(config[k].clone())).is_err(),
                "{config}"
            );
        }
    }
}
