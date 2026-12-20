use serde::de::{Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde_json::{Value, json};
use std::cell::Cell;
use url::Url;
use wormation_plugin_sdk::guest_v3::{self as api, *};

const KIND: &str = "sheets.values";
const BASE: &str = "https://sheets.googleapis.com";
const LIMIT: u32 = 10 * 1024 * 1024;
const MAX_ITEMS: usize = 100_000;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const ITEM_LIMIT: &str = "Sheets output exceeds 100,000 items";
struct Sheets;

impl api::exports::wormation::node::node::Guest for Sheets {
    fn descriptors() -> Vec<Descriptor> {
        vec![Descriptor{kind:KIND.into(),display_name:"Google Sheets".into(),category:"Integrations".into(),
            description:"Read cells or append rows in Google Sheets.".into(),
            icon:"table-2".into(),inputs:vec!["main".into()],outputs:vec!["main".into()],
            dynamic_outputs:false,automatic_retry:true,requires:vec![Capability::Batch,Capability::Http,Capability::Expressions],
            config_schema:json!({"httpAlternative":true,"httpBodyMiB":10,"fields":[
                {"name":"operation","label":"Operation","type":"select","default":"read","options":[{"value":"read","label":"Read cells"},{"value":"append","label":"Append rows"}],"runtimeExpression":false},
                {"name":"baseUrl","label":"API base URL","type":"string","default":BASE,"runtimeExpression":false},
                {"name":"spreadsheet","label":"Spreadsheet ID","type":"string","expression":true,"required":true},
                {"name":"range","label":"A1 range","type":"string","expression":true,"required":true},
                {"name":"query","label":"Query parameters","type":"keyValue","templateKeyValues":true,"expression":true},
                {"name":"body","label":"JSON payload","type":"code","expression":true,"default":"{}","showIf":{"operation":["append"]}},
                {"name":"useRawData","label":"Raw data (full response)","type":"boolean","widget":"checkbox","runtimeExpression":false,"default":false}
            ]}).to_string()}]
    }
    fn output_ports(_: String, _: String) -> Vec<String> {
        vec!["main".into()]
    }
    fn execute(kind: String, ctx: Context) -> Result<NodeResult, NodeError> {
        if kind != KIND || ctx.resumed {
            return Err(NodeError::Config(
                "Expected a fresh Sheets invocation".into(),
            ));
        }
        window(ctx, |method, config, source| {
            let req = request(method, config, |field| {
                serde_json::from_str(&host::render(field, source)?)
                    .map_err(|_| format!("Invalid {field}"))
            })?;
            host::http_fetch(&req)
        })
    }
}
api::export_v3!(Sheets with_types_in api);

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

fn window(
    ctx: Context,
    mut fetch: impl FnMut(&str, &Value, &Source) -> Result<host::HttpResponse, String>,
) -> Result<NodeResult, NodeError> {
    let batch = ctx
        .batch
        .ok_or_else(|| NodeError::Config("Expected a batch window".into()))?;
    let config: Value = serde_json::from_str(&ctx.config)
        .map_err(|_| NodeError::Config("Invalid configuration".into()))?;
    let method = validate(&config).map_err(NodeError::Config)?;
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
            let reply = fetch(method, &config, &source);
            if !raw
                && let Ok(reply) = &reply
                && (200..300).contains(&reply.status)
                && oversized_array(&reply.body, MAX_ITEMS - budget.items)
            {
                return Err(NodeError::Execution(ITEM_LIMIT.into()));
            }
            match reply.and_then(|reply| response(reply, raw)) {
                Ok(body) => budget.emit(body, &source, &mut rows)?,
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
    if config["baseUrl"]
        .as_str()
        .unwrap_or(BASE)
        .trim_end_matches('/')
        != BASE
    {
        return Err("Use https://sheets.googleapis.com for Sheets".into());
    }
    for key in ["spreadsheet", "range"] {
        if config[key].as_str().is_none_or(str::is_empty) {
            return Err(format!("fill in `{key}`"));
        }
    }
    match config["operation"].as_str().unwrap_or("read") {
        "read" => Ok("GET"),
        "append" => Ok("POST"),
        _ => Err("select a supported operation".into()),
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn request(
    method: &str,
    config: &Value,
    render: impl Fn(&str) -> Result<Value, String>,
) -> Result<host::HttpRequest, String> {
    let mut url = Url::parse(BASE).unwrap();
    {
        let mut path = url.path_segments_mut().unwrap();
        path.pop_if_empty().push("v4").push("spreadsheets");
        for key in ["spreadsheet", "range"] {
            let value = text(&render(key)?);
            if matches!(value.as_str(), "" | "." | "..") {
                return Err("API path segments cannot be empty or dot segments".into());
            }
            if key == "range" {
                path.push("values");
                if method == "POST" {
                    path.push(&format!("{value}:append"));
                    continue;
                }
            }
            path.push(&value);
        }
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
    Ok(req)
}

fn response(reply: host::HttpResponse, raw: bool) -> Result<Value, String> {
    let body: Value = if reply.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&reply.body).map_err(|_| "response is not valid JSON")?
    };
    if !(200..300).contains(&reply.status) {
        return Err(format!(
            "request failed with status {}: {}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
                .chars()
                .take(500)
                .collect::<String>()
        ));
    }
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
    fn static_output_control_rejects_invalid_values_before_dispatch() {
        let descriptor = Sheets::descriptors().pop().unwrap();
        let schema: Value = serde_json::from_str(&descriptor.config_schema).unwrap();
        assert_eq!(
            schema["fields"][6],
            json!({
                "name":"useRawData","type":"boolean","widget":"checkbox",
                "label":"Raw data (full response)","default":false,"runtimeExpression":false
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
        request(validate(&config)?, &config, |key| Ok(config[key].clone()))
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
