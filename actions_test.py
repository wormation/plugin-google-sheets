"""Installed operation and callback checks against the local loopback worker."""
import json
import os
from pathlib import Path
import secrets
import sys
import tempfile
import urllib.request
from urllib.parse import parse_qs, urlsplit
import uuid

from parity import AUTH, ORIGIN, TOKEN, SCOPE

sys.path.insert(0, str(Path("../../wormation/crates/plugin-host/fixtures").resolve()))
import consent
import cutover
import integration as api

DRIVE = "https://www.googleapis.com"
TRIGGERS = {"rowAdded": ["added"], "rowUpdated": ["updated"], "rowChanged": ["added", "updated"]}
BOOK = "/v4/spreadsheets/book"
VALUES = BOOK + "/values/'Sales%20Q1'"


def smoke(call, kinds, deletion_type):
    flows = []
    for key in [*TRIGGERS, "deleteSpreadsheet"]:
        trigger = key in TRIGGERS
        watch = dict(id="watch", type=kinds[key], config=dict(applicationId=key, sheetId="0"))
        start = dict(id="start", type="trigger.start", config={})
        out = dict(id="out", type="core.noop", config={})
        delete = dict(id="delete", type=kinds[key], config=dict(credential="rustmation:credential:0",
                                                             spreadsheet="fixture-only", confirm=False))
        nodes = [watch, out] if trigger else [start, delete]
        for i, node in enumerate(nodes):
            node["position"] = dict(x=250*i, y=0)
        edge = {"from":nodes[0]["id"], "to":nodes[1]["id"]}
        flows.append(dict(key=str(uuid.uuid5(uuid.NAMESPACE_URL, "wormation/google-sheets/"+key)),
                          name="Sheets smoke · "+key, settings=dict(tags=["node-smoke-test"]),
                          credentials=[] if trigger else [dict(type=deletion_type, name="delete")],
                          definition=dict(nodes=nodes, edges=[edge])))
    bundle = json.dumps(dict(format=1, variables={}, flows=flows), indent=2, ensure_ascii=False)
    assert len(call("VersionService/ImportBundle", bundleJson=bundle)["flowIds"]) == 4
    if len(sys.argv) > 2:
        Path(sys.argv[2]).write_text(bundle + "\n")
    else:
        assert json.loads(Path("smoke-actions.json").read_text()) == json.loads(bundle)


def callbacks(call, apps, kinds, options, work):
    env = dict(PATH=os.environ["PATH"], HOME=work, DATABASE_URL=call.database, **options)
    for app in apps:
        key = app["applicationId"]
        cutover.cmd(api.SERVER, "callback-account", "--package", "google-sheets", "--app", key,
                    "--account", "0", "link", env=env, cwd=work)
        node = dict(id="watch", type=kinds[key], configJson=json.dumps(dict(applicationId=key, sheetId="0")))
        flow = call("FlowService/SaveFlow", flow=dict(name=key, settings=dict(dataPolicy="DATA_POLICY_FULL"), nodes=[
            node, dict(id="out", type="core.noop", configJson="{}", x=250)],
            edges=[{"from":"watch","to":"out"}]))["flow"]
        flow = call("VersionService/PublishFlow", flowId=flow["id"],
                    expectedDraftVersion=flow["draftVersion"])["flow"]
        call("VersionService/SetFlowActive", flowId=flow["id"], enabled=True,
             expectedPublishedVersion=flow["publishedVersion"])
        url = f'{call.url}/callbacks/google-sheets/{key}/{app["callbackToken"]}'
        def send(**event):
            payload = dict(spreadsheetId="book", sheetId="0", rowNumber=3, row={"ID": "42"}) | event
            req = urllib.request.Request(url, json.dumps(payload).encode(), {"Content-Type":"application/json"})
            with urllib.request.urlopen(req, timeout=5) as reply:
                assert reply.status == 200
        for change in ("added", "updated"):
            send(change=change)
            send(change=change)
            send(change=change, spreadsheetId="other")
            send(change=change, sheetId="1")
        runs = call("RunService/ListRuns", flowId=flow["id"], limit=10).get("runs", [])
        assert len(runs) == len(TRIGGERS[key]), (key, runs)
        changes = []
        for run in runs:
            call("RunService/WatchRun", runId=run["id"])
            result = call("RunService/GetNodeData", runId=run["id"], nodeId="watch", side="DATA_SIDE_OUTPUT",
                          sourceNodeId="watch", sourcePort="main")
            assert result["status"] == "succeeded", result.get("error")
            item, = json.loads(result["itemsJson"])
            assert item["verified"] is False and item["event"]["row"]["ID"] == "42"
            changes.append(item["event"]["change"])
        assert sorted(changes) == TRIGGERS[key]
        print(key, "routing, deduplication and output passed")


