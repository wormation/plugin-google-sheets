#![recursion_limit = "256"] // The Sheets form contains many conditional fields in json!.

use serde::de::{Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::BTreeMap;
use url::Url;
use wormation_plugin_sdk::guest_v3::{self as api, *};

mod actions;
mod triggers;

const KIND: &str = "sheets.values";
const BASE: &str = "https://sheets.googleapis.com";
const LIMIT: u32 = 10 * 1024 * 1024;
const MAX_ITEMS: usize = 100_000;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const ITEM_LIMIT: &str = "Sheets output exceeds 100,000 items";
struct Sheets;

impl api::exports::wormation::node::node::Guest for Sheets {
    fn descriptors() -> Vec<Descriptor> {
        let mut nodes = vec![Descriptor{kind:KIND.into(),display_name:"Google Sheets".into(),category:"Integrations".into(),
            description:"Manage spreadsheets, sheets, rows and columns.".into(),
            icon:"plugin:sheets".into(),inputs:vec!["main".into()],outputs:vec!["main".into()],
            dynamic_outputs:false,automatic_retry:false,requires:vec![Capability::Batch,Capability::Http,Capability::Expressions],
            config_schema:json!({"httpAlternative":true,"httpBodyMiB":10,"lookups":{"tab":{
                "path":"/v4/spreadsheets/{spreadsheet}","query":{"fields":{"value":"sheets(properties(title))"}},
                "items":"/sheets","label":["/properties/title"],"value":"/properties/title"
            },"sheetId":{
                "path":"/v4/spreadsheets/{spreadsheet}","query":{"fields":{"value":"sheets(properties(title,sheetId))"}},
                "items":"/sheets","label":["/properties/title"],"value":"/properties/sheetId"
            },"columns":{
                "path":"/v4/spreadsheets/{spreadsheet}",
                "query":{"ranges":{"a1Header":"tab"},"fields":{"value":"sheets(data(rowData(values(formattedValue))))"}},
                "items":"/sheets/0/data/0/rowData/0/values","label":["/formattedValue"],"value":"/formattedValue"
            }},"fields":[
                {"name":"operation","label":"Operation","type":"select","default":"read","options":[
                    {"value":"read","label":"Get row(s) in sheet"},
                    {"value":"append","label":"Append row in sheet"},
                    {"value":"upsert","label":"Append or update row in sheet"},
                    {"value":"update","label":"Update row in sheet"},
                    {"value":"clear","label":"Clear sheet"},
                    {"value":"createSheet","label":"Create sheet"},
                    {"value":"deleteSheet","label":"Delete sheet"},
                    {"value":"deleteDimension","label":"Delete rows or columns from sheet"},
                    {"value":"createSpreadsheet","label":"Create spreadsheet"}
                ],"runtimeExpression":false},
                {"name":"spreadsheet","label":"Spreadsheet URL or ID","type":"string","expression":true,"required":true,"showIf":{"operation":["read","append","upsert","update","clear","createSheet","deleteSheet","deleteDimension"]},"placeholder":"https://docs.google.com/spreadsheets/d/…/edit","description":"Paste a link or ID to search tabs. If you map the spreadsheet, also enter or map the tab. The link’s gid is ignored."},
                {"name":"title","label":"Title","type":"string","expression":true,"required":true,"showIf":{"operation":["createSheet","createSpreadsheet"]}},
                {"name":"columnHeaders","label":"Column headers","type":"text","expression":true,"showIf":{"operation":["createSheet"]},"placeholder":"ID\nCustomer\nQuantity","description":"Optional. Enter one unique name per line, up to 100. Headers start at A1. Leave empty to create a blank tab."},
                {"name":"tab","label":"Sheet tab","type":"string","expression":true,"showIf":{"operation":["read","append","clear","update","upsert"]},"description":"Choose a tab by name. Required for clear, update and append or update. A link’s gid does not select a tab."},
                {"name":"rowNumber","label":"Row number","type":"string","expression":true,"required":true,"showIf":{"operation":["update"]},"placeholder":"{{ $json.row_number }}","description":"Enter the sheet row number or map it from a previous step. Column mapping uses row 1 for headers."},
                {"name":"mappingMode","label":"Mapping mode","type":"select","runtimeExpression":false,"default":"json","initial":"columns","showIf":{"operation":["append","upsert","update"]},"options":[{"value":"columns","label":"Map each column manually"},{"value":"json","label":"JSON (advanced)"}]},
                {"name":"columns","label":"Values to send","type":"keyValue","widget":"columnMapping","templateKeyValues":true,"expression":true,"required":true,"matchOperation":"upsert","showIf":{"operation":["append","upsert","update"],"mappingMode":["columns"]},"description":"Use unique headers in row 1. Leave a field blank to skip that cell."},
                {"name":"range","label":"A1 range","type":"string","expression":true,"showIf":{"operation":["read","append"]},"hideIf":{"operation":["append"],"mappingMode":["columns"]},"placeholder":"A1:D100","description":"Include column names in the range. For a read, leave blank to use the whole selected tab. JSON append requires a range."},
                {"name":"sheetId","label":"Sheet ID (gid)","type":"string","required":true,"expression":true,"showIf":{"operation":["deleteSheet","deleteDimension"]},"description":"Choose a tab by name to store its numeric ID, or enter or map the gid from its URL. Zero is valid. Check the tab again if you change spreadsheets."},
                {"name":"dimension","label":"Delete","type":"select","default":"ROWS","options":[{"value":"ROWS","label":"Rows"},{"value":"COLUMNS","label":"Columns"}],"runtimeExpression":false,"showIf":{"operation":["deleteDimension"]}},
                {"name":"start","label":"First row or column (1-based)","type":"string","expression":true,"required":true,"showIf":{"operation":["deleteDimension"]},"description":"Enter 1 for row 1 or column A, 2 for row 2 or column B, and so on."},
                {"name":"count","label":"Number to delete","type":"string","default":"1","expression":true,"showIf":{"operation":["deleteDimension"]}},
                {"name":"keyColumn","label":"Match column","type":"string","runtimeExpression":false,"default":"A","showIf":{"operation":["upsert"],"mappingMode":["json"]},"description":"Column letter. Match the value in this position in the new row. Row 1 contains headers. Use one tab and unique keys per run."},
                {"name":"row","label":"Row values (JSON)","type":"code","expression":true,"required":true,"showIf":{"operation":["update","upsert"],"mappingMode":["json"]},"description":"Enter an array starting in column A, for example [\"ID-7\",\"Alice\",2]. Null skips a cell."},
                {"name":"clearMode","label":"Clear","type":"select","runtimeExpression":false,"default":"sheet","showIf":{"operation":["clear"]},"options":[{"value":"sheet","label":"Whole Sheet"},{"value":"rows","label":"Specific Rows"},{"value":"columns","label":"Specific Columns"},{"value":"range","label":"Specific Range"}]},
                {"name":"keepFirstRow","label":"Keep First Row","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":false,"showIf":{"operation":["clear"],"clearMode":["sheet"]},"description":"Preserve row 1 and clear all rows below it."},
                {"name":"clearStartRow","label":"Start Row Number","type":"string","expression":true,"required":true,"placeholder":"2","showIf":{"operation":["clear"],"clearMode":["rows"]},"description":"Row numbers start at 1."},
                {"name":"clearRowCount","label":"Number of Rows to Clear","type":"string","expression":true,"required":true,"default":"1","showIf":{"operation":["clear"],"clearMode":["rows"]}},
                {"name":"clearStartColumn","label":"Start Column","type":"string","expression":true,"required":true,"placeholder":"B","showIf":{"operation":["clear"],"clearMode":["columns"]},"description":"Enter column letters, for example B or AA."},
                {"name":"clearColumnCount","label":"Number of Columns to Clear","type":"string","expression":true,"required":true,"default":"1","showIf":{"operation":["clear"],"clearMode":["columns"]}},
                {"name":"clearRange","label":"Range (A1 notation)","type":"string","expression":true,"required":true,"placeholder":"B2:D10","showIf":{"operation":["clear"],"clearMode":["range"]},"description":"Enter a cell or range on the selected tab, without the tab name."},
                {"name":"confirmClear","label":"Confirm clearing the selected cells","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":false,"confirmationFor":"clearMode","showIf":{"operation":["clear"]},"description":"Clears values and formulas, including any selected headers. Formatting and cell positions stay unchanged."},
                {"name":"confirmDeleteSheet","label":"Delete this entire tab","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":false,"showIf":{"operation":["deleteSheet"]}},
                {"name":"confirmDeleteDimension","label":"Delete the selected rows or columns","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":false,"showIf":{"operation":["deleteDimension"]},"description":"Later cells move up or left. Check the starting position and count."},
                {"name":"combineRows","label":"Combine rows into one item","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":true,"initial":false,"showIf":{"operation":["read"]},"description":"Keep the complete range in one item, including the first row."},
                {"name":"useHeaderRow","label":"Use first row as column names","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":true,"showIf":{"operation":["read"],"combineRows":["false"],"useRawData":["false"]},"description":"Each data row includes a field per column. Turn off to return every row as a values array."},
                {"name":"filters","label":"Filters","type":"keyValue","widget":"columnFilters","templateKeyValues":true,"expression":true,"showIf":row_fields(),"description":"Enter a column name and the exact value to match. Leave empty to return all rows."},
                {"name":"combineFilters","label":"Combine filters","type":"select","runtimeExpression":false,"default":"and","showIf":row_fields(),"options":[{"value":"and","label":"AND"},{"value":"or","label":"OR"}]},
                {"name":"headerRow","label":"Header row","type":"number","runtimeExpression":false,"optionGroup":"Data location on sheet","placeholder":"First row of the range","showIf":row_fields(),"description":"Use sheet row numbers, starting at 1."},
                {"name":"firstDataRow","label":"First data row","type":"number","runtimeExpression":false,"optionGroup":"Data location on sheet","placeholder":"Row after the header","showIf":row_fields()},
                {"name":"valueRenderOption","label":"General formatting","type":"select","runtimeExpression":false,"optionGroup":"Output formatting","default":"UNFORMATTED_VALUE","showIf":row_fields(),"options":[{"value":"UNFORMATTED_VALUE","label":"Values (unformatted)"},{"value":"FORMATTED_VALUE","label":"Values (formatted)"},{"value":"FORMULA","label":"Formulas"}]},
                {"name":"dateTimeRenderOption","label":"Date formatting","type":"select","runtimeExpression":false,"optionGroup":"Output formatting","default":"FORMATTED_STRING","showIf":row_fields(),"options":[{"value":"FORMATTED_STRING","label":"Formatted text"},{"value":"SERIAL_NUMBER","label":"Serial number"}],"description":"Google always displays dates as text with formatted values."},
                {"name":"includeRowNumber","label":"Include row number","type":"boolean","widget":"checkbox","runtimeExpression":false,"optionGroup":"Output formatting","default":false,"showIf":row_fields(),"description":"Add the original sheet row as row_number. A column named row_number becomes row_number_2."},
                {"name":"matches","label":"Return","type":"select","runtimeExpression":false,"optionGroup":"When filter has multiple matches","default":"first","showIf":row_fields(),"options":[{"value":"first","label":"First matching row"},{"value":"all","label":"All matching rows"}]},
                {"name":"body","label":"Rows (JSON)","type":"code","expression":true,"default":"{}","showIf":{"operation":["append"],"mappingMode":["json"]},"description":"Example: {\"values\":[[\"Alice\",2],[\"Bob\",3]]}"},
                {"name":"query","label":"Additional query parameters","type":"keyValue","templateKeyValues":true,"expression":true,"showIf":{"operation":["read","append"]},"hideIf":{"operation":["append"],"mappingMode":["columns"]},"description":"Enter one Sheets API name and value per row. On reads, valueRenderOption = FORMATTED_VALUE overrides formatting to return displayed text. On JSON append, valueInputOption = USER_ENTERED lets Sheets parse numbers and formulas. Leave empty for defaults."},
                {"name":"useRawData","label":"Raw data (full response)","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":false,"description":"Return the HTTP status, headers and body together instead of mapping individual rows."}
            ]}).to_string()}, actions::delete_descriptor()];
        nodes.extend(triggers::descriptors());
        nodes
    }
    fn output_ports(_: String, _: String) -> Vec<String> {
        vec!["main".into()]
    }
    fn execute(kind: String, ctx: Context) -> Result<NodeResult, NodeError> {
        if ctx.resumed {
            return Err(NodeError::Config(
                "Expected a fresh Sheets invocation".into(),
            ));
        }
        if !matches!(kind.as_str(), KIND | actions::DELETE) {
            return triggers::execute(&kind, ctx);
        }
        run_window(
            &kind,
            ctx,
            |field, source| {
                serde_json::from_str(&host::render(field, source)?)
                    .map_err(|_| format!("Invalid {field}"))
            },
            |req, _| host::http_fetch(req),
        )
    }
}
api::export_v3!(Sheets with_types_in api);

fn row_fields() -> Value {
    json!({"operation":["read"],"combineRows":["false"],"useHeaderRow":["true"],"useRawData":["false"]})
}

// Protocol 0.3 runs all windows of one invocation on a fresh component instance.
thread_local! {
    static BUDGET: Cell<Budget> = const { Cell::new(Budget::NEW) };
}

#[derive(Clone, Copy)]
struct Budget {
    items: usize,
    bytes: usize,
}

impl Budget {
    const NEW: Self = Self { items: 0, bytes: 2 }; // [] around the serialized main port

    fn emit(
        &mut self,
        body: Value,
        source: &Source,
        rows: &mut Vec<Outcome>,
    ) -> Result<(), NodeError> {
        let values = match body {
            Value::Array(values) => values,
            Value::Null => vec![json!({})],
            value => vec![value],
        };
        if values.len() > MAX_ITEMS - self.items {
            return Err(NodeError::Execution(ITEM_LIMIT.into()));
        }
        for value in values {
            let item = if value.is_object() {
                value.to_string()
            } else {
                format!(r#"{{"value":{value}}}"#)
            };
            let size = item.len() + usize::from(self.items != 0);
            if size > MAX_BYTES - self.bytes {
                return Err(NodeError::Execution("Sheets output exceeds 16 MiB".into()));
            }
            self.items += 1;
            self.bytes += size;
            rows.push(Outcome::Item(OutputItem {
                port: "main".into(),
                item,
                origin: Some(source.clone()),
            }));
        }
        Ok(())
    }
}

// A 10 MiB flat array can exhaust guest memory even before expansion.
// Count without allocating elements when the wire length could exceed the cap.
fn oversized_array(bytes: &[u8], remaining: usize) -> bool {
    if bytes.len() < 2 * remaining + 3 || !bytes.trim_ascii_start().starts_with(b"[") {
        return false;
    }
    struct Count<'a>(&'a mut usize, usize);
    impl<'de> Visitor<'de> for Count<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a JSON array")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while *self.0 <= self.1 && seq.next_element::<IgnoredAny>()?.is_some() {
                *self.0 += 1;
            }
            Ok(())
        }
    }
    let mut count = 0;
    // The regular parser reports malformed JSON. This pass can stop early.
    let _ =
        serde_json::Deserializer::from_slice(bytes).deserialize_seq(Count(&mut count, remaining));
    count > remaining
}

