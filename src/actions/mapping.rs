use super::*;
use std::collections::BTreeSet;

const REFRESH: &str =
    "Check row 1 for unique column names, then refresh columns and review the mapping";
pub(super) const MAX_COLUMNS: usize = 100;

pub(super) fn letter(position: usize) -> String {
    let mut n = position + 1;
    let mut result = String::new();
    while n > 0 {
        n -= 1;
        result.insert(0, char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    result
}

pub(super) fn prepare(
    book: &str,
    tab: &str,
    config: &Value,
    field: impl Fn(&str) -> Result<Value, String>,
    upsert: bool,
    fetch: impl FnOnce(&host::HttpRequest) -> Result<host::HttpResponse, String>,
) -> Result<(Vec<Value>, Option<u32>), String> {
    let mappings = config["columns"]
        .as_array()
        .filter(|list| (1..=MAX_COLUMNS).contains(&list.len()))
        .ok_or("Load columns and map at least one value")?;
    let mut names = BTreeMap::new();
    let mut key_column = None;
    for mapping in mappings {
        let name = mapping["name"].as_str().ok_or(REFRESH)?;
        let pos = mapping["position"]
            .as_u64()
            .filter(|n| *n < MAX_COLUMNS as u64)
            .ok_or(REFRESH)? as usize;
        if name.trim().is_empty()
            || name.contains("{{")
            || name.chars().any(char::is_control)
            || names.insert(pos, name).is_some()
            || !mapping["value"].is_string()
        {
            return Err(REFRESH.into());
        }
        if upsert && mapping["match"] == true && key_column.replace(pos).is_some() {
            return Err("Choose only one column to match on".into());
        }
    }
    if upsert && key_column.is_none() {
        return Err("Choose a column to match on".into());
    }
    let rendered = field("columns")?;
    let mapped = rendered
        .as_array()
        .filter(|v| v.len() == mappings.len())
        .ok_or(REFRESH)?;
    let mut cells = vec![Value::Null; names.last_key_value().unwrap().0 + 1];
    for (mapping, item) in mappings.iter().zip(mapped) {
        let value = &item["value"];
        if value.is_array() || value.is_object() {
            return Err("Map each column to a single value".into());
        }
        if mapping["value"] != "" {
            cells[mapping["position"].as_u64().unwrap() as usize] = value.clone();
        }
    }
    let key = key_column
        .map(|pos| match_key(cells.get(pos)))
        .transpose()?;
    if cells.iter().all(Value::is_null) {
        return Err("Map at least one non-null value".into());
    }

    // One spreadsheets.get reads both ranges. The header uses display text just
    // like discovery; match keys use typed values, independent of formatting.
    let mut url = Url::parse(book).unwrap();
    url.query_pairs_mut()
        .append_pair("ranges", &format!("{tab}!1:1"));
    if let Some(pos) = key_column {
        let col = letter(pos);
        url.query_pairs_mut()
            .append_pair("ranges", &format!("{tab}!{col}2:{col}"));
    }
    url.query_pairs_mut().append_pair(
        "fields",
        "sheets(data(startRow,startColumn,rowData(values(formattedValue,effectiveValue))))",
    );
    let row = indexed_row(url.to_string(), key, || {
        let data = response(fetch(&http("GET", url.into(), None))?, false)?;
        check_grid(&data, &names, key_column)
    })?;
    Ok((cells, row))
}

fn check_grid(
    data: &Value,
    names: &BTreeMap<usize, &str>,
    key_column: Option<usize>,
) -> Result<BTreeMap<String, u32>, String> {
    let grid = data
        .pointer("/sheets/0/data")
        .and_then(Value::as_array)
        .ok_or(REFRESH)?;
    let header = grid.first().ok_or(REFRESH)?;
    if header.get("startRow").is_some_and(|v| v != 0)
        || header.get("startColumn").is_some_and(|v| v != 0)
    {
        return Err(REFRESH.into());
    }
    let values = header
        .pointer("/rowData/0/values")
        .and_then(Value::as_array)
        .ok_or(REFRESH)?;
    let mut seen = BTreeSet::new();
    for cell in values {
        let name = cell["formattedValue"].as_str().ok_or(REFRESH)?;
        if name.trim().is_empty() || !seen.insert(name) {
            return Err(REFRESH.into());
        }
    }
    if names
        .iter()
        .any(|(&i, &name)| values.get(i).is_none_or(|v| v["formattedValue"] != name))
    {
        return Err(REFRESH.into());
    }
    let Some(pos) = key_column else {
        return Ok(BTreeMap::new());
    };
    let keys = grid.get(1).ok_or("Missing match column")?;
    if keys["startRow"] != 1
        || keys.get("startColumn").map_or(Some(0), Value::as_u64) != Some(pos as u64)
    {
        return Err("Unexpected match column".into());
    }
    index_keys(keys.get("rowData"), |row| {
        let Some(value) = row.pointer("/values/0/effectiveValue") else {
            return Ok(String::new());
        };
        match (
            &value["stringValue"],
            &value["numberValue"],
            &value["boolValue"],
        ) {
            (v @ Value::String(_), _, _)
            | (_, v @ Value::Number(_), _)
            | (_, _, v @ Value::Bool(_)) => Ok(cell_text(v)),
            _ => Err("Invalid match value in sheet".into()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_changed_or_ambiguous_headers_and_invalid_keys() {
        let names = BTreeMap::from([(1, "ID")]);
        let mut data = json!({"sheets":[{"data":[{"rowData":[{"values":[
            {"formattedValue":"Name"},{"formattedValue":"ID"}]}]},
            {"startRow":1,"startColumn":1,"rowData":[{},{"values":[{"effectiveValue":{"numberValue":0}}]}]}]}]});
        assert_eq!(check_grid(&data, &names, Some(1)).unwrap()["0"], 3);
        assert!(check_grid(&data, &names, Some(0)).is_err());
        let grid = &mut data["sheets"][0]["data"];
        grid[1]["rowData"][0] = grid[1]["rowData"][1].clone();
        assert!(check_grid(&data, &names, Some(1)).is_err());
        for headers in [["ID", "Name"], ["Name", "Other"], ["ID", "ID"], ["", "ID"]] {
            data["sheets"][0]["data"][0]["rowData"][0]["values"] =
                json!(headers.map(|name| json!({"formattedValue":name})));
            assert!(check_grid(&data, &names, None).is_err());
        }
        assert_eq!(letter(26), "AA");
        assert_eq!(letter(99), "CV");
    }
}
