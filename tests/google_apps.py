"""Verify one tenant client and five independent grants on loopback.

Run after mock_worker.py and packing each sibling plugin to target/<id>.wormation-plugin.
Pass an alternate Sheets bundle as the first argument when testing a candidate.
"""
import json
import sys
import tomllib
from pathlib import Path
from urllib.parse import parse_qs

PLUGINS = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(PLUGINS.parent / "wormation/crates/plugin-host/fixtures"))
import consent
import integration as api


SERVICES = {
    "google-calendar": "calendar.events.readonly calendar.calendarlist.readonly",
    "google-sheets": "spreadsheets.readonly",
    "gmail": "gmail.readonly",
    "google-drive": "drive.file",
    "youtube": "youtube.readonly",
}


def check(sheets_bundle=None):
    oauth = consent.OAuth("https://oauth2.googleapis.com")
    requests = []

    def respond(method, path, headers, raw):
        if path == "/token":
            params = parse_qs(raw.decode())
            assert params["client_id"] == ["shared-client"]
            assert params["client_secret"] == ["fixture-secret"]
            return oauth.exchange(method, path, headers, raw)
        requests.append(path)
        assert method == "GET" and headers["x-fixture-origin"] == "https://youtube.googleapis.com"
        assert headers["Authorization"] == "Bearer renewed-refresh-youtube"
        return 200, {"items": []}

    with api.tenant(respond) as call:
        for name in ["google-0.1.0", "google-sheets-0.2.0"]:
            manifest = tomllib.loads(Path(__file__).with_name(name + ".toml").read_text())
            try:
                call("PluginService/UploadPlugin", manifestJson=json.dumps(manifest))
            except RuntimeError as err:
                assert "shared Google provider is retired" in str(err), err
            else:
                raise AssertionError("retired package admitted")
        assert not call("PluginService/ListPlugins").get("plugins")
        app = call("CredentialService/CreateOAuthApp", providerId="google", name="Google",
                   clientId="shared-client", clientSecret="fixture-secret")["app"]["id"]
        accounts = {}
        kinds = {}
        for service, scopes in SERVICES.items():
            bundle = PLUGINS / ("plugin-" + service) / "target" / (service + ".wormation-plugin")
            if service == "google-sheets" and sheets_bundle:
                bundle = sheets_bundle
            plugin = api.install(call, bundle)
            assert plugin["package"] == service and not plugin.get("providerPin")
            if service == "google-sheets":
                recipe, = [r for r in plugin["credentialRequests"] if r["origin"] == "https://sheets.googleapis.com"]
                kinds[service], = [k for k in plugin["kinds"] if ".sheets.values@" in k]
            else:
                recipe, = plugin["credentialRequests"]
                kinds[service], = plugin["kinds"]
            consent.activate(call, plugin, [recipe["id"]], enabled=True)
            saved = call("CredentialService/CreateCredential", name=service, type=recipe["id"],
                         oauthAppId=app)["credential"]
            assert saved["oauthAppId"] == app and "shared-client" not in json.dumps(saved)
            accounts[service] = saved["id"]
            scope = " ".join("https://www.googleapis.com/auth/" + s for s in scopes.split())
            oauth.authorize(call, saved["id"], service, "https://accounts.google.com/o/oauth2/v2/auth",
                            scope, expires=1 if service == "youtube" else 3600)
        shared, = call("CredentialService/ListOAuthApps")["apps"]
        assert int(shared["credentialCount"]) == len(SERVICES) == len(set(accounts.values()))
        assert not requests
        for service, account in accounts.items():
            if service == "youtube":
                continue
            try:
                result = api.run(call, kinds["youtube"], dict(credential=account), [{}])
            except RuntimeError as err:
                assert "credential" in str(err).lower(), err
            else:
                assert result["status"] == "failed"
        assert not requests and not oauth.refreshes
        result = api.run(call, kinds["youtube"], dict(credential=accounts["youtube"]), [{}])
        assert result["status"] == "succeeded" and len(requests) == 1
        assert oauth.refreshes == ["refresh-youtube"]
        print("Five grants, one Google client, cross-service denial and isolated refresh passed")


if __name__ == "__main__":
    check(Path(sys.argv[1]) if len(sys.argv) > 1 else None)