fn run_window(
    kind: &str,
    ctx: Context,
    render: impl Fn(&str, &Source) -> Result<Value, String>,
    mut fetch: impl FnMut(&host::HttpRequest, &Source) -> Result<host::HttpResponse, String>,
) -> Result<NodeResult, NodeError> {
    let batch = ctx
        .batch
        .ok_or_else(|| NodeError::Config("Expected a batch window".into()))?;
    let config: Value = serde_json::from_str(&ctx.config)
        .map_err(|_| NodeError::Config("Invalid configuration".into()))?;
    let action = actions::Action::parse(kind, &config, &batch).map_err(NodeError::Config)?;
    let read = matches!(action, actions::Action::Values("GET"));
    if read {
        for key in ["combineRows", "useHeaderRow"] {
            if config.get(key).is_some_and(|v| !v.is_boolean()) {
                return Err(NodeError::Config(format!("{key} must be a boolean")));
            }
        }
    }
    let raw = match config.get("useRawData") {
        None => false,
        Some(Value::Bool(flag)) => *flag,
        _ => return Err(NodeError::Config("useRawData must be a boolean".into())),
    };
    let mut budget = if batch.offset == 0 {
        Budget::NEW
    } else {
        BUDGET.get()
    };
    let mut rows = Vec::new();
    for port in ctx.inputs.iter().filter(|p| p.port == "main") {
        let items: Vec<IgnoredAny> = serde_json::from_str(&port.items)
            .map_err(|_| NodeError::Config("Invalid input".into()))?;
        for index in 0..items.len() {
            let source = Source {
                port: port.port.clone(),
                index: batch.offset + index as u32,
            };
            let field = |key: &str| render(key, &source);
            let reply = action
                .prepare(&config, &ctx.run_id, field, |req| fetch(req, &source))
                .and_then(|req| Ok((fetch(&req.http, &source)?, req.range, req.filters)));
            if !raw
                && let Ok((reply, _, _)) = &reply
                && (200..300).contains(&reply.status)
                && oversized_array(&reply.body, MAX_ITEMS - budget.items)
            {
                return Err(NodeError::Execution(ITEM_LIMIT.into()));
            }
            let result = reply.and_then(|(reply, range, filters)| {
                let mut data = response(reply, raw)?;
                if !raw && matches!(action, actions::Action::CreateSheet) {
                    data = actions::created_sheet(data)?;
                }
                Ok((data, range, filters))
            });
            let result = match result {
                Ok((data, range, filters)) if !raw && read && config["combineRows"] == false => {
                    split_rows(data, &config, &range, filters)
                }
                Ok((data, _, _)) => {
                    budget.emit(data, &source, &mut rows)?;
                    continue;
                }
                Err(message) => Err(message),
            };
            match result {
                Ok(items) => {
                    for item in items {
                        budget.emit(item, &source, &mut rows)?;
                    }
                }
                Err(message) => {
                    rows.push(Outcome::Failure(ItemError {
                        origin: source,
                        message,
                    }));
                    if !ctx.collect_item_errors {
                        return Ok(NodeResult::Output(rows));
                    }
                }
            }
        }
    }
    BUDGET.set(budget);
    Ok(NodeResult::Output(rows))
}

