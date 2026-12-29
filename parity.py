"""Exercise installed google-sheets against the disposable loopback worker."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import sys
from urllib.parse import parse_qs, urlsplit

ORIGIN = "https://sheets.googleapis.com"
HOSTS = ["accounts.google.com", "oauth2.googleapis.com", "sheets.googleapis.com"]
AUTH = "https://accounts.google.com/o/oauth2/v2/auth"
TOKEN = "https://oauth2.googleapis.com"
SCOPE = "https://www.googleapis.com/auth/spreadsheets"
SCOPES = {"read": SCOPE + ".readonly", "append": SCOPE}
ITEM = dict(sheet="book", cells="'Sales Q1'!A1:C2", option="USER_ENTERED",
            data={"values": [["Alice", 2, True], ["Bob", 3.5, False]]})
READ = dict(spreadsheet="{{ $json.sheet }}", range="{{ $json.cells }}")
APPEND = dict(READ, operation="append", body="{{ $json.data }}")
RECEIPT = dict(spreadsheetId="book", tableRange="Sheet1!A1:C2",
               updates=dict(updatedRows=2, updatedRange="Sheet1!A3:C4", updatedCells=6))
RANGE = dict(range=ITEM["cells"], majorDimension="ROWS", **ITEM["data"])
EMPTY = dict(range=ITEM["cells"], majorDimension="ROWS")
MIXED = [{"id": 1}, 2, None, [3], 2]
EXPANDED = [{"id": 1}, {"value": 2}, {"value": None}, {"value": [3]}, {"value": 2}]
PREVIOUS_SHA = {
    "0.1.0": "b56e7345ef64320e11acbf5344908480ae2fbc79307001f290a9fedbc4e99b13",
    "0.2.0": "f994b6670f3e64afb93e159b9524d6555622b16f9054058043c5e06b14f45438",
    "0.3.0": "c06993d45d0d2ec57f068a94bdca0fff9de48a71bb8ae0ec5cc08a7ce939474a",
}


def mapping(path):
    return dict(keepOnlySet=True, assignments=[dict(name="mapped", value="{{ $json." + path + " }}")])


def save_and_reopen(call, flow):
    saved = call("FlowService/SaveFlow", flow=flow, expectedDraftVersion=flow["draftVersion"])["flow"]
    reopened = call("FlowService/GetFlow", id=flow["id"])["flow"]
    assert saved["nodes"] == reopened["nodes"]
    return reopened


def draft(call, flow, calls, items, expected, node_id="out"):
    calls.clear()
    run = call("RunService/StartRun", flowId=flow["id"], draft=flow, inputJson=json.dumps(items))["runId"]
    call("RunService/WatchRun", runId=run)
    state = call("RunService/GetRun", runId=run)["state"]["run"]
    assert state["status"] == "succeeded", state.get("error")
    if node_id == "out":
        expected = [{"mapped": value} for value in expected]
    for offset in range(0, max(1, len(expected)), 500):
        result = call("RunService/GetNodeData", runId=run, nodeId=node_id, side="DATA_SIDE_OUTPUT",
                      offset=offset, limit=500)
        assert int(result.get("total", 0)) == len(expected)
        assert json.loads(result.get("itemsJson") or "[]") == expected[offset:offset+500]
    assert len(calls) == len(items)


def legacy_pin(call, bundle, credential, calls):
    version = json.loads(bundle.read_bytes())["manifest"]["version"]
    assert hashlib.sha256(bundle.read_bytes()).hexdigest() == PREVIOUS_SHA[version]
    old = api.install(call, bundle)
    source, = [k for k in old["kinds"] if ".sheets.values@" in k]
    assert old["version"] == version
    approved = ([c["id"] for c in old["credentialRequests"] if c["origin"] == ORIGIN]
                if version == "0.3.0" else list(recipes(old).values()))
    call("PluginService/SetPluginActivation", package=old["package"], version=old["version"],
         installation=old["installation"], enabled=True, hosts=HOSTS, acknowledgeUnsigned=True,
         approvedTypes=approved,
         operations=[dict(kind=source, operation="http-alternative", approved=True)])
    flow = call("FlowService/CreateFlow", name=f"Sheets {version} upgrade")["flow"]
    start, = flow["nodes"]
    path = "body.values[0][1]" if version == "0.1.0" else "values[0][1]"
    flow.update(nodes=[start, dict(id="read", type=source, configJson=json.dumps(dict(READ, credential=credential))),
                       dict(id="out", type="core.set", configJson=json.dumps(mapping(path)))],
                edges=[{"from": start["id"], "to": "read"}, {"from": "read", "to": "out"}])
    saved = save_and_reopen(call, flow)
    draft(call, saved, calls, [ITEM], [2])
    return call("VersionService/PublishFlow", flowId=saved["id"], expectedDraftVersion=saved["draftVersion"],
                expectedPublishedVersion=saved.get("publishedVersion", "0"))["flow"]


def upgrade(call, pinned, target, calls):
    calls.clear()
    flow = call("FlowService/GetFlow", id=pinned["id"])["flow"]
    original = pinned["publishedVersion"]
    assert flow["nodes"] == pinned["nodes"] and flow["publishedVersion"] == original
    step = next(n for n in flow["nodes"] if n["id"] == "read")
    selection = dict(nodeId="read", source=step["type"], target=target)
    review = call("FlowService/ReviewPluginUpgrade", flow=flow, selection=[selection])
    diagnostic, = review["diagnostics"]
    assert diagnostic["status"] == "Ready", diagnostic
    legacy_envelope = "@0.1.0:" in step["type"]
    assert ("Added: useRawData" in diagnostic["changes"]) == legacy_envelope, diagnostic
    patch, = review["patch"]
    assert patch["target"] == target
    step.update(type=target, configJson=patch["configJson"])
    if legacy_envelope:
        next(n for n in flow["nodes"] if n["id"] == "out")["configJson"] = json.dumps(mapping("values[0][1]"))
    saved = save_and_reopen(call, flow)
    assert saved["publishedVersion"] == original and not calls
    draft(call, saved, calls, [ITEM], [2])
    calls.clear()
    call("VersionService/PublishFlow", flowId=flow["id"], expectedDraftVersion=saved["draftVersion"],
         expectedPublishedVersion=original)
    restored = call("VersionService/RestoreVersion", flowId=flow["id"], version=original,
                    expectedDraftVersion=saved["draftVersion"])["flow"]
    assert restored["nodes"] == pinned["nodes"]
    call("VersionService/PublishFlow", flowId=flow["id"], expectedDraftVersion=restored["draftVersion"],
         expectedPublishedVersion=saved["draftVersion"])
    assert not calls
    draft(call, restored, calls, [ITEM], [2])
    print(selection["source"], "pin, reviewed upgrade, draft mapping, publication and rollback passed", flush=True)


def recipes(plugin):
    result = {}
    for action, scope in SCOPES.items():
        recipe, = [r for r in plugin["credentialRequests"] if scope + ")" in r["strategy"]]
        result[action] = recipe["id"]
    return result


def check(args):
    oauth = consent.OAuth(TOKEN)
    calls = []
    mode = "read"
    expected = "generic"
    created_headers = []

    def respond(method, path, headers, raw):
        if path == "/token":
            return oauth.exchange(method, path, headers, raw)
        calls.append((method, path, headers.get("Content-Type"), raw))
        assert headers["x-fixture-origin"] == ORIGIN
        assert headers["Authorization"] == "Bearer access-" + expected
        if mode == "create" and path == "/v4/spreadsheets/book:batchUpdate":
            assert method == "POST"
            add, write = json.loads(raw)["requests"]
            props = add["addSheet"]["properties"]
            assert props["title"] == "Sam's Q1"
            assert write["updateCells"]["start"] == dict(sheetId=props["sheetId"], rowIndex=0, columnIndex=0)
            cells = write["updateCells"]["rows"][0]["values"]
            created_headers[:] = [cell["userEnteredValue"]["stringValue"] for cell in cells]
            return 200, dict(spreadsheetId="book", replies=[dict(addSheet=dict(properties=props)), {}])
        if path.startswith("/v4/spreadsheets/book?"):
            if mode == "columns":
                assert method == "GET" and parse_qs(urlsplit(path).query) == {
                    "ranges":["'Sam''s Q1'!1:1"], "fields":["sheets(data(rowData(values(formattedValue))))"]}
                cells = [dict(formattedValue=name) for name in created_headers]
                return 200, dict(sheets=[dict(data=[dict(rowData=[dict(values=cells)])])])
            if mode == "sheetId":
                assert method == "GET" and parse_qs(urlsplit(path).query) == {
                    "fields":["sheets(properties(title,sheetId))"]}
                return 200, dict(sheets=[dict(properties=dict(title="Home", sheetId=0)),
                                         dict(properties=dict(title="Sales Q1", sheetId=127))])
            assert method == "GET" and parse_qs(urlsplit(path).query) == {"fields":["sheets(properties(title))"]}
            return 200, dict(sheets=[dict(properties=dict(title=title)) for title in ["Home", "Sales Q1"]])
        if mode == "empty":
            return 200, EMPTY
        if mode == "large":
            assert method == "GET" and urlsplit(path).path.endswith("/values/'Sales%20Q1'!A1:B5001")
            return 200, dict(range="'Sales Q1'!A1:B5001", majorDimension="ROWS",
                             values=[["ID", "Quantity"]] + [[str(i), i] for i in range(5000)])
        if mode in ("headers", "named"):
            assert method == "GET" and parse_qs(urlsplit(path).query) == {
                "valueRenderOption": ["UNFORMATTED_VALUE"], "dateTimeRenderOption": ["FORMATTED_STRING"]}
        if mode == "headers":
            return 200, dict(range="'Sales Q1'!A1:B3", majorDimension="ROWS", values=[["a", 1], ["b", 2], ["c", 3]])
        if mode == "named":
            return 200, dict(range="'Sales Q1'!A1:B4", majorDimension="ROWS",
                             values=[["Col1", "Col2"], ["a", 1], ["b", 2], ["c", 3]])
        if mode == "filtered":
            assert method == "GET" and urlsplit(path).path == "/v4/spreadsheets/book/values/'Sales%20Q1'"
            assert parse_qs(urlsplit(path).query) == {
                "valueRenderOption": ["FORMULA"], "dateTimeRenderOption": ["SERIAL_NUMBER"]}
            return 200, dict(range="'Sales Q1'!A1:B7", majorDimension="ROWS",
                             values=[["title"], ["Col1", "Col2"], ["a", 0], ["a", 1], [], ["b", 2], ["a", 3]])
        if mode == "mixed":
            return 200, [] if len(calls) == 1 else MIXED
        if mode == "empty-list":
            return 200, []
        if mode == "overflow":
            return 200, [0] * 99986 if len(calls) == 16 else {}
        if mode == "lost":
            return None, None
        if mode in ("400", "404", "429", "503"):
            return int(mode), b"untrusted response text"
        if mode == "denied" or (mode == "collect" and len(calls) == 16):
            return 403, {"error": "access-generic"}
        if mode == "echo":
            return 200, {"id": "access-generic"}, {"x-echo": "access-generic"}
        if mode == "invalid":
            return 200, b"not-json"
        if mode in ("limit", "oversize"):
            return 200, b"{}".ljust(10 * 1024 * 1024 + int(mode == "oversize"))
        return 200, RECEIPT if method == "POST" else RANGE

    retired = args.previous and json.loads(args.previous.read_bytes())["manifest"]["version"] != "0.3.0"
    with api.tenant(respond, upgrade=bool(retired)) as call:
        def bearer(origin):
            return call("CredentialService/CreateCredential", name="Bearer " + origin, type="httpBearer",
                        fields=dict(origin=origin, token="access-generic"))["credential"]["id"]

        generic = bearer(ORIGIN)
        wrong = bearer("https://other.invalid")
        if retired:
            api.install(call, args.legacy_provider)
        if args.previous:
            pinned = legacy_pin(call, args.previous, generic, calls)
        if retired:
            call.upgrade()
        plugin = api.install(call, args.bundle, "wormation/plugin-google-sheets" if args.marketplace else None)
        kind, = [k for k in plugin["kinds"] if ".sheets.values@" in k]
        component = base64.b64decode(json.loads(args.bundle.read_bytes())["component"], validate=True)
        assert kind == "tenantpkg.google-sheets.sheets.values@0.3.1:" + hashlib.sha256(component).hexdigest()
        target, = [c for c in plugin["credentialRequests"] if c["origin"] == ORIGIN]
        assert not plugin.get("providerPin") and sorted(plugin["requestedHosts"]) == HOSTS + ["www.googleapis.com"]
        print(kind, target["id"], hashlib.sha256(args.bundle.read_bytes()).hexdigest(), flush=True)
        activation = dict(package="google-sheets", version=plugin["version"], installation=plugin["installation"],
                          enabled=True, hosts=HOSTS, approvedTypes=[target["id"]], acknowledgeUnsigned=True)
        http = dict(activation, operations=[dict(kind=kind, operation="http-alternative", approved=True)])

        def blocked(config, account):
            calls.clear()
            try:
                result = api.run(call, kind, dict(config, credential=account), [ITEM])
            except RuntimeError as err:
                assert "credential" in str(err).lower(), err
            else:
                assert result["status"] == "failed", result
            assert not calls

        call("PluginService/SetPluginActivation", **activation)
        node_type = next(t for t in call("FlowService/ListNodeTypes")["types"] if t["type"] == kind)
        fields = {f["name"]: f for f in json.loads(node_type["configSchemaJson"])["fields"]}
        assert "baseUrl" not in fields
        assert fields["sheetId"]["lookup"] == "declared"
        assert [p["name"] for p in fields["sheetId"]["lookupParents"]] == ["spreadsheet"]
        assert fields["sheetId"]["showIf"] == {"operation":["deleteSheet","deleteDimension"]}
        assert fields["sheetId"]["expression"] and fields["sheetId"]["required"]
        assert all(key in fields["query"]["description"] for key in ("valueRenderOption", "valueInputOption"))
        assert fields["columnHeaders"]["showIf"] == {"operation":["createSheet"]}
        assert fields["columnHeaders"]["type"] == "text" and fields["columnHeaders"]["expression"]
        assert not fields["columnHeaders"].get("required")
        assert fields["clearMode"]["default"] == "sheet"
        assert [o["value"] for o in fields["clearMode"]["options"]] == ["sheet","rows","columns","range"]
        assert fields["confirmClear"]["default"] is False
        for mode, names in [("sheet", ["keepFirstRow"]), ("rows", ["clearStartRow","clearRowCount"]),
                            ("columns", ["clearStartColumn","clearColumnCount"]), ("range", ["clearRange"])]:
            for name in names:
                assert fields[name]["showIf"] == dict(operation=["clear"], clearMode=[mode])
                if mode != "sheet":
                    assert fields[name]["expression"] and fields[name]["required"]
        assert fields["mappingMode"]["initial"] == "columns" and fields["mappingMode"]["default"] == "json"
        assert fields["columns"]["widget"] == "columnMapping" and fields["columns"]["lookup"] == "declared"
        assert fields["columns"]["label"] == "Values to send" and fields["columns"]["matchOperation"] == "upsert"
        assert fields["columns"]["showIf"]["operation"] == fields["mappingMode"]["showIf"]["operation"] == ["append","upsert","update"]
        assert fields["rowNumber"]["showIf"]["operation"] == ["update"] and fields["rowNumber"]["expression"]
        assert fields["row"]["showIf"]["mappingMode"] == ["json"]
        assert {p["name"] for p in fields["columns"]["lookupParents"]} == {"tab", "spreadsheet"}
        assert fields["combineRows"]["initial"] is False and fields["useHeaderRow"]["default"] is True
        number = fields["includeRowNumber"]
        assert number["default"] is False and number["widget"] == "checkbox"
        assert number["optionGroup"] == "Output formatting" and number["showIf"] == fields["filters"]["showIf"]
        assert fields["filters"]["widget"] == "columnFilters" and fields["filters"]["expression"]
        assert {field["optionGroup"] for field in fields.values() if "optionGroup" in field} == {
            "Data location on sheet", "Output formatting", "When filter has multiple matches"}
        blocked(READ, generic)
        accounts = {}
        for action, access in [("read", "read"), ("append", "edit")]:
            accounts[action] = call("CredentialService/CreateCredential", type=target["id"],
                                    name="Sheets " + action, fields=dict(client_id="fixture",
                                    client_secret="sentinel", access=access))["credential"]["id"]
            oauth.authorize(call, accounts[action], action, AUTH, SCOPES[action])
        blocked(APPEND, accounts["read"])
        for action, config in [("read", READ), ("append", READ), ("append", APPEND)]:
            expected = action
            for raw in [False, True]:
                calls.clear()
                result = api.run(call, kind, dict(config, credential=accounts[action], useRawData=raw), [ITEM])
                assert result["status"] == "succeeded" and len(calls) == 1, result.get("error")
                row, = json.loads(result["itemsJson"])
                assert (row["body"] if raw else row) == (RECEIPT if config == APPEND else RANGE)
        expected = "generic"
        call("PluginService/SetPluginActivation", **http)
        blocked(APPEND, accounts["read"])
        blocked(READ, wrong)
        if args.previous:
            upgrade(call, pinned, kind, calls)
        smoke = {"format": 1, "variables": {}, "flows": [{
            "key": "6f96e64e-4efb-42da-bb66-4a25293dfcfe", "name": "Google Sheets · read cells",
            "credentials": [{"type": target["id"], "name": "Sheets read"}],
            "settings": {"tags": ["node-smoke-test"]},
            "definition": {"edges": [{"from": "start", "to": "read"}, {"from": "read", "to": "out"}], "nodes": [
                {"id": "start", "type": "trigger.start", "position": {"x": 0, "y": 0}, "config": {}},
                {"id": "read", "type": kind, "position": {"x": 270, "y": 0},
                 "config": dict(READ, operation="read", credential="rustmation:credential:0", useRawData=False)},
                {"id": "out", "type": "core.set", "position": {"x": 540, "y": 0},
                 "config": mapping("values[0][1]")}
            ]}}]}
        if args.marketplace or not args.export_smoke:
            assert json.loads(Path("smoke.json").read_text()) == smoke
        flow_id, = call("VersionService/ImportBundle", bundleJson=json.dumps(smoke))["flowIds"]
        saved = call("FlowService/GetFlow", id=flow_id)["flow"]
        node, = [n for n in saved["nodes"] if n["type"] == kind]
        assert json.loads(node["configJson"])["credential"] == accounts["read"]
        expected = "read"
        draft(call, saved, calls, [ITEM, ITEM], [2, 2])
        link = "https://docs.google.com/spreadsheets/d/book/edit?gid=42#gid=42"
        request = dict(kind=kind, field="tab", flowId=flow_id, search="sales")
        call("PluginService/SetPluginActivation", **dict(http, operations=http["operations"] + [
            dict(kind=kind, operation="choices:tab", approved=True)]))
        for expected, parent in [("read",link), ("append","book")]:
            page = call("PluginService/LookupPluginChoices", **request, parents=dict(spreadsheet=parent),
                        credentialId=accounts[expected])
            assert page["choices"] == [dict(label="Sales Q1", value="Sales Q1")]
        mode = "create"
        create = dict(credential=accounts["append"], spreadsheet=link, operation="createSheet",
                      title="Sam's Q1", columnHeaders="Name\r\nID\n")
        previous_config = node["configJson"]
        out = next(n for n in saved["nodes"] if n["id"] == "out")
        previous_out = out["configJson"]
        node["configJson"] = json.dumps(create)
        out["configJson"] = json.dumps(mapping("title"))
        saved = save_and_reopen(call, saved)
        draft(call, saved, calls, [ITEM], ["Sam's Q1"])
        assert created_headers == ["Name", "ID"]
        node = next(n for n in saved["nodes"] if n["type"] == kind)
        node["configJson"] = previous_config
        next(n for n in saved["nodes"] if n["id"] == "out")["configJson"] = previous_out
        mode = "columns"
        columns = dict(request, field="columns", search="", credentialId=accounts["append"],
                       parents=dict(spreadsheet=link, tab="Sam's Q1"))
        calls.clear()
        try:
            call("PluginService/LookupPluginChoices", **columns)
        except RuntimeError:
            assert not calls
        else:
            raise AssertionError("Tab lookup grant also allowed column discovery")
        call("PluginService/SetPluginActivation", **dict(http, operations=http["operations"] + [
            dict(kind=kind, operation="choices:"+name, approved=True) for name in ("tab","columns")]))
        page = call("PluginService/LookupPluginChoices", **columns)
        assert page["choices"] == [dict(label=name, value=name) for name in ("Name","ID")]
        assert len(calls) == 1
        mode = "sheetId"
        gid = dict(request, field="sheetId", credentialId=accounts["append"], parents=dict(spreadsheet=link))
        calls.clear()
        try:
            call("PluginService/LookupPluginChoices", **gid)
        except RuntimeError:
            assert not calls
        else:
            raise AssertionError("Tab and column grants also allowed tab ID discovery")
        call("PluginService/SetPluginActivation", **dict(http, operations=http["operations"] + [
            dict(kind=kind, operation="choices:"+name, approved=True) for name in ("tab","columns","sheetId")]))
        for expected, parent, search, title, value in [
                ("read", link, "home", "Home", "0"), ("append", "book", "sales", "Sales Q1", "127")]:
            calls.clear()
            page = call("PluginService/LookupPluginChoices", **dict(gid, credentialId=accounts[expected],
                        parents=dict(spreadsheet=parent), search=search))
            assert page["choices"] == [dict(label=title, value=value)]
            assert len(calls) == 1
        calls.clear()
        for op, value in [("deleteSheet", "0"), ("deleteDimension", "{{ $json.gid }}")]:
            config = dict(operation=op, credential=accounts["append"], spreadsheet=link, sheetId=value)
            if op == "deleteDimension":
                config.update(start="2", count="1", dimension="ROWS")
            node["configJson"] = json.dumps(config)
            saved = save_and_reopen(call, saved)
            node = next(n for n in saved["nodes"] if n["type"] == kind)
            assert json.loads(node["configJson"]) == config and not calls
        node["configJson"] = previous_config
        print("Independent tab ID grant, searches, zero and mapped deletion IDs passed", flush=True)
        mapping_config = dict(credential=accounts["append"], spreadsheet=link, tab="Sam's Q1",
                              operation="upsert", mappingMode="columns",
                              columns=[dict(position=1, name="ID", match=True, value="{{ $json.id }}")])
        previous_config = node["configJson"]
        node["configJson"] = json.dumps(mapping_config)
        saved = save_and_reopen(call, saved)
        node = next(n for n in saved["nodes"] if n["type"] == kind)
        assert json.loads(node["configJson"]) == mapping_config
        node["configJson"] = previous_config
        saved = save_and_reopen(call, saved)
        node = next(n for n in saved["nodes"] if n["type"] == kind)
        print("Separately approved row 1 lookup, quoted tab and saved mappings passed", flush=True)
        mode = "read"
        calls.clear()
        expected = "read"
        for bad in ["https://other.invalid/d/book", "a%2fb", "../book"]:
            try:
                call("PluginService/LookupPluginChoices", **request, parents=dict(spreadsheet=bad),
                     credentialId=accounts[expected])
            except RuntimeError:
                pass
            else:
                raise AssertionError("Invalid parent ID")
        assert not calls
        individual = dict(spreadsheet=link, tab="Sales Q1", range="A1:C2", combineRows=False, useHeaderRow=False, credential=accounts["read"])
        split = api.run(call, kind, dict(individual, baseUrl=ORIGIN), [ITEM])
        assert json.loads(split["itemsJson"]) == [dict(values=v) for v in RANGE["values"]]
        assert calls[0][1] == "/v4/spreadsheets/book/values/'Sales%20Q1'!A1:C2"
        mode = "empty"
        assert json.loads(api.run(call, kind, individual, [ITEM])["itemsJson"]) == []
        mode = "headers"
        headers = dict(individual, range="A1:B3")
        del headers["useHeaderRow"]
        for config in [headers, dict(headers, includeRowNumber=False)]:
            result = api.run(call, kind, config, [ITEM])
            assert json.loads(result["itemsJson"]) == [{"1": 2, "a": "b"}, {"1": 3, "a": "c"}]
        numbered = dict(headers, includeRowNumber=True)
        result = api.run(call, kind, numbered, [ITEM])
        assert result["status"] == "succeeded", result.get("error")
        assert json.loads(result["itemsJson"]) == [
            {"1": 2, "row_number": 2, "a": "b"}, {"1": 3, "row_number": 3, "a": "c"}]
        node["configJson"] = json.dumps(numbered)
        out = next(n for n in saved["nodes"] if n["id"] == "out")
        for field, values in [("a", ["b", "c"]), ("row_number", [2, 3]), ('["1"]', [2, 3])]:
            expr = "$json" + (field if field.startswith("[") else "." + field)
            out["configJson"] = json.dumps(dict(keepOnlySet=True, assignments=[dict(name="mapped", value="{{ " + expr + " }}")]))
            draft(call, saved, calls, [ITEM], values)
        mode = "named"
        named = dict(headers, range="A1:B4", useHeaderRow=True)
        result = api.run(call, kind, named, [ITEM])
        assert json.loads(result["itemsJson"]) == [
            {"Col1": "a", "Col2": 1},
            {"Col1": "b", "Col2": 2},
            {"Col1": "c", "Col2": 3}]
        node["configJson"] = json.dumps(named)
        out["configJson"] = json.dumps(mapping("Col2"))
        saved = save_and_reopen(call, saved)
        node = next(n for n in saved["nodes"] if n["type"] == kind)
        draft(call, saved, calls, [ITEM], [1, 2, 3])
        print("Named and numeric column headers, typed numbers and downstream mappings passed", flush=True)
        mode = "filtered"
        filtered = dict(named, range="", headerRow=2, firstDataRow=4, valueRenderOption="FORMULA",
                        dateTimeRenderOption="SERIAL_NUMBER", filters=[dict(name="Col1", value="{{ $json.team }}")])
        node["configJson"] = json.dumps(filtered)
        draft(call, saved, calls, [{"team":"a"}, {"team":"b"}], [1, 2])
        filtered.update(matches="all", combineFilters="or")
        filtered["filters"].append(dict(name="Col2", value="2"))
        node["configJson"] = json.dumps(filtered)
        saved = save_and_reopen(call, saved)
        node = next(n for n in saved["nodes"] if n["type"] == kind)
        draft(call, saved, calls, [{"team":"a"}, {"team":"b"}], [1, 2, 3, 2])
        print("Whole tab, row offsets, formatting, per-input filters and first/all matches passed", flush=True)
        mode = "read"
        print("Tab search, URL parsing, parent validation and individual rows passed", flush=True)
        for config, path, raw, expected in [
            (READ, "body.values[0][1]", True, "read"),
            (APPEND, "updates.updatedRows", False, "append"),
            (APPEND, "body.updates.updatedRows", True, "append"),
        ]:
            node["configJson"] = json.dumps(dict(config, credential=accounts[expected], useRawData=raw))
            next(n for n in saved["nodes"] if n["id"] == "out")["configJson"] = json.dumps(mapping(path))
            saved = save_and_reopen(call, saved)
            node = next(n for n in saved["nodes"] if n["type"] == kind)
            assert json.loads(node["configJson"])["useRawData"] is raw
            draft(call, saved, calls, [ITEM], [2])
        expected = "generic"
        node["configJson"] = json.dumps(dict(READ, credential=generic))
        next(n for n in saved["nodes"] if n["id"] == "out")["configJson"] = json.dumps(mapping("value"))
        saved = save_and_reopen(call, saved)
        mode = "mixed"
        draft(call, saved, calls, [ITEM, ITEM], [None, 2, None, [3], 2])
        mode = "empty-list"
        draft(call, saved, calls, [ITEM], [])
        print("Imported smoke, saved and reopened both modes, read/append mappings and list counts passed", flush=True)
        mode = "large"
        expected = "read"
        node = next(n for n in saved["nodes"] if n["type"] == kind)
        node["configJson"] = json.dumps(dict(credential=accounts["read"], spreadsheet="book", tab="Sales Q1",
                                             range="A1:B5001", combineRows=False, useHeaderRow=True,
                                             includeRowNumber=True))
        draft(call, saved, calls, [ITEM], [
            dict(ID=str(i), Quantity=i, row_number=i + 2) for i in range(5000)], node_id="read")
        print("5,000 named rows with original positions and typed cells passed", flush=True)
        expected = "generic"
        for mode, config, count, ok in [
            ("read", READ, 1, True), ("empty", READ, 1, True),
            ("segments", dict(READ, spreadsheet="a/b", range="a%2Fb ?#"), 1, True),
            ("append", APPEND, 1, True),
            ("explicit", dict(APPEND, query=[dict(name="valueInputOption", value="{{ $json.option }}"),
                                              dict(name="fields", value="a"), dict(name="fields", value="b")]), 1, True),
            ("missing", dict(READ, range=""), 0, False), ("dot", dict(READ, range=".."), 0, False),
            ("malformed", dict(APPEND, body="{"), 0, False), ("invalid", READ, 1, False),
            ("denied", APPEND, 1, False), ("limit", READ, 1, True), ("oversize", READ, 1, False),
            ("400", READ, 1, False), ("404", READ, 1, False),
            ("429", APPEND, 1, False), ("503", APPEND, 1, False),
            ("batch", READ, 16, True), ("mixed", READ, 2, True), ("lost", APPEND, 1, False),
            ("echo", READ, 1, True),
        ]:
            runs = []
            items = [ITEM] * max(1, count)
            for node, options in [(kind, {"useRawData": True}), (kind, {})]:
                calls.clear()
                result = api.run(call, node, dict(config, credential=generic, **options), items)
                assert "access-" not in json.dumps(result) and "sentinel" not in json.dumps(result)
                assert len(calls) == count and result["status"] == ("succeeded" if ok else "failed"), (
                    mode, node, len(calls), result.get("error"))
                if mode in ("400", "404", "429", "503"):
                    assert mode in result["error"] and "untrusted response text" not in result["error"]
                rows = json.loads(result.get("itemsJson") or "[]")
                if options:
                    for row in rows:
                        row["headers"].pop("date", None)
                runs.append((calls.copy(), rows))
            assert runs[0][0] == runs[1][0], mode
            if ok:
                bodies = [row["body"] for row in runs[0][1]]
                assert rows == (EXPANDED if mode == "mixed" else bodies), mode
                if mode == "mixed":
                    assert bodies == [[], MIXED]
                if mode == "empty":
                    assert rows == [EMPTY]
                if mode in ("read", "batch"):
                    assert rows == [RANGE] * count
            if mode == "lost":
                assert [c[0] for c in calls] == ["POST"]
            if mode in ("append", "explicit"):
                method, path, _, body = calls[0]
                url = urlsplit(path)
                assert method == "POST" and url.path.endswith("/values/'Sales%20Q1'!A1:C2:append")
                assert parse_qs(url.query)["valueInputOption"] == ["RAW" if mode == "append" else "USER_ENTERED"]
                assert json.loads(body) == ITEM["data"] and rows == [RECEIPT]
            print(mode, count, "requests per run", flush=True)

        calls.clear()
        result = api.run(call, kind, dict(APPEND, credential=generic, useRawData="false"), [ITEM])
        assert not calls and result["status"] == "failed" and "useRawData" in result["error"]
        mode = "collect"
        for collect in [False, True]:
            calls.clear()
            result = api.run(call, kind, dict(APPEND, credential=generic), [ITEM] * 17, collect=collect)
            assert "access-" not in json.dumps(result)
            if collect:
                assert len(calls) == 17 and json.loads(result["itemsJson"]) == [RECEIPT] * 16
                failure, = result["failures"]
                assert "item 15:" in failure["error"] and "403" in failure["error"]
            else:
                assert len(calls) == 16 and result["status"] == "failed"
        mode = "overflow"
        calls.clear()
        result = api.run(call, kind, dict(READ, credential=generic), [ITEM] * 17)
        assert len(calls) == 16 and result["status"] == "failed" and "100,000" in result["error"], result.get("error")
        print("Invalid flag, error collection and stop, and aggregate item overflow passed", flush=True)
        calls.clear()

        def withdraw():
            call("PluginService/SetPluginActivation", **dict(activation, operations=[
                dict(kind=kind, operation="http-alternative", approved=False)]))

        result = api.resume_snapshot(call, kind, dict(APPEND, credential=generic), [ITEM], before_resume=withdraw)
        assert result["status"] == "failed" and not calls
        call("PluginService/SetPluginActivation", **http)
        call("PluginService/SetPluginActivation", **dict(http, approvedTypes=[]))
        blocked(READ, accounts["read"])
        other = call("TeamService/CreateTenant", name="Second", slug="second")["tenantId"]
        call("TeamService/SwitchTenant", tenantId=other)
        assert not call("PluginService/ListPlugins").get("plugins")
        try:
            api.run(call, kind, dict(APPEND, credential=generic), [ITEM])
        except RuntimeError as err:
            assert "access-" not in str(err)
        else:
            raise AssertionError("foreign tenant admitted Sheets")
        assert not calls
        if args.export_smoke:
            args.export_smoke.write_text(json.dumps(smoke, ensure_ascii=False, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wormation", type=Path, default=Path("../../wormation"))
    parser.add_argument("--bundle", type=Path, default=Path("target/google-sheets.wormation-plugin"))
    parser.add_argument("--legacy-provider", type=Path, default=Path("../credential-provider-google/google.wormation-plugin"))
    parser.add_argument("--previous", type=Path, help="Released 0.1.0, 0.2.0 or 0.3.0 bundle for upgrade and rollback")
    parser.add_argument("--marketplace", action="store_true")
    parser.add_argument("--export-smoke", type=Path)
    args = parser.parse_args()
    sys.path.insert(0, str(args.wormation.resolve() / "crates/plugin-host/fixtures"))
    import integration as api
    import consent
    check(args)
