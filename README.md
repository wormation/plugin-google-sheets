# Google Sheets for Wormation

`sheets.values` reads cells or appends rows with the Google Sheets v4 API.
**0.2.0 is a breaking update:** by default the next node receives the
ValueRange or append receipt directly. See [Upgrade from 0.1.0](#upgrade-from-010).
Upgrade all servers and workers to **Wormation v0.33.0 or later** supporting
`http-alternative` and activate protocol 0.3. The 0.2.0 candidate was tested
with Wormation 0.49.0 (`ef33130`).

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

Import `smoke.json` with the matching component digest, bind a linked read
account and supply `{"sheet":"YOUR_SPREADSHEET_ID","cells":"'Sales Q1'!A1:C2"}`.
Use a range with a populated second cell. The Edit Fields step reads
`{{ $json.values[0][1] }}` into `mapped`. A read returns one ValueRange
per input, preserving the two-dimensional array and cell types. An empty
range can omit `values` entirely; check for it before indexing.
The default operation is `read`. For `append`, supply a JSON body such as
`{"values":[["Alice",2,true]]}` or a body expression like `{{ $json.data }}`.
Query pairs retain their order. Append adds `valueInputOption=RAW` unless
already supplied; set it to `USER_ENTERED` to let Sheets interpret values.
One multi-row append returns one complete receipt. Read the row count with
`{{ $json.updates.updatedRows }}`. Leave **Retry on failure** off for appends.
The guest sends one request per valid input. A lost reply or output limit
can mean the rows were written. Check the sheet before rerunning a batch.

## Upgrade from 0.1.0

1. Keep the provider, previous plugin, credentials and grants available for
   pinned flows and queued runs. Install, approve, enable and link 0.2.0
   separately. The native replacement catalog continues to target 0.1.0.
2. Review the exact version and digest in a draft. Replace
   `{{ $json.body.values[0][1] }}` with `{{ $json.values[0][1] }}` and
   `{{ $json.body.updates.updatedRows }}` with `{{ $json.updates.updatedRows }}`.
   To keep existing mappings or inspect metadata, check **Raw data (full
   response)**. This returns one redacted `{status,headers,body}` per success,
   even for `[]`. `useRawData` is a static boolean (default `false`); it
   leaves the append payload and `valueInputOption=RAW` unchanged.
3. Check downstream item counts before enabling writes. Only a top-level
   array splits, once, in order; `[]` skips downstream actions. Non-object
   elements and scalar replies use `value`; a null or empty reply yields
   `{}`. Each HTTP response is limited to 10 MiB. Across batch windows the
   node allows 100,000 items and 16 MiB of serialized output per execution.
   Smaller host limits still apply.
4. Save, reopen and test the draft, then publish after approval. To roll
   back, restore and republish the previous revision without replaying writes.

## Verify

With Rust, `wasm32-unknown-unknown`, `wasm-tools`, Docker, GitHub CLI, the
core checkout's `buf`, debug server and `crates/plugin-host/fixtures/mock_worker.py`
build at the same revision, run from a clean target directory:

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
sh build.sh
wasm-tools validate plugin.wasm
wasm-tools component wit plugin.wasm
../../wormation/target/debug/wormation-server plugin pack \
  --manifest provider.toml --output target/google.wormation-plugin
../../wormation/target/debug/wormation-server plugin pack \
  --manifest manifest.toml --provider-manifest provider.toml \
  --component plugin.wasm --output target/google-sheets.wormation-plugin
gh release download v0.1.0 --repo wormation/plugin-google-sheets \
  --pattern '*.wormation-plugin' --output target/released.wormation-plugin
python3 -B parity.py --previous target/released.wormation-plugin --export-smoke smoke.json
```

SDK 0.3.0 uses `guest-v3` and exports `wormation:node/node@0.3.0`.
The disposable worker routes OAuth and Sheets requests to loopback. The
fixture checks the released 0.1.0 checksum before testing the draft upgrade
and rollback. Omit `--export-smoke` to verify the checked-in pin. Use
`--bundle PATH --export-smoke smoke.json` to refresh it for the CI artifact.
Use `--marketplace` with published bundles only; `--migration` requires a
host catalog explicitly targeting that exact candidate.

Releases use the [Wormation release action](https://github.com/wormation/plugin-release-action) on version tags matching the package manifest.
