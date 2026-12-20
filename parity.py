"""Compare installed Sheets with integration.sheets using loopback transport only."""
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
NATIVE = "integration.sheets"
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
PREVIOUS_SHA = "b56e7345ef64320e11acbf5344908480ae2fbc79307001f290a9fedbc4e99b13"


def mapping(path):
    return dict(keepOnlySet=True, assignments=[dict(name="mapped", value="{{ $json." + path + " }}")])


def save_and_reopen(call, flow):
    saved = call("FlowService/SaveFlow", flow=flow, expectedDraftVersion=flow["draftVersion"])["flow"]
    reopened = call("FlowService/GetFlow", id=flow["id"])["flow"]
    assert saved["nodes"] == reopened["nodes"]
    return reopened


def draft(call, flow, calls, items, expected):
    calls.clear()
    run = call("RunService/StartRun", flowId=flow["id"], draft=flow, inputJson=json.dumps(items))["runId"]
    call("RunService/WatchRun", runId=run)
    state = call("RunService/GetRun", runId=run)["state"]["run"]
    assert state["status"] == "succeeded", state.get("error")
    result = call("RunService/GetNodeData", runId=run, nodeId="out", side="DATA_SIDE_OUTPUT")
    assert int(result.get("total", 0)) == len(expected)
    assert json.loads(result.get("itemsJson") or "[]") == [{"mapped": value} for value in expected]
    assert len(calls) == len(items)


