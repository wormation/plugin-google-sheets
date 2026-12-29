"""Offline Marketplace preflight. Run after build.sh, or pass an exact release bundle."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tomllib


def access(manifest):
    assert manifest["id"] == "google-sheets" and manifest["protocol"] == "0.3.0"
    assert not manifest.get("requires_provider") and not Path("provider.toml").exists()
    assert not any(manifest.get(k) for k in ("tenant_hosts", "hosts_from_credentials", "http_credential"))
    assert sorted(manifest["hosts"]) == [
        "accounts.google.com", "oauth2.googleapis.com", "sheets.googleapis.com", "www.googleapis.com"
    ]
    assert sorted(manifest["credential_bindings"], key=lambda b: b["type"]) == [
        dict(type="deletion", kinds=["sheets.deleteSpreadsheet"], required=True),
        dict(type="sheets", kinds=["sheets.values"], required=True),
    ]
    deletion, sheets = sorted(manifest["credential_types"], key=lambda c: c["id"])
    for credential in (sheets, deletion):
        auth = credential["auth"]
        assert auth["kind"] == "oauth2_authorization_code"
        assert auth["authorization_url"] == "https://accounts.google.com/o/oauth2/v2/auth"
        assert auth["token_url"] == "https://oauth2.googleapis.com/token"
    assert sheets["id"] == "sheets" and sheets["origin"] == "https://sheets.googleapis.com"
    field, = [f for f in sheets["fields"] if f["name"] == "access"]
    assert field["default"] == "read"
    scope = "https://www.googleapis.com/auth/spreadsheets"
    assert sheets["auth"]["permissions"] == [
        dict(value="read", scope=scope + ".readonly", routes=[dict(method="GET", path="/v4/spreadsheets")]),
        dict(value="edit", scope=scope, routes=[
            dict(method=m, path="/v4/spreadsheets") for m in ("GET", "POST", "PUT")]),
    ]
    assert sheets["auth"]["lookup"] == dict(
        path="/v4/spreadsheets/{spreadsheet}", access=["read", "edit"],
        id_url_prefix="https://docs.google.com/spreadsheets/d/")
    assert deletion["id"] == "deletion" and deletion["origin"] == "https://www.googleapis.com"
    assert deletion["auth"]["scope"] == "https://www.googleapis.com/auth/drive.file"
    assert deletion["auth"]["routes"] == [
        dict(method=m, path="/drive/v3/files") for m in ("GET", "DELETE")]
    grants = {
        "sheets.values": {"expressions", "batch", "http", "http-body-10m", "http-alternative",
                          "choices:tab", "choices:columns", "choices:sheetId"},
        "sheets.deleteSpreadsheet": {"expressions", "batch", "http"},
        "sheets.rowAdded": {"callback-trigger"},
        "sheets.rowUpdated": {"callback-trigger"},
        "sheets.rowChanged": {"callback-trigger"},
    }
    assert set(manifest["kinds"]) == manifest["execution"].keys() == grants.keys()
    for kind, policy in manifest["execution"].items():
        assert policy["automatic_retry"] is False
        assert set(policy["requires"]) == grants[kind], kind


def examples(manifest, digest):
    expected = {f"tenantpkg.google-sheets.{kind}@{manifest['version']}:{digest}" for kind in manifest["kinds"]}
    for path in ("smoke.json", "smoke-actions.json"):
        for flow in json.loads(Path(path).read_bytes())["flows"]:
            node, = [n for n in flow["definition"]["nodes"] if n["type"].startswith("tenantpkg.")]
            assert node["type"] in expected, f"{path}: stale or duplicate pin; regenerate from the tested bundle"
            expected.remove(node["type"])
            if ".values@" in node["type"]:
                assert node["config"]["operation"] == "read"
            if ".deleteSpreadsheet@" in node["type"]:
                assert node["config"]["confirm"] is False and node["config"]["spreadsheet"] == "fixture-only"
    assert not expected, f"Missing smoke flows: {sorted(expected)}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, help="Check a downloaded bundle instead of plugin.wasm")
    args = parser.parse_args()
    manifest = tomllib.loads(Path("manifest.toml").read_text())
    assert manifest["version"] == tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
    access(manifest)
    if args.bundle:
        data = args.bundle.read_bytes()
        bundle = json.loads(data)
        access(bundle["manifest"])
        assert manifest["version"] == bundle["manifest"]["version"]
        assert sorted(manifest["kinds"]) == sorted(bundle["manifest"]["kinds"])
        component = base64.b64decode(bundle["component"], validate=True)
        print("Bundle SHA-256:", hashlib.sha256(data).hexdigest())
    else:
        component = Path("plugin.wasm").read_bytes()
    subprocess.run(["wasm-tools", "validate"], input=component, check=True)
    wit = subprocess.check_output(["wasm-tools", "component", "wit"], input=component).decode()
    assert "export wormation:node/node@0.3.0;" in wit and "import wasi:" not in wit
    digest = hashlib.sha256(component).hexdigest()
    print("Component SHA-256:", digest)
    # Check release pins on a tag and on the uploaded CI candidate. Local
    # development builds on other platforms can have a different digest.
    if args.bundle or os.getenv("GITHUB_REF_TYPE") == "tag":
        examples(manifest, digest)
        print("Smoke pins passed.")
    print("Sheets and Drive access and protocol passed. Live Google checks are separate.")


if __name__ == "__main__":
    main()