fn validate(config: &Value) -> Result<&'static str, String> {
    // Older drafts saved the fixed endpoint as a form field.
    if config["baseUrl"]
        .as_str()
        .unwrap_or(BASE)
        .trim_end_matches('/')
        != BASE
    {
        return Err("Use https://sheets.googleapis.com for Sheets".into());
    }
    if config["spreadsheet"].as_str().is_none_or(str::is_empty) {
        return Err("fill in `spreadsheet`".into());
    }
    let method = match config["operation"].as_str().unwrap_or("read") {
        "read" => "GET",
        "append" => "POST",
        _ => return Err("select a supported operation".into()),
    };
    if config.get("range").is_some_and(|range| !range.is_string()) {
        return Err("A1 range must be text".into());
    }
    if config["range"].as_str().is_none_or(str::is_empty)
        && (method == "POST" || config["tab"].as_str().is_none_or(str::is_empty))
    {
        return Err("Enter an A1 range or select a tab to read".into());
    }
    if method == "GET" && header_mode(config) {
        if config
            .get("includeRowNumber")
            .is_some_and(|v| !v.is_boolean())
        {
            return Err("includeRowNumber must be a boolean".into());
        }
        for (field, allowed) in [
            ("combineFilters", &["and", "or"][..]),
            ("matches", &["first", "all"][..]),
            (
                "valueRenderOption",
                &["UNFORMATTED_VALUE", "FORMATTED_VALUE", "FORMULA"][..],
            ),
            (
                "dateTimeRenderOption",
                &["FORMATTED_STRING", "SERIAL_NUMBER"][..],
            ),
        ] {
            if let Some(value) = config.get(field)
                && !value.as_str().is_some_and(|s| allowed.contains(&s))
            {
                return Err(format!("Invalid {field}"));
            }
        }
        for field in ["headerRow", "firstDataRow"] {
            if !config[field].is_null()
                && !config[field]
                    .as_u64()
                    .is_some_and(|n| (1..=10_000_000).contains(&n))
            {
                return Err(format!("{field} must be a positive sheet row number"));
            }
        }
        if config["firstDataRow"]
            .as_u64()
            .is_some_and(|n| n <= config["headerRow"].as_u64().unwrap_or(1))
        {
            return Err("First data row must follow the header row".into());
        }
    }
    Ok(method)
}

fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn header_mode(config: &Value) -> bool {
    config["combineRows"] == false
        && config["useHeaderRow"] != false
        && config["useRawData"] != true
}