def legacy_pin(call, bundle, credential, calls):
    assert hashlib.sha256(bundle.read_bytes()).hexdigest() == PREVIOUS_SHA
    old = api.install(call, bundle)
    source, = old["kinds"]
    assert old["version"] == "0.1.0"
    call("PluginService/SetPluginActivation", package=old["package"], version=old["version"],
         installation=old["installation"], enabled=True, hosts=HOSTS, acknowledgeUnsigned=True,
         approvedTypes=list(recipes(old).values()),
         operations=[dict(kind=source, operation="http-alternative", approved=True)])
    flow = call("FlowService/CreateFlow", name="Sheets 0.1.0 upgrade")["flow"]
    start, = flow["nodes"]
    flow.update(nodes=[start, dict(id="read", type=source, configJson=json.dumps(dict(READ, credential=credential))),
                       dict(id="out", type="core.set", configJson=json.dumps(mapping("body.values[0][1]")))],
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
    assert diagnostic["status"] == "Ready" and "Added: useRawData" in diagnostic["changes"], diagnostic
    patch, = review["patch"]
    assert patch["target"] == target
    step.update(type=target, configJson=patch["configJson"])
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
    print("0.1.0 pin, reviewed upgrade, draft mapping, publication and rollback passed", flush=True)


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

    def respond(method, path, headers, raw):
        if path == "/token":
            return oauth.exchange(method, path, headers, raw)
        calls.append((method, path, headers.get("Content-Type"), raw))
        assert headers["x-fixture-origin"] == ORIGIN
        assert headers["Authorization"] == "Bearer access-" + expected
        if mode == "empty":
            return 200, EMPTY
        if mode == "mixed":
            return 200, [] if len(calls) == 1 else MIXED
        if mode == "empty-list":
            return 200, []
        if mode == "overflow":
            return 200, [0] * 99986 if len(calls) == 16 else {}
        if mode == "lost":
            return None, None
        if mode == "denied" or (mode == "collect" and len(calls) == 16):
            return 403, {"error": "access-generic"}
        if mode == "echo":
            return 200, {"id": "access-generic"}, {"x-echo": "access-generic"}
        if mode == "invalid":
            return 200, b"not-json"
        if mode in ("limit", "oversize"):
            return 200, b"{}".ljust(10 * 1024 * 1024 + int(mode == "oversize"))
        return 200, RECEIPT if method == "POST" else RANGE

    with api.tenant(respond) as call:
        def bearer(origin):
            return call("CredentialService/CreateCredential", name="Bearer " + origin, type="httpBearer",
                        fields=dict(origin=origin, token="access-generic"))["credential"]["id"]

        generic = bearer(ORIGIN)
        wrong = bearer("https://other.invalid")
        rows = api.native_resume(call, NATIVE, dict(READ, credential=generic), [ITEM])
        assert rows[0]["body"] == RANGE
        calls.clear()
        provider = api.install(call, args.provider, "wormation/credential-provider-google" if args.marketplace else None)
        types = recipes(provider)
        consent.activate(call, provider, list(types.values()), hosts=HOSTS)
        accounts = {}
        for action, recipe in types.items():
            accounts[action] = call("CredentialService/CreateCredential", type=recipe,
                                    name="Sheets " + action, fields=dict(client_id="fixture",
                                    client_secret="sentinel"))["credential"]["id"]
            oauth.authorize(call, accounts[action], action, AUTH, SCOPES[action])
        if args.previous:
            pinned = legacy_pin(call, args.previous, generic, calls)
        plugin = api.install(call, args.bundle, "wormation/plugin-google-sheets" if args.marketplace else None)
        kind, = plugin["kinds"]
        component = base64.b64decode(json.loads(args.bundle.read_bytes())["component"], validate=True)
        assert kind == "tenantpkg.google-sheets.sheets.values@0.2.0:" + hashlib.sha256(component).hexdigest()
        targets = recipes(plugin)
        assert plugin["providerPin"] == provider["providerPin"] and len(plugin["credentialRequests"]) == 2
        print(kind, "consumer", targets, "provider", types, hashlib.sha256(args.bundle.read_bytes()).hexdigest(), flush=True)
        activation = dict(package="google-sheets", version=plugin["version"], installation=plugin["installation"],
                          enabled=True, hosts=HOSTS, approvedTypes=list(targets.values()), acknowledgeUnsigned=True)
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
        blocked(READ, generic)
        blocked(READ, accounts["read"])
        candidates = call("PluginService/ListPluginCredentials", package=plugin["package"],
                          version=plugin["version"])["candidates"]
        changes = []
        for action, account in accounts.items():
            row, = [c for c in candidates if c["id"] == account]
            assert row["targetType"] == targets[action] and not row.get("linked")
            changes.append(dict(id=account, targetType=row["targetType"], revision=row["revision"], grant=True))
        call("PluginService/SetPluginActivation", **activation, changes=changes)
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
            "credentials": [{"type": types["read"], "name": "Sheets read"}],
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
        for mode, config, count, ok in [
            ("read", READ, 1, True), ("empty", READ, 1, True),
            ("segments", dict(READ, spreadsheet="a/b", range="a%2Fb ?#"), 1, True),
            ("append", APPEND, 1, True),
            ("explicit", dict(APPEND, query=[dict(name="valueInputOption", value="{{ $json.option }}"),
                                              dict(name="fields", value="a"), dict(name="fields", value="b")]), 1, True),
            ("missing", dict(READ, range=""), 0, False), ("dot", dict(READ, range=".."), 0, False),
            ("malformed", dict(APPEND, body="{"), 0, False), ("invalid", READ, 1, False),
            ("denied", APPEND, 1, False), ("limit", READ, 1, True), ("oversize", READ, 1, False),
            ("batch", READ, 16, True), ("mixed", READ, 2, True), ("lost", APPEND, 1, False),
            ("echo", READ, 1, True),
        ]:
            runs = []
            items = [ITEM] * max(1, count)
            for node, options in [(NATIVE, {}), (kind, {"useRawData": True}), (kind, {})]:
                calls.clear()
                result = api.run(call, node, dict(config, credential=generic, **options), items)
                assert "access-" not in json.dumps(result) and "sentinel" not in json.dumps(result)
                assert len(calls) == count and result["status"] == ("succeeded" if ok else "failed"), (
                    mode, node, len(calls), result.get("error"))
                rows = json.loads(result.get("itemsJson") or "[]")
                if node == NATIVE or options:
                    for row in rows:
                        row["headers"].pop("date", None)
                runs.append((calls.copy(), rows))
            assert runs[0] == runs[1] and runs[0][0] == runs[2][0], mode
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
            print(mode, count, "requests per implementation", flush=True)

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
        if args.migration:
            for action, config in (("read", READ), ("append", APPEND)):
                api.migration(call, [(NATIVE, generic), (kind, generic)], config, http)
                call("PluginService/SetPluginActivation", **activation)
                api.migration(call, [(NATIVE, generic), (kind, accounts[action])], config, activation)
                call("PluginService/SetPluginActivation", **http)
            assert not calls
        consent.activate(call, provider, [], hosts=HOSTS)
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
    parser.add_argument("--provider", type=Path, default=Path("target/google.wormation-plugin"))
    parser.add_argument("--previous", type=Path, help="Released 0.1.0 bundle for upgrade and rollback")
    parser.add_argument("--marketplace", action="store_true")
    parser.add_argument("--migration", action="store_true")
    parser.add_argument("--export-smoke", type=Path)
    args = parser.parse_args()
    sys.path.insert(0, str(args.wormation.resolve() / "crates/plugin-host/fixtures"))
    import integration as api
    import consent
    check(args)
