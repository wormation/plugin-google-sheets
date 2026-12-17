"""Compare installed Sheets with integration.sheets using loopback transport only."""
import argparse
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
            return 200, {"range": ITEM["cells"], "majorDimension": "ROWS"}
        if mode == "denied":
            return 403, {"error": "access-generic"}
        if mode == "invalid":
            return 200, b"not-json"
        if mode in ("limit", "oversize"):
            return 200, b"{}".ljust(10 * 1024 * 1024 + int(mode == "oversize"))
        return 200, RECEIPT if method == "POST" else ITEM["data"]

    with api.tenant(respond) as call:
        def bearer(origin):
            return call("CredentialService/CreateCredential", name="Bearer " + origin, type="httpBearer",
                        fields=dict(origin=origin, token="access-generic"))["credential"]["id"]

        generic = bearer(ORIGIN)
        wrong = bearer("https://other.invalid")
        rows = api.native_resume(call, NATIVE, dict(READ, credential=generic), [ITEM])
        assert rows[0]["body"] == ITEM["data"]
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
        plugin = api.install(call, args.bundle, "wormation/plugin-google-sheets" if args.marketplace else None)
        kind, = plugin["kinds"]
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
        for action, config in [("read", READ), ("append", APPEND)]:
            expected = action
            result = api.run(call, kind, dict(config, credential=accounts[action]), [ITEM])
            assert result["status"] == "succeeded", result.get("error")
            assert json.loads(result["itemsJson"])[0]["body"] == (RECEIPT if action == "append" else ITEM["data"])
        expected = "generic"
        call("PluginService/SetPluginActivation", **http)
        blocked(APPEND, accounts["read"])
        blocked(READ, wrong)
        smoke = {"format": 1, "variables": {}, "flows": [{
            "key": "6f96e64e-4efb-42da-bb66-4a25293dfcfe", "name": "Google Sheets · read cells",
            "credentials": [{"type": types["read"], "name": "Sheets read"}],
            "settings": {"tags": ["node-smoke-test"]},
            "definition": {"edges": [{"from": "start", "to": "read"}], "nodes": [
                {"id": "start", "type": "trigger.start", "position": {"x": 0, "y": 0}, "config": {}},
                {"id": "read", "type": kind, "position": {"x": 270, "y": 0},
                 "config": dict(READ, operation="read", credential="rustmation:credential:0")}
            ]}}]}
        if args.marketplace:
            assert json.loads(Path("smoke.json").read_text()) == smoke
        flow_id, = call("VersionService/ImportBundle", bundleJson=json.dumps(smoke))["flowIds"]
        saved = call("FlowService/GetFlow", id=flow_id)["flow"]
        node, = [n for n in saved["nodes"] if n["type"] == kind]
        assert json.loads(node["configJson"])["credential"] == accounts["read"]
        for mode, config, count, ok in [
            ("read", READ, 1, True), ("empty", READ, 1, True),
            ("segments", dict(READ, spreadsheet="a/b", range="a%2Fb ?#"), 1, True),
            ("append", APPEND, 1, True),
            ("explicit", dict(APPEND, query=[dict(name="valueInputOption", value="{{ $json.option }}"),
                                              dict(name="fields", value="a"), dict(name="fields", value="b")]), 1, True),
            ("missing", dict(READ, range=""), 0, False), ("dot", dict(READ, range=".."), 0, False),
            ("malformed", dict(APPEND, body="{"), 0, False), ("invalid", READ, 1, False),
            ("denied", APPEND, 1, False), ("limit", READ, 1, True), ("oversize", READ, 1, False),
            ("batch", READ, 16, True)
        ]:
            pair = []
            for node in [NATIVE, kind]:
                calls.clear()
                result = api.run(call, node, dict(config, credential=generic), [ITEM] * (16 if mode == "batch" else 1))
                assert "access-" not in json.dumps(result) and "sentinel" not in json.dumps(result)
                assert len(calls) == count and result["status"] == ("succeeded" if ok else "failed"), (
                    mode, node, len(calls), result.get("error"))
                rows = json.loads(result.get("itemsJson") or "[]")
                for row in rows:
                    row["headers"].pop("date", None)
                pair.append((calls.copy(), rows))
            assert pair[0] == pair[1], mode
            if mode in ("append", "explicit"):
                method, path, _, body = calls[0]
                url = urlsplit(path)
                assert method == "POST" and url.path.endswith("/values/'Sales%20Q1'!A1:C2:append")
                assert parse_qs(url.query)["valueInputOption"] == ["RAW" if mode == "append" else "USER_ENTERED"]
                assert json.loads(body) == ITEM["data"] and rows[0]["body"] == RECEIPT
            print(mode, count, "requests per implementation", flush=True)
        calls.clear()

        def withdraw():
            call("PluginService/SetPluginActivation", **dict(activation, operations=[
                dict(kind=kind, operation="http-alternative", approved=False)]))

        result = api.resume_snapshot(call, kind, dict(APPEND, credential=generic), [ITEM], before_resume=withdraw)
        assert result["status"] == "failed" and not calls
        call("PluginService/SetPluginActivation", **http)
        if args.migration:
            # The shared helper revokes approvedTypes; HTTP uses an operation grant instead.
            def migration_call(method, **params):
                if method == "PluginService/SetPluginActivation" and not params["approvedTypes"]:
                    return withdraw()
                return call(method, **params)

            migration_call.url = call.url
            for config in (READ, APPEND):
                api.migration(migration_call, [(NATIVE, generic), (kind, generic)], config, http)
            assert not calls
            api.check_second_version(call, args.bundle, activation, flow_id)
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
    parser.add_argument("--wormation", type=Path, default=Path("../../wormation-google-238"))
    parser.add_argument("--bundle", type=Path, default=Path("target/google-sheets.wormation-plugin"))
    parser.add_argument("--provider", type=Path, default=Path("../credential-provider-google/target/release-0.1.0/google-0.1.0.wormation-plugin"))
    parser.add_argument("--marketplace", action="store_true")
    parser.add_argument("--migration", action="store_true")
    parser.add_argument("--export-smoke", type=Path)
    args = parser.parse_args()
    sys.path.insert(0, str(args.wormation.resolve() / "crates/plugin-host/fixtures"))
    import integration as api
    import consent
    check(args)