fn first_row(range: &str) -> usize {
    // The resolved ValueRange can include a quoted tab name containing '!'.
    let start = range
        .rsplit('!')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default();
    start
        .trim_start_matches(|c: char| c.is_ascii_alphabetic() || c == '$')
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=10_000_000).contains(n))
        .unwrap_or(1) as usize
}

fn cell_text(cell: &Value) -> String {
    match cell {
        Value::Number(n) if n.is_f64() => n.as_f64().unwrap().to_string(),
        _ => text(cell),
    }
}

fn column_names(header: &[Value], width: usize, include_row_number: bool) -> Vec<String> {
    let mut used = BTreeMap::new();
    if include_row_number {
        used.insert("row_number".to_owned(), 1_usize);
    }
    (0..width)
        .map(|i| {
            let mut name = header.get(i).map(cell_text).unwrap_or_default();
            if name.trim().is_empty() {
                name = format!("col_{}", i + 1);
            }
            let mut key = name.clone();
            if let Some(mut counter) = used.get(&name).copied() {
                loop {
                    counter += 1;
                    key = format!("{name}_{counter}");
                    if !used.contains_key(&key) {
                        break;
                    }
                }
                used.insert(name, counter);
            }
            used.insert(key.clone(), 1);
            key
        })
        .collect()
}

type Filters = Vec<(String, String)>;

fn split_rows(
    mut data: Value,
    config: &Value,
    range: &str,
    filters: Filters,
) -> Result<impl Iterator<Item = Value> + use<>, String> {
    if data["majorDimension"] == "COLUMNS" {
        return Err("Choose ROWS or enable Combine rows for column-major responses".into());
    }
    let start = first_row(data["range"].as_str().unwrap_or(range));
    let rows = data
        .as_object_mut()
        .ok_or("Expected a Sheets ValueRange")?
        .remove("values")
        .unwrap_or_else(|| json!([]));
    let Value::Array(values) = rows else {
        return Err("Invalid Sheets values".into());
    };
    let headers = header_mode(config);
    if values.len().saturating_sub(usize::from(headers)) > MAX_ITEMS {
        return Err(ITEM_LIMIT.into());
    }
    let (names, skip) = if headers {
        let header = config["headerRow"].as_u64().map_or(start, |n| n as usize);
        let first = config["firstDataRow"]
            .as_u64()
            .map_or(header + 1, |n| n as usize);
        if header < start || first <= header {
            return Err("Include the header in the range and start data after it".into());
        }
        (values.get(header - start), first - start)
    } else {
        (None, 0)
    };
    let mut width = 0;
    for row in names.into_iter().chain(values.iter().skip(skip)) {
        width = width.max(row.as_array().ok_or("Invalid Sheets row")?.len());
    }
    if headers && width > 18_278 {
        return Err("Too many Sheets columns".into());
    }
    let include_row_number = config["includeRowNumber"] == true;
    let keys =
        names.map(|header| column_names(header.as_array().unwrap(), width, include_row_number));
    let rows = values.into_iter().enumerate().skip(skip);
    let mut comparisons = Vec::new();
    if let Some(keys) = &keys {
        for (name, value) in filters {
            let index = keys
                .iter()
                .position(|key| key == &name)
                .ok_or("Filter column was not found in the header row")?;
            comparisons.push((index, value));
        }
    }
    let any = config["combineFilters"] == "or";
    let limit = if !comparisons.is_empty() && config["matches"] != "all" {
        1
    } else {
        MAX_ITEMS
    };
    // Expand one row at a time so repeated headers count against the output
    // budget before the next row is allocated.
    Ok(rows
        .filter_map(move |(offset, row)| {
            let Some(keys) = &keys else {
                let mut item = Value::Null;
                item["values"] = row;
                return Some(item);
            };
            let Value::Array(cells) = row else {
                unreachable!()
            };
            if cells.iter().all(|cell| cell.is_null() || cell == "") {
                return None;
            }
            if !comparisons.is_empty() {
                let mut tests = comparisons.iter().map(|(i, expected)| {
                    cells.get(*i).map_or_else(String::new, cell_text) == *expected
                });
                let matched = if any {
                    tests.any(|v| v)
                } else {
                    tests.all(|v| v)
                };
                if !matched {
                    return None;
                }
            }
            let mut item = json!({});
            if include_row_number {
                item["row_number"] = (start + offset).into();
            }
            let mut cells = cells.into_iter();
            for key in keys {
                item[key] = cells.next().unwrap_or_else(|| Value::String(String::new()));
            }
            Some(item)
        })
        .take(limit))
}

fn spreadsheet_id(value: &str) -> Result<&str, String> {
    let value = value.trim();
    if let Some(path) = value.strip_prefix("https://docs.google.com/spreadsheets/d/") {
        let id = path.split(['/', '?', '#']).next().unwrap_or_default();
        if !id.is_empty()
            && id.len() <= 256
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Ok(id);
        }
    } else if !value.contains("://") && !matches!(value, "" | "." | "..") {
        return Ok(value);
    }
    Err("Enter a spreadsheet ID or a Google Sheets URL".into())
}

struct Prepared {
    http: host::HttpRequest,
    range: String,
    filters: Filters,
}

fn filter_pairs(value: Value) -> Result<Filters, String> {
    let pairs = value.as_array().ok_or("Expected column filters")?;
    pairs
        .iter()
        .map(|pair| {
            let name = cell_text(&pair["name"]);
            if name.trim().is_empty()
                || pair["name"].is_object()
                || pair["name"].is_array()
                || pair.get("value").is_none()
                || pair["value"].is_object()
                || pair["value"].is_array()
            {
                return Err("Each filter needs a column and a single value".into());
            }
            Ok((name, cell_text(&pair["value"])))
        })
        .collect()
}

