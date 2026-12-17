# Google Sheets for Wormation

`sheets.values` reads cells or appends rows with the Google Sheets v4 API.
Upgrade all servers and workers to a build **newer than v0.32.0** supporting
`http-alternative` (tested at `d375c78`) and activate protocol 0.3.

## Connect

Verify both package checksums against their release assets. Install
[Google credentials v0.1.0](https://github.com/wormation/credential-provider-google/releases/tag/v0.1.0)
first, then this consumer. Approve only `accounts.google.com`,
`oauth2.googleapis.com` and `sheets.googleapis.com`. Choose a connection:

- **Google consent:** Enable the Sheets API, register the Wormation redirect
  URI on a Google Cloud web client and approve the matching type on both
  packages. Choose `sheets_read` (`spreadsheets.readonly`) for reads or
  `sheets` (`spreadsheets`) for append and read. Authorize the account and
  explicitly link it to this version under **Manage capabilities → Reuse
  existing credentials**. No HTTP alternative grant is needed.
- **Existing HTTP credential:** Approve the `http-alternative` operation for
  this installed kind and select a compatible credential bound to exactly
  `https://sheets.googleapis.com`. A missing or revoked Google account never
  falls back to HTTP. The worker keeps secrets out of the guest.

## Run

Import `smoke.json`, bind a linked read account and supply an item such as
`{"sheet":"YOUR_SPREADSHEET_ID","cells":"'Sales Q1'!A1:C2"}`.
The default operation is `read`. For `append`, supply a JSON body such as
`{"values":[["Alice",2,true]]}` or a body expression like `{{ $json.data }}`.
Query pairs retain their order. Append adds `valueInputOption=RAW` unless
already supplied; set it to `USER_ENTERED` to let Sheets interpret values.
Each input returns `{status,headers,body}`, including the original append
receipt. Responses are limited to 10 MiB. Check the sheet before retrying
an uncertain append to avoid duplicate rows.

Review replacements in a draft and publish explicitly. To roll back, restore
and republish the native revision. Keep pinned versions and grants available
for pending runs.

## Verify

With Rust, `wasm32-unknown-unknown`, `wasm-tools`, a compatible debug server
and the core `crates/plugin-host/fixtures/mock_worker.py` build:

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
sh build.sh
../../wormation-google-238/target/debug/wormation-server plugin pack \
  --manifest manifest.toml --provider-manifest provider.toml \
  --component plugin.wasm --output target/google-sheets.wormation-plugin
python3 -B parity.py --wormation ../../wormation-google-238 --provider PATH_TO_GOOGLE_BUNDLE
```

The disposable worker routes OAuth and Sheets requests to loopback. Use
`--bundle PATH --export-smoke smoke.json` for a CI candidate. Add
`--marketplace --migration` after publication with the matching host catalog.

Releases use the [Wormation release action](https://github.com/wormation/plugin-release-action) on version tags matching the package manifest.
