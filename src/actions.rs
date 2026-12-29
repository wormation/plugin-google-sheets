use super::*;
use std::cell::RefCell;

mod clear;
mod mapping;

pub const DELETE: &str = "sheets.deleteSpreadsheet";
const DRIVE: &str = "https://www.googleapis.com/drive/v3/files";

pub fn delete_descriptor() -> Descriptor {
    Descriptor {
        kind: DELETE.into(),
        display_name: "Delete spreadsheet".into(),
        category: "Integrations".into(),
        description: "Permanently delete one Google spreadsheet accessible to this Drive app.".into(),
        icon: "plugin:sheets".into(),
        inputs: vec!["main".into()],
        outputs: vec!["main".into()],
        dynamic_outputs: false,
        automatic_retry: false,
        requires: vec![Capability::Batch, Capability::Http, Capability::Expressions],
        config_schema: json!({"fields":[
            {"name":"spreadsheet","label":"Spreadsheet URL or ID","type":"string","expression":true,"required":true,"description":"Paste the link or ID of a spreadsheet accessible to this Drive app. A gid in the link does not limit deletion to one tab."},
            {"name":"confirm","label":"Permanently delete this spreadsheet","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":false,"description":"Deletes every tab. This cannot be undone. Supply exactly one input item."},
            {"name":"useRawData","label":"Raw data (full response)","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":false,"description":"Include HTTP status, headers and body in the result."}
        ]}).to_string(),
    }
}

#[derive(Clone, Copy)]
pub enum Action {
    Values(&'static str),
    CreateSpreadsheet,
    DeleteSpreadsheet,
    CreateSheet,
    DeleteSheet,
    DeleteDimension,
    Clear,
    Update,
    Upsert,
    MappedAppend,
}

fn http(method: &str, url: String, data: Option<Value>) -> host::HttpRequest {
    host::HttpRequest {
        method: method.into(),
        url,
        headers: if data.is_some() {
            vec![("content-type".into(), "application/json".into())]
        } else {
            vec![]
        },
        body: data.map(|body| body.to_string().into_bytes()),
        timeout_ms: 30_000,
        max_response_bytes: 2 * 1024 * 1024,
    }
}

fn values_url(book: &str, range: &str) -> String {
    let mut url = Url::parse(book).unwrap();
    url.path_segments_mut().unwrap().push("values").push(range);
    url.into()
}

fn number(value: &Value, label: &str, min: u32, max: u32) -> Result<u32, String> {
    text(value)
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("{label} must be a whole number from {min} to {max}"))
}

fn title(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .ok_or_else(|| "Enter a nonempty title or tab name".into())
}