fn request(
    method: &str,
    config: &Value,
    render: impl Fn(&str) -> Result<Value, String>,
) -> Result<Prepared, String> {
    let mut url = Url::parse(BASE).unwrap();
    let mut range = if config.get("range").is_some() {
        text(&render("range")?)
    } else {
        String::new()
    };
    {
        let mut path = url.path_segments_mut().unwrap();
        path.pop_if_empty().push("v4").push("spreadsheets");
        path.push(spreadsheet_id(&text(&render("spreadsheet")?))?)
            .push("values");
        let whole_tab = method == "GET" && config["range"].as_str().unwrap_or_default().is_empty();
        if (!whole_tab && range.trim().is_empty()) || matches!(range.trim(), "." | "..") {
            return Err("API path segments cannot be empty or dot segments".into());
        }
        if config.get("tab").is_some() {
            let tab = text(&render("tab")?);
            if !tab.is_empty() {
                if range.contains('!') || tab.chars().any(char::is_control) {
                    return Err("When a tab is set, enter a local A1 range such as A1:D100".into());
                }
                let tab = format!("'{}'", tab.replace('\'', "''"));
                range = if whole_tab {
                    tab
                } else {
                    format!("{tab}!{range}")
                };
            }
        }
        if range.is_empty() {
            return Err("Select a tab or enter an A1 range".into());
        }
        if method == "POST" {
            range.push_str(":append");
        }
        path.push(&range);
    }
    if let Some(raw) = config["query"].as_array() {
        let rendered = render("query")?;
        let pairs = rendered
            .as_array()
            .filter(|a| a.len() == raw.len())
            .ok_or("Invalid query pairs")?;
        for (original, pair) in raw.iter().zip(pairs) {
            if original["name"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
            {
                url.query_pairs_mut()
                    .append_pair(&text(&pair["name"]), &text(&pair["value"]));
            }
        }
    }
    let mut filters = Vec::new();
    if method == "GET" && header_mode(config) {
        for (field, default) in [
            ("valueRenderOption", "UNFORMATTED_VALUE"),
            ("dateTimeRenderOption", "FORMATTED_STRING"),
        ] {
            if !url.query_pairs().any(|(name, _)| name == field) {
                url.query_pairs_mut()
                    .append_pair(field, config[field].as_str().unwrap_or(default));
            }
        }
        if config.get("filters").is_some() {
            filters = filter_pairs(render("filters")?)?;
        }
    }
    if method == "POST"
        && !config["query"]
            .as_array()
            .is_some_and(|pairs| pairs.iter().any(|pair| pair["name"] == "valueInputOption"))
    {
        url.query_pairs_mut().append_pair("valueInputOption", "RAW");
    }
    let mut req = host::HttpRequest {
        url: url.into(),
        method: method.into(),
        headers: vec![],
        body: None,
        timeout_ms: 30000,
        max_response_bytes: LIMIT,
    };
    if method == "POST" {
        let raw = if config["body"].is_string() {
            text(&render("body")?)
        } else {
            "{}".into()
        };
        let value: Value = if raw.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&raw).map_err(|_| "body is not valid JSON")?
        };
        req.body = Some(value.to_string().into_bytes());
        req.headers
            .push(("content-type".into(), "application/json".into()));
    }
    Ok(Prepared {
        http: req,
        range,
        filters,
    })
}