def check(bundle):
    oauth = consent.OAuth(TOKEN)
    calls = []

    def respond(method, path, headers, raw):
        if path == "/token":
            return oauth.exchange(method, path, headers, raw)
        calls.append((method, path, json.loads(raw) if raw else None))
        if headers["x-fixture-origin"] == DRIVE:
            assert headers["Authorization"] == "Bearer access-delete"
            if method == "DELETE":
                return 204, b""
            return 200, dict(id="book", mimeType="application/vnd.google-apps.spreadsheet")
        assert headers["x-fixture-origin"] == ORIGIN and headers["Authorization"] == "Bearer access-edit"
        if path == BOOK+":batchUpdate" and "addSheet" in calls[-1][2]["requests"][0]:
            changes = calls[-1][2]["requests"]
            props = dict(sheetId=0, gridProperties=dict(columnCount=26, rowCount=1000), index=1, sheetType="GRID")
            props.update(changes[0]["addSheet"]["properties"])
            replies = [dict(addSheet=dict(properties=props))] + [{} for _ in changes[1:]]
            return 200, dict(spreadsheetId="book", commentUpdateState="NO_UPDATES_REQUESTED", replies=replies)
        if method == "GET":
            if path.startswith(BOOK+"?"):
                query = parse_qs(urlsplit(path).query)
                assert query["fields"] == ["sheets(data(startRow,startColumn,rowData(values(formattedValue,effectiveValue))))"]
                ranges = query["ranges"]
                assert ranges[0] == "'Sales Q1'!1:1"
                grid = [dict(rowData=[dict(values=[dict(formattedValue=n) for n in ["Name","ID","Qty","Active"]])])]
                if len(ranges) > 1:
                    assert ranges[1:] == ["'Sales Q1'!B2:B"]
                    grid.append(dict(startRow=1, startColumn=1, rowData=[
                        {}, dict(values=[dict(effectiveValue=dict(stringValue="existing"))])]))
                return 200, dict(sheets=[dict(data=grid)])
            return 200, dict(majorDimension="ROWS", range="'Sales Q1'!A2:A1000", values=[[],["existing"]])
        return 200, dict(spreadsheetId="book")

    with tempfile.TemporaryDirectory() as work:
        apps = [dict(applicationId=key, subscriptionId="book", tenantId="00000000-0000-0000-0000-000000000001",
                     package="google-sheets", kind="sheets."+key, callbackToken=secrets.token_urlsafe(32),
                     verifyToken=secrets.token_urlsafe(20)) for key in TRIGGERS]
        path = Path(work) / "apps.json"
        path.write_text(json.dumps(apps))
        options = {"WORMATION_CALLBACK_APPS_FILE": str(path)}
        with api.tenant(respond, server_options=options) as call:
            plugin = api.install(call, bundle)
            kinds = {k.split("@")[0].split(".")[-1]: k for k in plugin["kinds"]}
            types = {c["origin"]: c["id"] for c in plugin["credentialRequests"]}
            call("PluginService/SetPluginActivation", package="google-sheets", version=plugin["version"],
                 installation=plugin["installation"], enabled=True, hosts=plugin["requestedHosts"],
                 approvedTypes=list(types.values()), acknowledgeUnsigned=True,
                 operations=[dict(kind=kinds[k],operation="callback-trigger",approved=True) for k in TRIGGERS])
            callbacks(call, apps, kinds, options, work)
            def account(origin, name, scope, **fields):
                result = call("CredentialService/CreateCredential", name=name, type=types[origin],
                              fields=dict(client_id="fixture", client_secret="fixture", **fields))
                credential = result["credential"]["id"]
                oauth.authorize(call, credential, name, AUTH, scope)
                return credential
            edit = account(ORIGIN, "edit", SCOPE, access="edit")
            deletion = account(DRIVE, "delete", DRIVE+"/auth/drive.file")
            smoke(call, kinds, types[DRIVE])

            for credential, inputs, confirm in [(edit, [{}], True), (deletion, [{}], False),
                                                 (deletion, [{}, {}], True)]:
                calls.clear()
                config = dict(credential=credential, spreadsheet="book", confirm=confirm)
                try:
                    result = api.run(call, kinds["deleteSpreadsheet"], config, inputs)
                except RuntimeError as err:
                    assert credential == edit and "credential" in str(err).lower(), err
                else:
                    assert result["status"] == "failed", result
                assert not calls
            print("Wrong credential, missing confirmation and bulk deletion denied before dispatch")

            def run(op, inputs=None, **fields):
                calls.clear()
                if op == "deleteSpreadsheet":
                    config = dict(credential=deletion, spreadsheet="book", **fields)
                    kind = kinds[op]
                else:
                    config = dict(credential=edit, operation=op, **fields)
                    if op != "createSpreadsheet":
                        config["spreadsheet"] = "book"
                    kind = kinds["values"]
                result = api.run(call, kind, config, inputs or [{}])
                assert result["status"] == "succeeded", (op, result.get("error"), calls)
                assert len(json.loads(result["itemsJson"])) == len(inputs or [{}])
                return json.loads(result["itemsJson"])
            run("createSpreadsheet", title="Report")
            assert calls == [("POST", "/v4/spreadsheets", {"properties":{"title":"Report"}})]
            item, = run("createSheet", title="Sales")
            assert calls == [("POST", BOOK+":batchUpdate", {"requests":[{"addSheet":{"properties":{"title":"Sales"}}}]})]
            assert item["sheetId"] == 0 and item["title"] == "Sales" and item["spreadsheetId"] == "book"
            assert item["rowCount"] == 1000 and item["columnCount"] == 26
            assert item["replies"][0]["addSheet"]["properties"]["sheetId"] == 0
            assert item["commentUpdateState"] == "NO_UPDATES_REQUESTED"
            raw, = run("createSheet", title="Sales", columnHeaders="", useRawData=True)
            assert len(calls) == 1 and len(calls[0][2]["requests"]) == 1
            assert raw["status"] == 200 and raw["body"] == {k:item[k] for k in ("spreadsheetId","replies","commentUpdateState")}
            tabs = [dict(title=f"Sales {i}", names=["ID", f"Name {i}", "=1+2"]) for i in range(17)]
            created = run("createSheet", tabs, title="{{ $json.title }}", columnHeaders="{{ $json.names }}")
            assert len(calls) == len(tabs) and len({row["sheetId"] for row in created}) == len(tabs)
            for tab, row, (method, path, body) in zip(tabs, created, calls):
                assert (method, path) == ("POST", BOOK+":batchUpdate")
                gid = row["sheetId"]
                assert 0 < gid <= 2147483647 and row["title"] == tab["title"]
                assert body["requests"] == [
                    dict(addSheet=dict(properties=dict(title=tab["title"], sheetId=gid))),
                    dict(updateCells=dict(start=dict(sheetId=gid, rowIndex=0, columnIndex=0),
                                          rows=[dict(values=[dict(userEnteredValue=dict(stringValue=n)) for n in tab["names"]])],
                                          fields="userEnteredValue"))]
            calls.clear()
            invalid = dict(credential=edit, spreadsheet="book", operation="createSheet", title="Bad", columnHeaders="ID\n ID")
            assert api.run(call, kinds["values"], invalid, [{}])["status"] == "failed" and not calls
            print("Blank and initialized tabs, atomic literal headers, flat, nested and raw outputs passed")
            run("deleteSheet", sheetId="0", confirmDeleteSheet=True)
            assert calls == [("POST", BOOK+":batchUpdate", {"requests":[{"deleteSheet":{"sheetId":0}}]})]
            for dimension in ["ROWS", "COLUMNS"]:
                run("deleteDimension", sheetId="5", dimension=dimension, start="2", count="3", confirmDeleteDimension=True)
                assert calls == [("POST", BOOK+":batchUpdate", {"requests":[{"deleteDimension":{"range":{
                    "sheetId":5, "dimension":dimension, "startIndex":1, "endIndex":4}}}]})]
            run("clear", tab="Sales Q1", confirmClear=True)
            assert calls == [("POST", VALUES+":clear", {})]
            for settings, suffix in [
                (dict(clearMode="sheet", keepFirstRow=False, clearRange="stale"), ""),
                (dict(clearMode="sheet", keepFirstRow=True), "!2:10000000"),
                (dict(clearMode="rows", clearStartRow="4"), "!4:4"),
                (dict(clearMode="rows", clearStartRow="2", clearRowCount="3"), "!2:4"),
                (dict(clearMode="columns", clearStartColumn="a"), "!A:A"),
                (dict(clearMode="columns", clearStartColumn="z", clearColumnCount="3"), "!Z:AB"),
                (dict(clearMode="range", clearRange="$b$2:$D$10", keepFirstRow=True), "!B2:D10"),
                (dict(clearMode="range", clearRange="B4"), "!B4"),
            ]:
                run("clear", tab="Sales Q1", confirmClear=True, **settings)
                assert calls == [("POST", VALUES+suffix+":clear", {})], calls
            run("clear", [dict(start=3, count=2), dict(start=9, count=1)], tab="Sam's Q1", confirmClear=True,
                clearMode="rows", clearStartRow="{{ $json.start }}", clearRowCount="{{ $json.count }}")
            assert calls == [("POST", BOOK+"/values/'Sam''s%20Q1'!"+r+":clear", {}) for r in ("3:4","9:9")], calls
            for settings in [
                dict(clearColumnCount="2"), dict(clearMode="rows", clearRowCount="3"),
                dict(clearMode="range", clearRange="Other!A1"), dict(clearMode="range", clearRange=""),
                dict(clearMode="columns", clearStartColumn="B", clearColumnCount="0"),
                dict(clearMode="rows", clearStartRow="-1"), dict(clearMode="sheet", confirmClear=False),
                dict(clearMode="range", clearRange="A1", confirmClear=False),
            ]:
                calls.clear()
                config = dict(credential=edit, spreadsheet="book", operation="clear", tab="Sales Q1", confirmClear=True)
                result = api.run(call, kinds["values"], config | settings, [{}])
                assert result["status"] == "failed" and not calls, (settings, calls)
            print("Whole sheet, preserved row 1, rows, columns, local ranges and clear safeguards passed")
            run("update", tab="Sales Q1", rowNumber="4", row='["value",2]')
            assert calls == [("PUT", VALUES+"!A4?valueInputOption=RAW", {"values":[["value",2]]})]
            run("update", tab="Sales Q1", rowNumber="1", mappingMode="json", row='["Title"]')
            assert calls == [("PUT", VALUES+"!A1?valueInputOption=RAW", {"values":[["Title"]]})]
            items = [dict(key="existing")] + [dict(key=f"new{i}") for i in range(16)]
            run("upsert", items, tab="Sales Q1", row='["{{ $json.key }}",42]')
            assert calls == [
                ("GET", VALUES+"!A2:A?valueRenderOption=UNFORMATTED_VALUE", None),
                ("PUT", VALUES+"!A3?valueInputOption=RAW", {"values":[["existing",42]]}),
                *[("POST", VALUES+":append?valueInputOption=RAW", {"values":[[item["key"],42]]}) for item in items[1:]]
            ], calls
            calls.clear()
            result = api.run(call, kinds["values"], dict(credential=edit, spreadsheet="book",
                             operation="upsert", tab="{{ $json.tab }}", row='["existing",42]'),
                             [dict(tab="Sales Q1"), dict(tab="Other")], collect=True)
            assert len(result["failures"]) == 1 and len(json.loads(result["itemsJson"])) == 1
            assert [method for method, _, _ in calls] == ["GET","PUT"], calls
            mapped = dict(tab="Sales Q1", mappingMode="columns", columns=[
                dict(name="Active", position=3, value="{{ $json.active }}"),
                dict(name="ID", position=1, value="{{ $json.key }}", match=True),
                dict(name="Qty", position=2, value="{{ $json.qty }}")])
            items = [dict(item, qty=i, active=bool(i), row_number=5+2*i) for i, item in enumerate(items)]
            for op in ("append","upsert","update"):
                target = dict(rowNumber="{{ $json.row_number }}") if op == "update" else {}
                run(op, items, **mapped, **target)
                assert calls[0][0] == "GET" and len(calls) == 18
                assert len(parse_qs(urlsplit(calls[0][1]).query)["ranges"]) == (2 if op=="upsert" else 1)
                for i, (method,path,data) in enumerate(calls[1:]):
                    row = items[i]["row_number"] if op == "update" else (3 if op == "upsert" and i == 0 else None)
                    assert method == ("PUT" if row else "POST")
                    assert path == VALUES + (f"!A{row}" if row else ":append") + "?valueInputOption=RAW"
                    assert data == dict(values=[[None, items[i]["key"], i, bool(i)]])
                    assert type(data["values"][0][3]) is bool
            for bad in [dict(name="Old", position=1), dict(name="ID", position=0)]:
                calls.clear()
                config = dict(credential=edit, spreadsheet="book", operation="append",
                              tab="Sales Q1", mappingMode="columns", columns=[dict(bad, value="x")])
                result = api.run(call, kinds["values"], config, [{}])
                assert result["status"] == "failed" and [c[0] for c in calls] == ["GET"]
            for invalid in ("", "0", "1", "3.5", "10000001"):
                calls.clear()
                config = dict(credential=edit, spreadsheet="book", operation="update", rowNumber=invalid, **mapped)
                result = api.run(call, kinds["values"], config, items[:1])
                assert result["status"] == "failed" and not calls
            calls.clear()
            config = dict(credential=edit, spreadsheet="book", operation="update", rowNumber="7",
                          mappingMode="columns", tab="Sales Q1", columns=[dict(position=2, name="Old", value="x")])
            result = api.run(call, kinds["values"], config, [{}])
            assert result["status"] == "failed" and [c[0] for c in calls] == ["GET"]
            print("Sparse mapped append, update and upsert, typed cells, row targeting, changed headers and one read per run passed")
            run("deleteSpreadsheet", confirm=True)
            assert calls == [("GET","/drive/v3/files/book?fields=id,mimeType",None), ("DELETE","/drive/v3/files/book",None)]
            print("Sheets edits, multi-window upsert and Drive deletion passed")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