fn header_cells(input: &Value) -> Result<Vec<Value>, String> {
    let names = match input {
        Value::String(text) if text.trim().is_empty() => return Ok(vec![]),
        Value::String(text) => text
            .lines()
            .take(mapping::MAX_COLUMNS + 1)
            .collect::<Vec<_>>(),
        Value::Array(values) => values
            .iter()
            .take(mapping::MAX_COLUMNS + 1)
            .map(|v| v.as_str().ok_or("Each column header must be text"))
            .collect::<Result<_, _>>()?,
        _ => return Err("Enter one column header per line or map a list of names".into()),
    };
    if names.len() > mapping::MAX_COLUMNS {
        return Err("Enter at most 100 column headers".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut cells = Vec::with_capacity(names.len());
    // Discovery returns each header as both label and value in a 32 KiB page.
    let mut encoded_size = 0;
    for name in names {
        let name = name.trim();
        if name.is_empty()
            || name.contains("{{")
            || name.chars().any(char::is_control)
            || name.len() > 512
            || !seen.insert(name)
        {
            return Err("Use unique, nonempty column headers of at most 512 bytes without control characters or template markers".into());
        }
        encoded_size += serde_json::to_string(name).unwrap().len();
        if encoded_size > 14 * 1024 {
            return Err("Shorten the column names so they fit in one column lookup".into());
        }
        cells.push(json!({"userEnteredValue":{"stringValue":name}}));
    }
    Ok(cells)
}

fn create_sheet(run_id: &str, title: &str, cells: Vec<Value>) -> Value {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut properties = json!({"title":title});
    if cells.is_empty() {
        return json!({"requests":[{"addSheet":{"properties":properties}}]});
    }
    // Both changes must reference the same tab in one atomic batch. Google
    // rejects the entire batch if the chosen ID already exists.
    let mut hasher = DefaultHasher::new();
    (run_id, title).hash(&mut hasher);
    let id = 1 + hasher.finish() % i32::MAX as u64;
    properties["sheetId"] = json!(id);
    if cells.len() > 26 {
        properties["gridProperties"] = json!({"columnCount":cells.len(),"rowCount":1000});
    }
    json!({"requests":[
        {"addSheet":{"properties":properties}},
        {"updateCells":{
            "start":{"sheetId":id,"rowIndex":0,"columnIndex":0},
            "rows":[{"values":cells}],"fields":"userEnteredValue"
        }}
    ]})
}

pub fn created_sheet(mut data: Value) -> Result<Value, String> {
    let properties = data
        .pointer("/replies/0/addSheet/properties")
        .filter(|p| p["sheetId"].is_u64() && p["title"].is_string())
        .ok_or("Missing new sheet details. Check the spreadsheet before retrying.")?;
    let grid = &properties["gridProperties"];
    // Keep the original reply for expressions saved before these shortcuts.
    let fields = [
        ("sheetId", properties["sheetId"].clone()),
        ("title", properties["title"].clone()),
        ("columnCount", grid["columnCount"].clone()),
        ("rowCount", grid["rowCount"].clone()),
    ];
    for (name, value) in fields {
        if !value.is_null() {
            data[name] = value;
        }
    }
    Ok(data)
}

fn row_values(value: Value) -> Result<Vec<Value>, String> {
    let value = match value {
        Value::String(s) => serde_json::from_str(&s).map_err(|_| "Invalid row JSON")?,
        v => v,
    };
    match value {
        Value::Array(cells)
            if (1..=18_278).contains(&cells.len())
                && cells.iter().all(|v| !v.is_array() && !v.is_object()) =>
        {
            Ok(cells)
        }
        _ => Err("Enter a nonempty JSON array of cell values".into()),
    }
}

impl Action {
    pub fn parse(kind: &str, config: &Value, batch: &BatchWindow) -> Result<Self, String> {
        let action = if kind == DELETE {
            if batch.total != 1 {
                return Err("Delete spreadsheet requires one input item".into());
            }
            Self::DeleteSpreadsheet
        } else {
            match config.get("operation").and_then(Value::as_str) {
                None if config.get("operation").is_none() => Self::Values(validate(config)?),
                Some("read") => Self::Values(validate(config)?),
                Some(op @ ("append" | "upsert" | "update")) => {
                    if batch.offset == 0 {
                        INDEX.replace(None);
                    }
                    if config
                        .get("mappingMode")
                        .is_some_and(|v| v != "columns" && v != "json")
                    {
                        return Err("Choose a mapping mode".into());
                    }
                    let mapped = config["mappingMode"] == "columns";
                    if mapped
                        && config["baseUrl"]
                            .as_str()
                            .unwrap_or(BASE)
                            .trim_end_matches('/')
                            != BASE
                    {
                        return Err("Use https://sheets.googleapis.com for Sheets".into());
                    }
                    match op {
                        "append" if mapped => Self::MappedAppend,
                        "append" => Self::Values(validate(config)?),
                        "update" => Self::Update,
                        _ => Self::Upsert,
                    }
                }
                Some("createSpreadsheet") => Self::CreateSpreadsheet,
                Some("createSheet") => Self::CreateSheet,
                Some("deleteSheet") => Self::DeleteSheet,
                Some("deleteDimension") => Self::DeleteDimension,
                Some("clear") => Self::Clear,
                _ => return Err("Select a supported operation".into()),
            }
        };
        let confirmation = match action {
            Self::Clear => Some("confirmClear"),
            Self::DeleteSheet => Some("confirmDeleteSheet"),
            Self::DeleteDimension => Some("confirmDeleteDimension"),
            Self::DeleteSpreadsheet => Some("confirm"),
            _ => None,
        };
        if confirmation.is_some_and(|field| config[field] != true) {
            return Err("Confirm clearing or deleting data before running".into());
        }
        Ok(action)
    }

    pub fn prepare(
        self,
        config: &Value,
        run_id: &str,
        field: impl Fn(&str) -> Result<Value, String>,
        fetch: impl FnOnce(&host::HttpRequest) -> Result<host::HttpResponse, String>,
    ) -> Result<Prepared, String> {
        if let Self::Values(method) = self {
            return request(method, config, field);
        }
        Ok(Prepared {
            http: self.write(config, run_id, field, fetch)?,
            range: String::new(),
            filters: vec![],
        })
    }

    fn write(
        self,
        config: &Value,
        run_id: &str,
        field: impl Fn(&str) -> Result<Value, String>,
        fetch: impl FnOnce(&host::HttpRequest) -> Result<host::HttpResponse, String>,
    ) -> Result<host::HttpRequest, String> {
        let base = format!("{BASE}/v4/spreadsheets");
        if matches!(self, Self::CreateSpreadsheet) {
            return Ok(http(
                "POST",
                base,
                Some(json!({"properties":{"title":title(&field("title")?)?}})),
            ));
        }
        let input = field("spreadsheet")?;
        let id = spreadsheet_id(input.as_str().ok_or("Enter a spreadsheet URL or ID")?)?;
        if id.len() > 256
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("Invalid spreadsheet ID".into());
        }
        let book = format!("{base}/{id}");
        let batch = |change: Value| {
            http(
                "POST",
                format!("{book}:batchUpdate"),
                Some(json!({"requests":[change]})),
            )
        };
        match self {
            Self::Values(_) | Self::CreateSpreadsheet => unreachable!(),
            Self::DeleteSpreadsheet => {
                let url = format!("{DRIVE}/{id}");
                let metadata = response(
                    fetch(&http("GET", format!("{url}?fields=id,mimeType"), None))?,
                    false,
                )?;
                if metadata["id"] != id
                    || metadata["mimeType"] != "application/vnd.google-apps.spreadsheet"
                {
                    return Err("The Drive file is not the selected Google spreadsheet".into());
                }
                Ok(http("DELETE", url, None))
            }
            Self::CreateSheet => {
                let name = field("title")?;
                let title = title(&name)?;
                let cells = if config.get("columnHeaders").is_some() {
                    header_cells(&field("columnHeaders")?)?
                } else {
                    vec![]
                };
                Ok(http(
                    "POST",
                    format!("{book}:batchUpdate"),
                    Some(create_sheet(run_id, title, cells)),
                ))
            }
            Self::DeleteSheet | Self::DeleteDimension => {
                let gid = number(&field("sheetId")?, "Sheet ID", 0, i32::MAX as u32)?;
                if matches!(self, Self::DeleteSheet) {
                    return Ok(batch(json!({"deleteSheet":{"sheetId":gid}})));
                }
                let (dimension, max) = match config.get("dimension") {
                    None => ("ROWS", 10_000_000),
                    Some(v) if v == "ROWS" => ("ROWS", 10_000_000),
                    Some(v) if v == "COLUMNS" => ("COLUMNS", 18_278),
                    _ => return Err("Choose rows or columns".into()),
                };
                let start = number(&field("start")?, "First position", 1, max)? - 1;
                let count = if config.get("count").is_some() {
                    number(&field("count")?, "Count", 1, max - start)?
                } else {
                    1
                };
                Ok(batch(
                    json!({"deleteDimension":{"range":{"sheetId":gid,"dimension":dimension,
                    "startIndex":start,"endIndex":start+count}}}),
                ))
            }
            Self::Clear | Self::Update | Self::Upsert | Self::MappedAppend => {
                let tab = format!("'{}'", title(&field("tab")?)?.replace('\'', "''"));
                if matches!(self, Self::Clear) {
                    let target = clear::target(&tab, config, field)?;
                    return Ok(http(
                        "POST",
                        values_url(&book, &format!("{target}:clear")),
                        Some(json!({})),
                    ));
                }
                let mapped = config["mappingMode"] == "columns";
                let target = if matches!(self, Self::Update) {
                    // Mapped writes depend on row 1 remaining the header.
                    let first = if mapped { 2 } else { 1 };
                    Some(number(
                        &field("rowNumber")?,
                        "Row number",
                        first,
                        10_000_000,
                    )?)
                } else {
                    None
                };
                let (cells, row) = if mapped {
                    let (cells, matched) = mapping::prepare(
                        &book,
                        &tab,
                        config,
                        field,
                        matches!(self, Self::Upsert),
                        fetch,
                    )?;
                    (cells, target.or(matched))
                } else {
                    let cells = row_values(field("row")?)?;
                    let row = if matches!(self, Self::Upsert) {
                        match_row(&book, &tab, config, &cells, fetch)?
                    } else {
                        target
                    };
                    (cells, row)
                };
                let (method, range) = match row {
                    Some(n) => ("PUT", format!("{tab}!A{n}")),
                    None => ("POST", format!("{tab}:append")),
                };
                Ok(http(
                    method,
                    format!("{}?valueInputOption=RAW", values_url(&book, &range)),
                    Some(json!({"values":[cells]})),
                ))
            }
        }
    }
}

// Protocol 0.3 allows one extra request in the first window. Retain only the
// key column and row positions, never the sheet or responses, across windows.
struct Index {
    url: String,
    rows: BTreeMap<String, u32>,
}
thread_local! {
    static INDEX: RefCell<Option<Result<Index, String>>> = const { RefCell::new(None) };
}

fn column_number(column: &str) -> Option<usize> {
    if !(1..=3).contains(&column.len()) || !column.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some(
        column
            .bytes()
            .fold(0usize, |n, b| n * 26 + usize::from(b - b'A' + 1)),
    )
}

fn match_row(
    book: &str,
    tab: &str,
    config: &Value,
    cells: &[Value],
    fetch: impl FnOnce(&host::HttpRequest) -> Result<host::HttpResponse, String>,
) -> Result<Option<u32>, String> {
    let column = match config.get("keyColumn") {
        None => "A".to_owned(),
        Some(v) => v.as_str().unwrap_or_default().trim().to_ascii_uppercase(),
    };
    let col = column_number(&column).ok_or("Enter a match column from A to ZZZ")?;
    let key = match_key(cells.get(col - 1))?;
    let url = values_url(book, &format!("{tab}!{column}2:{column}"));
    indexed_row(url.clone(), Some(key), || {
        let req = http(
            "GET",
            format!("{url}?valueRenderOption=UNFORMATTED_VALUE"),
            None,
        );
        let data = response(fetch(&req)?, false)?;
        if data["majorDimension"] != "ROWS"
            || data["range"].as_str().is_none_or(|r| first_row(r) != 2)
        {
            return Err("Expected a sheet key column starting at row 2".into());
        }
        index_keys(data.get("values"), |row| {
            let row = row.as_array().ok_or("Invalid key row")?;
            Ok(row.first().map(cell_text).unwrap_or_default())
        })
    })
}

fn match_key(cell: Option<&Value>) -> Result<String, String> {
    let key = cell.map(cell_text).unwrap_or_default();
    if key.trim().is_empty() || key.len() > 256 {
        return Err("Supply a nonempty match value of at most 256 bytes".into());
    }
    Ok(key)
}

fn index_keys(
    values: Option<&Value>,
    key: impl Fn(&Value) -> Result<String, String>,
) -> Result<BTreeMap<String, u32>, String> {
    let mut rows = BTreeMap::new();
    if let Some(values) = values {
        let values = values.as_array().ok_or("Invalid key column")?;
        if values.len() > MAX_ITEMS {
            return Err("Match column exceeds 100,000 rows".into());
        }
        for (i, row) in values.iter().enumerate() {
            let k = key(row)?;
            if !k.is_empty() && rows.insert(k, i as u32 + 2).is_some() {
                return Err("Match column contains duplicate keys".into());
            }
        }
    }
    Ok(rows)
}

fn indexed_row(
    url: String,
    key: Option<String>,
    load: impl FnOnce() -> Result<BTreeMap<String, u32>, String>,
) -> Result<Option<u32>, String> {
    INDEX.with_borrow_mut(|state| {
        let index = state
            .get_or_insert_with(|| {
                Ok(Index {
                    url: url.clone(),
                    rows: load()?,
                })
            })
            .as_mut()
            .map_err(|e| e.clone())?;
        if index.url != url {
            return Err("Use one spreadsheet and tab per run".into());
        }
        let Some(key) = key else { return Ok(None) };
        match index.rows.insert(key, 0) {
            Some(0) => Err("Duplicate match value in this run".into()),
            row => Ok(row),
        }
    })
}