fn response(reply: host::HttpResponse, raw: bool) -> Result<Value, String> {
    // Error bodies may echo submitted cells, even for an invalid request.
    match reply.status {
        200..=299 => {}
        400 => return Err("Google rejected the request (400). Check the tab name, range and input values.".into()),
        401 => return Err("Sheets rejected the credential (401). Reconnect the account before retrying.".into()),
        403 => return Err("Google denied the request (403). Check spreadsheet sharing, app access and the account's permissions.".into()),
        404 => return Err("Google could not find the spreadsheet (404). Check the ID and sharing settings.".into()),
        429 => return Err("Google rate limit reached (429). Wait for quota to reset and check any writes before retrying.".into()),
        500..=599 => return Err(format!("Google service error ({}). Check any writes before retrying.", reply.status)),
        status => return Err(format!("Google request failed with status {status}.")),
    }
    let body: Value = if reply.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&reply.body).map_err(|_| "response is not valid JSON")?
    };
    if !raw {
        return Ok(body);
    }
    let mut headers = std::collections::BTreeMap::<String, String>::new();
    for (name, value) in reply.headers {
        headers
            .entry(name)
            .and_modify(|previous| {
                previous.push_str(", ");
                previous.push_str(&value);
            })
            .or_insert(value);
    }
    let mut envelope = json!({"status":reply.status,"headers":headers});
    envelope["body"] = body;
    Ok(envelope)
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::exports::wormation::node::node::Guest;

    fn window(
        ctx: Context,
        mut fetch: impl FnMut(&str, &Value, &Source) -> Result<host::HttpResponse, String>,
    ) -> Result<NodeResult, NodeError> {
        let config: Value = serde_json::from_str(&ctx.config).unwrap();
        run_window(
            KIND,
            ctx,
            |key, _| Ok(config[key].clone()),
            |req, source| fetch(&req.method, &config, source),
        )
    }

    fn context(offset: u32, count: usize, config: Value) -> Context {
        let mut settings = json!({"spreadsheet":"book","range":"A1:C2"});
        settings
            .as_object_mut()
            .unwrap()
            .extend(config.as_object().unwrap().clone());
        Context {
            run_id: "run".into(),
            node_id: "read".into(),
            config: settings.to_string(),
            batch: Some(BatchWindow { offset, total: 18 }),
            inputs: vec![PortItems {
                port: "main".into(),
                items: Value::Array(vec![json!({}); count]).to_string(),
            }],
            resumed: false,
            collect_item_errors: false,
        }
    }

    fn reply(body: &[u8]) -> host::HttpResponse {
        host::HttpResponse {
            status: 200,
            headers: vec![("x".into(), "a".into()), ("x".into(), "b".into())],
            body: body.to_vec(),
        }
    }

    fn outputs(result: NodeResult) -> Vec<(u32, Result<Value, String>)> {
        let NodeResult::Output(rows) = result else {
            panic!("unexpected suspension")
        };
        rows.into_iter()
            .map(|row| {
                let (source, value) = match row {
                    Outcome::Item(item) => {
                        assert_eq!(item.port, "main");
                        (
                            item.origin.unwrap(),
                            Ok(serde_json::from_str(&item.item).unwrap()),
                        )
                    }
                    Outcome::Failure(error) => (error.origin, Err(error.message)),
                };
                assert_eq!(source.port, "main");
                (source.index, value)
            })
            .collect()
    }

    #[test]
    fn destructive_actions_require_their_own_confirmation() {
        let batch = BatchWindow {
            offset: 0,
            total: 1,
        };
        for operation in [
            "clear",
            "deleteSheet",
            "deleteDimension",
            "deleteSpreadsheet",
        ] {
            let config = json!({"operation":operation,"confirm":"true"});
            assert!(actions::Action::parse(KIND, &config, &batch).is_err());
        }
        let stale = json!({"operation":"deleteSheet","confirmClear":true});
        assert!(actions::Action::parse(KIND, &stale, &batch).is_err());
        assert!(actions::Action::parse(actions::DELETE, &stale, &batch).is_err());
        let mut ctx = context(0, 1, json!({"confirm":true}));
        ctx.batch = Some(batch);
        let result = run_window(
            actions::DELETE,
            ctx,
            |_, _| Ok(json!("book")),
            |req, _| {
                assert_eq!(req.method, "GET");
                Ok(reply(br#"{"id":"book","mimeType":"text/plain"}"#))
            },
        )
        .unwrap();
        assert!(outputs(result)[0].1.is_err());
    }

    #[test]
    fn create_sheet_rejects_unmappable_headers_before_writing() {
        for headers in [
            json!("Name\n \nID"),
            json!("Name\n Name "),
            json!(["ID", 5]),
            json!([""]),
            json!(["{{ field }}"]),
            json!("A\tB"),
            json!(42),
            json!("X".repeat(513)),
            json!((0..101).map(|i| i.to_string()).collect::<Vec<_>>()),
            json!(
                (0..100)
                    .map(|i| format!("{}-{i}", "x".repeat(170)))
                    .collect::<Vec<_>>()
            ),
        ] {
            let config = json!({"operation":"createSheet","title":"Test","columnHeaders":headers});
            let result =
                window(context(0, 1, config), |_, _, _| panic!("unexpected write")).unwrap();
            assert!(outputs(result)[0].1.is_err());
        }
    }

    #[test]
    fn create_sheet_expands_grid_and_does_not_retry_incomplete_responses() {
        let names = (0..100).map(|i| format!("Column {i}")).collect::<Vec<_>>();
        let config = json!({"operation":"createSheet","spreadsheet":"book","title":"Wide","columnHeaders":names});
        let mut writes = 0;
        let result = run_window(
            KIND,
            context(0, 1, config.clone()),
            |key, _| Ok(config[key].clone()),
            |req, _| {
                writes += 1;
                let body: Value = serde_json::from_slice(req.body.as_ref().unwrap()).unwrap();
                let props = &body["requests"][0]["addSheet"]["properties"];
                assert_eq!(props["gridProperties"]["columnCount"], 100);
                let update = &body["requests"][1]["updateCells"];
                assert_eq!(update["start"]["sheetId"], props["sheetId"]);
                assert_eq!(
                    update["rows"][0]["values"][99]["userEnteredValue"]["stringValue"],
                    "Column 99"
                );
                Ok(reply(br#"{"replies":[]}"#))
            },
        )
        .unwrap();
        assert_eq!(writes, 1);
        assert!(
            outputs(result)[0]
                .1
                .as_ref()
                .unwrap_err()
                .contains("before retrying")
        );
    }

    #[test]
    fn invalid_targets_and_rows_never_send_a_write() {
        for cfg in [
            json!({"operation":"deleteDimension","sheetId":"0","start":"0","confirmDeleteDimension":true}),
            json!({"operation":"deleteSheet","sheetId":"-1","confirmDeleteSheet":true}),
            json!({"operation":"clear","tab":"","confirmClear":true}),
            json!({"operation":"update","tab":"T","rowNumber":1,"row":[{}]}),
            json!({"operation":"update","tab":"T","rowNumber":"0","row":[1]}),
            json!({"operation":"upsert","tab":"T","keyColumn":"A!B","row":[1]}),
            json!({"operation":"upsert","tab":"T","row":[""]}),
            json!({"operation":"createSheet","title":"  "}),
        ] {
            let result =
                window(context(0, 1, cfg), |_, _, _| panic!("sent invalid request")).unwrap();
            assert!(outputs(result)[0].1.is_err());
        }
    }

    #[test]
    fn upsert_rejects_duplicate_keys_and_skips_duplicate_writes() {
        let config = json!({"operation":"upsert","tab":"Team","row":["a",true]});
        let duplicate = window(context(0, 1, config.clone()), |method, _, _| {
            assert_eq!(method, "GET");
            Ok(reply(
                br#"{"range":"Team!A2:A3","majorDimension":"ROWS","values":[["a"],["a"]]}"#,
            ))
        })
        .unwrap();
        assert!(outputs(duplicate)[0].1.is_err());
        let mut calls = vec![];
        let result = window(context(0, 2, config), |method, _, _| {
            calls.push(method.to_owned());
            Ok(reply(br#"{"range":"Team!A2:A3","majorDimension":"ROWS"}"#))
        })
        .unwrap();
        assert_eq!(calls, ["GET", "POST"]);
        let rows = outputs(result);
        assert!(rows[0].1.is_ok() && rows[1].1.is_err());
    }

    #[test]
    fn sdk_accepts_all_node_forms_and_declared_lookups() {
        for descriptor in Sheets::descriptors() {
            let schema = serde_json::from_str(&descriptor.config_schema).unwrap();
            wormation_plugin_sdk::forms::schema(schema)
                .unwrap_or_else(|error| panic!("{}: {error}", descriptor.kind));
        }
    }

    #[test]
    fn static_output_control_rejects_invalid_values_before_dispatch() {
        let descriptor = Sheets::descriptors().remove(0);
        let schema: Value = serde_json::from_str(&descriptor.config_schema).unwrap();
        assert_eq!(
            schema["fields"].as_array().unwrap().last().unwrap().clone(),
            json!({
                "name":"useRawData","type":"boolean","widget":"checkbox",
                "label":"Raw data (full response)","default":false,"runtimeExpression":false,
                "description":"Return the HTTP status, headers and body together instead of mapping individual rows."
            })
        );
        for flag in [
            json!(null),
            json!("false"),
            json!("{{ true }}"),
            json!(1),
            json!([]),
            json!({}),
        ] {
            let result = window(context(0, 1, json!({"useRawData": flag})), |_, _, _| {
                panic!("dispatched")
            });
            assert!(matches!(result, Err(NodeError::Config(msg)) if msg.contains("useRawData")));
        }
    }

    #[test]
    fn response_contract_with_and_without_metadata() {
        for (body, expected) in [
            (
                r#"{"id":7,"body":"note","headers":[],"status":"open"}"#,
                json!([{"id":7,"body":"note","headers":[],"status":"open"}]),
            ),
            (
                r#"{"items":[1,2],"next":"p"}"#,
                json!([{"items":[1,2],"next":"p"}]),
            ),
            (
                r#"[{"id":1},2,null,[3],2]"#,
                json!([{"id":1},{"value":2},{"value":null},{"value":[3]},{"value":2}]),
            ),
            ("[]", json!([])),
            ("null", json!([{}])),
            ("", json!([{}])),
            ("false", json!([{"value":false}])),
            (r#""ok""#, json!([{"value":"ok"}])),
            (r#""""#, json!([{"value":""}])),
            (
                r#"{"values":[["Alice",2,true],["Bob",3.5,false]]}"#,
                json!([{"values":[["Alice",2,true],["Bob",3.5,false]]}]),
            ),
            (r#"{"range":"A1:C2"}"#, json!([{"range":"A1:C2"}])),
            (
                r#"{"updates":{"updatedRows":2},"tableRange":"A1:C2"}"#,
                json!([{"updates":{"updatedRows":2},"tableRange":"A1:C2"}]),
            ),
        ] {
            for config in [
                json!({}),
                json!({"useRawData":false}),
                json!({"useRawData":true}),
            ] {
                let mut calls = 0;
                let result = window(context(0, 1, config.clone()), |_, _, _| {
                    calls += 1;
                    Ok(reply(body.as_bytes()))
                })
                .unwrap();
                assert_eq!(calls, 1);
                let want = if config["useRawData"] == true {
                    let parsed = if body.is_empty() {
                        Value::Null
                    } else {
                        serde_json::from_str(body).unwrap()
                    };
                    json!([{"status":200,"headers":{"x":"a, b"},"body":parsed}])
                } else {
                    expected.clone()
                };
                assert_eq!(
                    outputs(result),
                    want.as_array()
                        .unwrap()
                        .iter()
                        .map(|v| (0, Ok(v.clone())))
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn empty_first_and_mixed_second_keep_global_origins() {
        let mut calls = vec![];
        let result = window(context(15, 2, json!({})), |_, _, source| {
            calls.push(source.index);
            Ok(reply(if source.index == 15 {
                b"[]"
            } else {
                br#"[{"n":1},2]"#
            }))
        })
        .unwrap();
        assert_eq!(calls, [15, 16]);
        assert_eq!(
            outputs(result),
            [(16, Ok(json!({"n":1}))), (16, Ok(json!({"value":2})))]
        );
    }

    #[test]
    fn failures_keep_origins_and_stop_or_collect_without_retry() {
        for raw in [true, false] {
            for collect in [true, false] {
                let mut ctx = context(15, 2, json!({"operation":"append","useRawData":raw}));
                ctx.collect_item_errors = collect;
                let mut calls = vec![];
                let result = window(ctx, |method, _, source| {
                    assert_eq!(method, "POST");
                    calls.push(source.index);
                    if source.index == 15 {
                        Err("lost acknowledgement".into())
                    } else {
                        Ok(reply(b"{}"))
                    }
                })
                .unwrap();
                let rows = outputs(result);
                assert_eq!(rows[0], (15, Err("lost acknowledgement".into())));
                if collect {
                    assert_eq!(calls, [15, 16]);
                    assert_eq!(rows[1].0, 16);
                    assert!(rows[1].1.is_ok());
                } else {
                    assert_eq!(calls, [15]);
                    assert_eq!(rows.len(), 1);
                }
            }
            assert!(
                response(reply(b"not-json"), raw)
                    .unwrap_err()
                    .contains("JSON")
            );
            let denied = host::HttpResponse {
                status: 403,
                ..reply(b"{}")
            };
            assert!(response(denied, raw).unwrap_err().contains("403"));
        }
    }

    #[test]
    fn item_limit_spans_windows_and_fails_before_expansion() {
        let result = window(context(0, 15, json!({})), |_, _, _| Ok(reply(b"{}"))).unwrap();
        assert_eq!(outputs(result).len(), 15);
        let list = format!("[{}0]", "0,".repeat(MAX_ITEMS - 15));
        let mut calls = 0;
        let result = window(context(15, 2, json!({})), |_, _, _| {
            calls += 1;
            Ok(reply(list.as_bytes()))
        });
        assert!(matches!(result, Err(NodeError::Execution(msg)) if msg == ITEM_LIMIT));
        assert_eq!(calls, 1);
        assert!(!oversized_array(list.as_bytes(), MAX_ITEMS));
        assert!(oversized_array(b" \n[[],null,{},[1,2]]", 3));
        assert!(!oversized_array(b" \n[[],null,{},[1,2]]", 4));
        assert!(window(context(0, 1, json!({})), |_, _, _| Ok(reply(b"{}"))).is_ok());
    }

    #[test]
    fn byte_limit_counts_escaped_utf8_wrappers_delimiters_and_commas_across_windows() {
        let value = json!("é\n\"");
        let row = json!({"value":value});
        let first = window(context(0, 15, json!({})), |_, _, _| {
            Ok(reply(value.to_string().as_bytes()))
        })
        .unwrap();
        assert_eq!(outputs(first).len(), 15);
        let used = Value::Array(vec![row; 15]).to_string().len();
        assert_eq!(BUDGET.get().bytes, used);
        // Fill the rest with two responses below the 10 MiB transport cap.
        // Each {"x":"..."} adds eight bytes plus its leading comma.
        let payload = MAX_BYTES - used - 18;
        let second = window(context(15, 2, json!({})), |_, _, source| {
            let len = if source.index == 15 {
                payload / 2
            } else {
                payload - payload / 2
            };
            Ok(reply(
                format!(r#"{{"x":"{}"}}"#, "x".repeat(len)).as_bytes(),
            ))
        });
        assert!(second.is_ok());
        assert_eq!(BUDGET.get().bytes, MAX_BYTES);
        let result = window(context(17, 1, json!({})), |_, _, _| Ok(reply(b"{}")));
        assert!(matches!(result, Err(NodeError::Execution(msg)) if msg.contains("16 MiB")));
    }

    fn build(config: Value) -> Result<host::HttpRequest, String> {
        Ok(request(validate(&config)?, &config, |key| Ok(config[key].clone()))?.http)
    }

    #[test]
    fn service_errors_do_not_echo_cells() {
        for (status, hint) in [
            (400, "range"),
            (401, "Reconnect"),
            (403, "sharing"),
            (404, "ID"),
            (409, "status"),
            (429, "quota"),
            (503, "writes"),
        ] {
            let mut denied = reply(b"private data");
            denied.status = status;
            let error = response(denied, false).unwrap_err();
            assert!(
                error.contains(&status.to_string())
                    && error.contains(hint)
                    && !error.contains("private data")
            );
        }
    }

    #[test]
    fn sheet_links_tab_quoting_and_row_origins() {
        let mut cfg = json!({"spreadsheet":"https://docs.google.com/spreadsheets/d/book_1/edit?gid=7","tab":"Sam's Q1","range":"B2:D8"});
        assert!(
            build(cfg.clone())
                .unwrap()
                .url
                .ends_with("/book_1/values/'Sam''s%20Q1'!B2:D8")
        );
        cfg["range"] = json!("Another!A1");
        assert!(build(cfg).is_err());
        assert!(spreadsheet_id("https://example.net/spreadsheets/d/abc").is_err());
        assert_eq!(
            split_rows(
                json!({"range":"A1"}),
                &json!({"combineRows":false}),
                "",
                vec![]
            )
            .unwrap()
            .count(),
            0
        );
        let result = window(
            context(0, 2, json!({"combineRows":false,"useHeaderRow":false})),
            |_, _, source| {
                Ok(reply(if source.index == 0 {
                    br#"{}"#
                } else {
                    br#"{"values":[["a",3],[true]]}"#
                }))
            },
        )
        .unwrap();
        assert_eq!(
            outputs(result),
            vec![
                (1, Ok(json!({"values":["a",3]}))),
                (1, Ok(json!({"values":[true]})))
            ]
        );
    }

    #[test]
    fn first_row_names_columns_and_preserves_numbers_and_origins() {
        let config = json!({"combineRows":false,"range":"A1:B3"});
        let result = window(context(0, 2, config), |_, _, source| {
            Ok(reply(if source.index == 0 {
                br#"{"values":[["a",1]]}"#
            } else {
                br#"{"range":"Sheet1!A1:B3","values":[["a",1],["b",2],["c",3]]}"#
            }))
        })
        .unwrap();
        assert_eq!(
            outputs(result),
            vec![
                (1, Ok(json!({"1":2,"a":"b"}))),
                (1, Ok(json!({"1":3,"a":"c"}))),
            ]
        );
    }

    #[test]
    fn row_number_is_a_regular_column_unless_metadata_is_enabled() {
        let data = json!({"values":[["row_number","name"],["001","Ada"]]});
        for config in [
            json!({"combineRows":false}),
            json!({"combineRows":false,"includeRowNumber":false}),
        ] {
            let filters = vec![("row_number".into(), "001".into())];
            let rows = split_rows(data.clone(), &config, "", filters).unwrap();
            assert_eq!(
                rows.collect::<Vec<_>>(),
                [json!({"row_number":"001","name":"Ada"})]
            );
        }
    }

    #[test]
    fn sparse_rows_keep_absolute_positions_and_unique_keys() {
        let config = json!({"combineRows":false,"includeRowNumber":true});
        let data = json!({"range":"'Team! data'!$C$7:I11","values":[
            ["row_number","x","x","",1.0,"x_2"], [],
            ["001",false,0,42,"02",true,"extra"], ["",""], ["last"]
        ]});
        let items: Vec<_> = split_rows(data, &config, "", vec![]).unwrap().collect();
        assert_eq!(
            items,
            vec![
                json!({"row_number":9,"row_number_2":"001","x":false,"x_2":0,"col_4":42,"1":"02","x_2_2":true,"col_7":"extra"}),
                json!({"row_number":11,"row_number_2":"last","x":"","x_2":"","col_4":"","1":"","x_2_2":"","col_7":""}),
            ]
        );
        assert_eq!(first_row("A:B"), 1);
        assert_eq!(first_row("Transactions!34:51"), 34);
        assert!(split_rows(json!({"values":[["ok"],[1],42]}), &config, "", vec![]).is_err());
        assert!(split_rows(json!({"majorDimension":"COLUMNS"}), &config, "", vec![]).is_err());
    }

    #[test]
    fn use_typed_cells_only_for_header_reads_and_respect_explicit_options() {
        let mut config = json!({"spreadsheet":"id","range":"A1:B3","combineRows":false});
        assert!(build(config.clone()).unwrap().url.ends_with(
            "?valueRenderOption=UNFORMATTED_VALUE&dateTimeRenderOption=FORMATTED_STRING"
        ));
        for (key, value) in [
            ("useRawData", true),
            ("combineRows", true),
            ("useHeaderRow", false),
        ] {
            let mut other = config.clone();
            other[key] = json!(value);
            assert!(!build(other).unwrap().url.contains("valueRenderOption"));
        }
        config["query"] = json!([{"name":"valueRenderOption","value":"FORMATTED_VALUE"}]);
        assert!(
            build(config).unwrap().url.ends_with(
                "?valueRenderOption=FORMATTED_VALUE&dateTimeRenderOption=FORMATTED_STRING"
            )
        );
        let invalid = window(context(0, 1, json!({"useHeaderRow":"false"})), |_, _, _| {
            panic!("dispatched")
        });
        assert!(matches!(invalid, Err(NodeError::Config(_))));
    }

    #[test]
    fn filters_match_typed_cells_before_limit_and_preserve_sheet_positions() {
        let body = br#"{"range":"Tab!C4:D11","values":[["title"],["Team","Score"],["skip"],["A",2.0],[],["B",2],["A",1],["A",2]]}"#;
        let mut config = json!({"combineRows":false,"includeRowNumber":true,"headerRow":5,"firstDataRow":7,
            "filters":[{"name":"Team","value":"A"},{"name":"Score","value":"2"}]});
        let run = |config| {
            let result = window(context(0, 2, config), |_, _, _| Ok(reply(body))).unwrap();
            outputs(result)
                .into_iter()
                .map(|(i, row)| (i, row.unwrap()["row_number"].as_u64().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(run(config.clone()), [(0, 7), (1, 7)]);
        config["matches"] = json!("all");
        assert_eq!(run(config.clone()), [(0, 7), (0, 11), (1, 7), (1, 11)]);
        config["combineFilters"] = json!("or");
        assert_eq!(
            run(config.clone()),
            [
                (0, 7),
                (0, 9),
                (0, 10),
                (0, 11),
                (1, 7),
                (1, 9),
                (1, 10),
                (1, 11)
            ]
        );
        config["filters"] = json!([{"name":"Team","value":"a"}]);
        assert!(run(config.clone()).is_empty());
        config["filters"] = json!([{"name":"Missing","value":""}]);
        let result = window(context(0, 1, config), |_, _, _| Ok(reply(body))).unwrap();
        assert!(outputs(result)[0].1.is_err());
    }

    #[test]
    fn formatting_whole_tab_and_invalid_options() {
        let config = json!({"spreadsheet":"id","tab":"Sam's Q1","combineRows":false,
            "valueRenderOption":"FORMULA","dateTimeRenderOption":"SERIAL_NUMBER"});
        assert!(build(config.clone()).unwrap().url.ends_with(
            "/values/'Sam''s%20Q1'?valueRenderOption=FORMULA&dateTimeRenderOption=SERIAL_NUMBER"
        ));
        let mut custom = config.clone();
        custom["query"] = json!([{"name":"dateTimeRenderOption","value":"FORMATTED_STRING"}]);
        assert!(
            build(custom)
                .unwrap()
                .url
                .ends_with("?dateTimeRenderOption=FORMATTED_STRING&valueRenderOption=FORMULA")
        );
        for (field, invalid) in [
            ("includeRowNumber", json!("false")),
            ("headerRow", json!(0)),
            ("firstDataRow", json!(1.5)),
            ("firstDataRow", json!(1)),
            ("combineFilters", json!("xor")),
            ("matches", json!("last")),
            ("filters", json!([{"name":"","value":1}])),
            ("filters", json!("bad")),
            ("valueRenderOption", json!("raw")),
            ("dateTimeRenderOption", json!("bad")),
            ("operation", json!("append")),
            ("range", json!(false)),
            ("range", json!("..")),
        ] {
            let mut bad = config.clone();
            bad[field] = invalid;
            assert!(build(bad).is_err(), "{field}");
        }
    }

    #[test]
    fn read_encodes_each_segment() {
        let req = build(json!({"spreadsheet":"a/b","range":"'My #1'!A1:C2"})).unwrap();
        assert_eq!(
            req.url,
            "https://sheets.googleapis.com/v4/spreadsheets/a%2Fb/values/'My%20%231'!A1:C2"
        );
        assert!(req.body.is_none());
        for range in ["", ".", ".."] {
            assert!(build(json!({"spreadsheet":"id","range":range})).is_err());
        }
        assert!(
            build(json!({"spreadsheet":"id","range":"A1","baseUrl":"https://other.invalid"}))
                .is_err()
        );
    }

    #[test]
    fn append_defaults_only_when_absent() {
        let mut config = json!({"operation":"append","spreadsheet":"id","range":"A:B"});
        let req = build(config.clone()).unwrap();
        assert!(req.url.ends_with("/values/A:B:append?valueInputOption=RAW"));
        assert_eq!(req.body.unwrap(), b"{}");
        config["query"] =
            json!([{"name":"valueInputOption","value":"USER_ENTERED"},{"name":"x","value":"a b"}]);
        assert!(
            build(config)
                .unwrap()
                .url
                .ends_with("?valueInputOption=USER_ENTERED&x=a+b")
        );
    }
}
