use super::*;

const EVENTS: [(&str, &str, &[&str]); 3] = [
    ("sheets.rowAdded", "On row added", &["added"]),
    ("sheets.rowUpdated", "On row updated", &["updated"]),
    (
        "sheets.rowChanged",
        "On row added or updated",
        &["added", "updated"],
    ),
];

pub fn descriptors() -> impl Iterator<Item = Descriptor> {
    EVENTS.into_iter().map(|(kind, name, changes)| Descriptor {
        kind: kind.into(),
        display_name: name.into(),
        category: "Triggers".into(),
        description: "Start a flow from Google Sheets using the Apps Script sender. Verify unsigned notifications before acting.".into(),
        icon: "plugin:sheets".into(),
        inputs: vec![],
        outputs: vec!["main".into()],
        dynamic_outputs: false,
        automatic_retry: false,
        requires: vec![],
        config_schema: json!({
            "fields":[
                {"name":"applicationId","type":"string","label":"Callback application ID","required":true,"description":"From the server callback configuration. Use the spreadsheet ID as the subscription ID."},
                {"name":"sheetId","type":"string","label":"Sheet ID (gid)","required":true,"description":"Copy the numeric gid from the tab URL, including 0. Use the same ID for the callback account and SHEET_ID in Apps Script."}
            ],
            "callbackTrigger":{
                "challenge":"hub-json",
                "app":{"field":"applicationId"},
                "source":"/spreadsheetId",
                "account":{"event":"/sheetId","field":"sheetId"},
                "require":[{"event":"/change","in":changes}],
                "positive":["/rowNumber"],
                "example":{"spreadsheetId":"book","sheetId":"0","change":changes[0],"rowNumber":2,
                    "eventId":"example","row":{"ID":"A1","Name":"Ada"}}
            }
        }).to_string(),
    })
}

pub fn execute(kind: &str, ctx: Context) -> Result<NodeResult, NodeError> {
    let (_, _, changes) = EVENTS
        .into_iter()
        .find(|(k, _, _)| *k == kind)
        .ok_or_else(|| NodeError::Config("Unknown Google Sheets trigger".into()))?;
    let config: Value = serde_json::from_str(&ctx.config)
        .map_err(|_| NodeError::Config("Invalid trigger settings".into()))?;
    for key in ["applicationId", "sheetId"] {
        if config[key].as_str().is_none_or(|id| id.trim().is_empty()) {
            return Err(NodeError::Config(format!("Enter {key}")));
        }
    }
    let mut rows = vec![];
    for port in ctx.inputs.iter().filter(|p| p.port == "main") {
        let items: Vec<Value> = serde_json::from_str(&port.items)
            .map_err(|_| NodeError::Execution("Invalid callback input".into()))?;
        for mut item in items {
            let event = &item["event"];
            if !event["change"]
                .as_str()
                .is_some_and(|v| changes.contains(&v))
                || !event["row"].is_object()
                || event["rowNumber"].as_u64().is_none_or(|n| n < 2)
            {
                return Err(NodeError::Execution(
                    "Expected a Google Sheets row notification".into(),
                ));
            }
            item["verified"] = json!(false);
            rows.push(Outcome::Item(OutputItem {
                port: "main".into(),
                item: item.to_string(),
                origin: None,
            }));
        }
    }
    Ok(NodeResult::Output(rows))
}
