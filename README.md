# <img src="icons/sheets.svg" width="36" height="36" alt=""> Google Sheets for Wormation

Use **Google Sheets** (`sheets.values`) to create spreadsheets, manage tabs,
read and write rows, and delete rows or columns. **Delete spreadsheet** is a
separate node with its own Drive permission. Three [row triggers](#row-triggers)
start flows when rows appear or change.

Version 0.3.1 includes its own credentials. Use Wormation **0.77.0 or later**
for the server, workers and Admin UI to support selectable OAuth permissions
and column mapping. Existing 0.2.0 read and append mappings keep their output
shape. For older workflows see [Upgrade from 0.1.0](#upgrade-from-010).

## Connect

Verify the package checksum. In Marketplace, open `wormation/plugin-google-sheets`
and review the exact version. The package requests four hosts. For normal Sheets
use, approve only `accounts.google.com` (consent), `oauth2.googleapis.com`
(token exchange and refresh) and `sheets.googleapis.com` (Sheets API and
lookups). Leave `www.googleapis.com` and the separate Drive credential
disabled unless you need [Delete spreadsheet](#delete-spreadsheet).
No shared credential provider is required. Choose a connection:

- **Google consent:** Enable the Sheets API, register the Wormation redirect
  URI on a Google Cloud web client, approve the Sheets credential and enable
  the plugin. Select **Use OAuth app** for a Google client registered under
  **Admin settings → OAuth apps**, or enter the client ID and secret. Choose
  **Read only** (`spreadsheets.readonly`, default) or **Read and write**
  (`spreadsheets`) for reads and writes. Authorize the account. To change
  access, create a new credential.
- **Existing HTTP credential:** Approve the `http-alternative` operation for
  this installed kind and select a compatible credential bound to exactly
  `https://sheets.googleapis.com`. A missing or revoked Google account never
  falls back to HTTP. The worker keeps secrets out of the guest.

## Run

Paste a `https://docs.google.com/spreadsheets/d/…/edit` link or enter the
spreadsheet ID. Approve `choices:tab` to search tab names with either Sheets
access level. Only the spreadsheet ID is taken from the link. Choose a tab
and enter `A1:C2`, or leave the tab blank and enter `'Sales Q1'!A1:C2`.
For dynamic spreadsheets, map the tab name or the qualified range directly.
Discovery reads titles from Sheets without Drive access.

For **Delete sheet** and **Delete rows or columns from sheet**, approve the
separate `choices:sheetId` lookup. Enter a spreadsheet link or ID, then search
**Sheet ID (gid)** by tab name. Selecting a result stores its numeric ID.
This lookup reads only tab titles and IDs. Without lookup approval or with a
mapped spreadsheet, type the tab's `gid` (including `0`) or map a value such
as `{{ $json.sheetId }}`. Verify the target before confirming deletion.

New **Get row(s) in sheet** nodes use the first row of the range as column names.
For example, read `A1:B4` with `Col1` and `Col2` in the first row:

```json
[
  {"Col1":"a","Col2":1},
  {"Col1":"b","Col2":2},
  {"Col1":"c","Col2":3}
]
```

Map `{{ $json.Col2 }}` or use `{{ $json["1"] }}` for a numeric header.
Empty data rows are skipped. Blank column names use `col_1`, `col_2`, etc.
Repeated names receive suffixes such as `_2`. Missing trailing cells
are empty strings. An empty or header-only range emits no items.

Leave the range blank to read the whole selected tab. Use **Add filter**
to match a column such as `Col2` against `2` or `{{ $json.id }}`. Comparisons
use the exact, case-sensitive text of each returned cell. Combine conditions
with **AND** or **OR**. Filters run locally on one response per input.

Under **Add option**, choose:

- **Data location on sheet**: set **Header row** and **First data row** using
  absolute sheet row numbers. For `A4:D30`, these default to 4 and 5.
- **Output formatting**: choose typed values (default), displayed text or
  formulas. Dates default to formatted text; choose serial numbers for date
  arithmetic. Google ignores the date setting for displayed values.
  Explicit `valueRenderOption` and `dateTimeRenderOption` query parameters win.
  Enable **Include row number** (`includeRowNumber: true`, off by default)
  to map `{{ $json.row_number }}` to the original sheet row, even after
  filtering or skipping empty rows. A sheet column named `row_number` keeps
  its name unless this option is enabled, when it becomes `row_number_2`.
- **When filter has multiple matches**: return the first match (default) or
  all matches in sheet order. Without filters, all data rows are returned.

Turn off **Use first row as column names** (`useHeaderRow: false`) to
keep every row as `{"values":["a","1"]}` and use `{{ $json.values[1] }}`.
Enable **Combine rows into one item**
for column-major data or to keep the full range. This is the behavior of
existing configurations without `combineRows` and of the smoke example.

Import `smoke.json` with the matching component digest, select an authorized read
account and supply `{"sheet":"YOUR_SPREADSHEET_ID","cells":"'Sales Q1'!A1:C2"}`.
Use a range with a populated second cell. The Edit Fields step reads
`{{ $json.values[0][1] }}` into `mapped`. A combined read returns one ValueRange
per input, preserving the two-dimensional array and cell types. An empty
range can omit `values` entirely; check for it before indexing.
The default operation is `read`. For `append` in **JSON (advanced)** mode, supply a JSON body such as
`{"values":[["Alice",2,true]]}` or a body expression like `{{ $json.data }}`.
Use **Additional query parameters** for one name and value per row. For
example, `valueRenderOption` with `FORMATTED_VALUE` returns displayed cell
text on reads and overrides the formatting setting. Query pairs retain
their order. JSON append adds `valueInputOption=RAW` unless
already supplied; set it to `USER_ENTERED` to let Sheets interpret values.
One multi-row append returns one complete receipt. Read the row count with
`{{ $json.updates.updatedRows }}`. Leave **Retry on failure** off for appends.
A lost reply or output limit can mean the rows were written. Check the sheet
before rerunning a batch. Automatic retries are disabled for the node.

## Write spreadsheets, tabs and rows

Each input requests one operation. Use a single input for a one-time change.
Check the target before confirming a destructive operation. Earlier writes
remain in effect if a later item fails.

### Map values by column

1. Select **Append row in sheet**, **Update row in sheet** or **Append or update row in sheet**
   with a **Read and write** account. Paste a spreadsheet URL or ID and
   choose a tab. Use one table starting in A1 with unique headers in row 1.
2. Choose **Map each column manually** (the default on new nodes) and
   **Load columns**. This requires `choices:columns` approval and literal
   spreadsheet and tab values. The worker reads only the first row for
   discovery. No additional Google OAuth permission is needed.
3. Under **Values to send**, drag an input field onto a column, enter text,
   or choose **Expression**. For example, map `ID` to `{{ $json.id }}` and
   `Quantity` to `{{ $json.qty }}`. Numbers and booleans retain their types.
   Leave a field blank to skip that cell. Each input writes one `RAW` row.
4. For **Update row in sheet**, set **Row number** to a number from 2
   onwards or map `{{ $json.row_number }}` from a read with row numbers
   enabled. Only that row is updated. For **Append or update row in sheet**,
   choose **Column to match on**, such as `ID`. Map a unique nonempty
   value to it. An existing ID updates its row. A new ID appends a row.

Only the selected mappings are saved. Click **Refresh columns** to see
other headers or review a changed order. A moved or missing mapped header
stops the write until corrected. The node checks headers and reads any
match keys together once per run. Use **JSON (advanced)** for a dynamic
target, missing lookup approval, more than 100 columns, a headerless sheet
or multi-row append. Saved configurations without `mappingMode` keep JSON.

| Operation | Settings and result |
| --- | --- |
| Create spreadsheet | Enter a title. Use `{{ $json.spreadsheetId }}` in the next node. |
| Create sheet | Enter the spreadsheet link or ID and the new tab title. Optionally enter up to 100 unique headers, one per line, or map an array. The new tab ID is in `{{ $json.sheetId }}` and `{{ $json.replies[0].addSheet.properties.sheetId }}`. |
| Clear sheet | Choose **Whole Sheet** (optionally **Keep First Row**), **Specific Rows** (start number and count), **Specific Columns** (start letter and count) or **Specific Range** (e.g. `B2:D10` on the selected tab). Confirm to remove values and formulas while preserving formatting and cell positions. |
| Delete sheet | Select the tab by name or enter its numeric ID and confirm removal of the entire tab. |
| Delete rows or columns from sheet | Select the tab or enter its ID, choose rows or columns, enter the first position and count, and confirm. Both row 1 and column A start at 1. Later cells shift up or left. |
| Update row in sheet | Select a tab and enter the absolute row number, for example `{{ $json.row_number }}` from a read with numbering enabled. |
| Append or update row in sheet | Choose a match column by name, or enter its letter in JSON mode. |

In **JSON (advanced)** mode, both update operations take **Row values (JSON)** as an array starting at
column A, such as `["ID-7","Ada",2]`. Values are written as `RAW`. Use `null`
to skip a cell and `""` to empty it. An update leaves trailing cells alone.

For append or update, keep a single contiguous table starting in A1 with
headers in row 1. With **Match column** `B`, the example matches `Ada`.
The node reads that column once from row 2 (up to 100,000 rows and 2 MiB).
It compares unformatted values as case-sensitive text. Use nonempty unique
keys of at most 256 bytes. Duplicate sheet keys stop the lookup. A repeated
input key or a different target fails that item. Avoid concurrent edits,
sorting or inserting rows between lookup and write: these calls are separate.

### Delete spreadsheet

Enable the Google Drive API, approve `www.googleapis.com` and the separate
**Google Sheets · Delete spreadsheet** credential, and authorize `drive.file`.
Google restricts this grant to files available to the app, such as files it
created or that the user opened with it. A pasted link alone grants no access.
Use the **Delete spreadsheet** node with one input, enter the URL or ID and
confirm. The node verifies the file ID and spreadsheet MIME type before
permanently deleting the file and all tabs. A successful empty reply yields `{}`.

## Row triggers

Use the included [RowEvents.gs](RowEvents.gs) in a private standalone Google
Apps Script project. It scans one tab every five minutes, including changes
made through the API. Choose the node and matching server `kind`:

| Node | `kind` |
| --- | --- |
| On row added | `sheets.rowAdded` |
| On row updated | `sheets.rowUpdated` |
| On row added or updated | `sheets.rowChanged` |

1. Approve `callback-trigger` for the chosen kind. Add an entry like this to
   the private `WORMATION_CALLBACK_APPS_FILE` JSON array on every server.
   Replace the placeholders. Use a unique application ID per route and two
   distinct random secrets. Restart the servers. Forward `/callbacks/` over
   HTTPS and exclude the URL from access logs.

   ```json
   [
     {
       "package": "google-sheets",
       "kind": "sheets.rowChanged",
       "applicationId": "orders",
       "tenantId": "<tenant UUID>",
       "subscriptionId": "<spreadsheet ID>",
       "callbackToken": "<32–128 URL-safe letters, digits, hyphens or underscores>",
       "verifyToken": "<16–128 bytes>"
     }
   ]
   ```

2. Link the tab's numeric `gid` as the callback account. For `gid=0`:

   ```sh
   wormation-server callback-account --package google-sheets --app orders --account 0 link
   ```

3. Add **On row added or updated** to the flow. Enter `orders` and `0`,
   connect a downstream node, publish and activate. Use `{{ $json.event.change }}`
   and `{{ $json.event.row.ID }}`. Events are unsigned (`verified: false`).
   Re-read the trusted spreadsheet by key before taking sensitive actions.
4. Put unique, nonempty headers in row 1 and a stable unique key in every
   populated row. In Apps Script, paste the sender and set **Project Settings
   → Script Properties**: `SPREADSHEET_ID` (same as `subscriptionId`),
   `SHEET_ID` (`0`), `KEY_COLUMN` (exact header, e.g. `ID`) and `CALLBACK_URL`
   (`https://your-host/callbacks/google-sheets/orders/<callbackToken>`).
   Do not share the script or put the secret URL in the flow.
5. Run `installRowEvents` once and grant access. The first scan records a
   baseline without emitting events. Add a row, run `scanRows`, then edit
   another cell in that row and scan again. Check for `added` and `updated`
   runs. To stop, remove the Apps Script timer and run the link command with
   `unlink` in place of `link`.

The sender detects net changes between scans. Moving a row alone produces no
event. A changed key counts as an addition. Deletions produce no event. Each
scan supports up to 2,000 data rows and 100 columns and sends up to 25 changes,
each at most 16 KiB including metadata. The next scan retries failed deliveries;
Wormation ignores identical callbacks for 24 hours. Monitor Apps Script
executions for errors and quotas. A successful HTTP response does not guarantee
a matching active flow. Changing the source, key header or URL resets the baseline.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| Consent warning or 401 | For an external OAuth app in Testing, add the account as a test user. Google may show a warning and refresh tokens for these scopes normally expire after seven days. Reconnect after expiry or revocation. |
| 403 or 404 | Check the spreadsheet ID, sharing, enabled APIs and account access. For writes, select a **Read and write** credential. A Drive deletion also requires app access to that file. |
| 400 or missing columns | Check the tab name and A1 range. For column discovery, use literal inputs, approve the lookup and check row 1 for unique names. |
| 429, service outage or lost reply | Wait for quota or service recovery. Check the target sheet before retrying a write to avoid duplicates. |
| Large read hits a limit | Sheets values reads have no page token. Request smaller A1 ranges, for example `A2:D1001` then `A1002:D2001`. Turn off **Use first row as column names** for chunks without headers. |

## Upgrade from 0.3.0

Keep v0.3.0 enabled for pinned workflows and queued runs. Install v0.3.1
and review its grants. The new `choices:sheetId` permission is optional.
It uses the same Sheets API and OAuth scopes. Review the upgrade in a draft,
select a Sheets connection for the new version, then save, reopen and test
a read before publishing. You can reuse the Google OAuth app when authorizing
the new connection.
Existing `sheetId` values, expressions and confirmation settings keep their
meaning. Restore the previous revision to roll back.

## Upgrade from 0.1.0

1. Keep the provider, previous plugin, credentials and grants available for
   pinned flows and queued runs. Install and enable 0.3.1, authorize its
   credential and select it in a draft. This also applies to 0.2.0 upgrades.
2. Review the exact version and digest in a draft. **Only for 0.1.0**, replace
   `{{ $json.body.values[0][1] }}` with `{{ $json.values[0][1] }}` and
   `{{ $json.body.updates.updatedRows }}` with `{{ $json.updates.updatedRows }}`.
   To keep existing mappings or inspect metadata, check **Raw data (full
   response)**. This returns one redacted `{status,headers,body}` per success,
   even for `[]`. `useRawData` is a static boolean (default `false`); it
   leaves the append payload and `valueInputOption=RAW` unchanged.
3. Check downstream item counts before enabling writes. In combined mode a top-level
   array splits, once, in order; `[]` skips downstream actions. Non-object
   elements and scalar replies use `value`; a null or empty reply yields
   `{}`. Read and append responses are limited to 10 MiB each; the other
   operations request at most 2 MiB per response. Across batch windows the
   node allows 100,000 items and 16 MiB of serialized output per execution.
   Smaller host limits still apply.
4. Save, reopen and test the draft, then publish after approval. To roll
   back, restore and republish the previous revision without replaying writes.

## Smoke flows

Import [smoke-actions.json](smoke-actions.json) with the matching plugin digest.
The three callback flows use tab `0` with application IDs `rowAdded`, `rowUpdated`
and `rowChanged`. Configure the corresponding routes as described above.
Add a row and then edit it in separate scans. Expect the combined trigger on
both scans and the other two only on their matching scan. The fourth flow
leaves deletion unconfirmed and uses a placeholder ID. Verify that it refuses
to run without confirmation. Use the loopback test for successful deletion.

## Verify

With Rust 1.99.0, `wasm32-unknown-unknown`, `wasm-tools` 1.264.0, Python 3.11+,
Node.js, Docker, GitHub CLI, the
core checkout's `buf`, debug server and `crates/plugin-host/fixtures/mock_worker.py`
build at the same revision, run from a clean target directory:

```sh
cargo fmt --check
cargo test --locked
node --test sender.test.mjs
cargo clippy --locked --all-targets -- -D warnings
sh build.sh
python3 check.py
../../wormation/target/debug/wormation-server plugin pack \
  --manifest manifest.toml \
  --component plugin.wasm --output target/google-sheets.wormation-plugin
python3 -B parity.py --export-smoke target/local-smoke.json
python3 -B actions_test.py target/google-sheets.wormation-plugin target/local-actions.json
```

SDK 0.12.0 uses `guest-v3` and exports `wormation:node/node@0.3.0`.
The Rust tests validate all five forms with the SDK, including tab and column lookups.
`check.py` checks the access policy and WASM interface. On a tag or with
`--bundle PATH`, it also requires all example nodes to pin the exact component.
Run the installed tests for execution: `wormation-server plugin test` rejects
packages containing callback triggers, even when selecting a different kind.
Build hosts can produce different component hashes. The local commands above
write examples under `target/`. Use the Linux x86-64 CI candidate for the
committed examples. Download the `google-sheets-candidate` artifact even if
the example check fails, then run:

```sh
python3 -B parity.py --bundle "$BUNDLE" --export-smoke smoke.json
python3 -B actions_test.py "$BUNDLE" smoke-actions.json
python3 check.py --bundle "$BUNDLE"
```

Here `BUNDLE` is the path to the downloaded `.wormation-plugin` file.
The disposable worker routes OAuth and Sheets requests to loopback. The
optional `--previous PATH_TO_SHEETS_0.3.0` checks the old pin, draft upgrade
and rollback with a fixture HTTP credential. For historical 0.2.0 and 0.1.0
fixtures only, also pass `--legacy-provider PATH_TO_GOOGLE_0.1.0` and set
`WORMATION_PREVIOUS_SERVER` to a pre-retirement server binary.
Use `--marketplace` with published bundles only.

### Marketplace verification

1. Before tagging, confirm that both workflow pins use a release action with
   a Wormation 0.77.0 or newer packer and verifier. Check the candidate artifact
   with `python3 check.py --bundle PATH`. A successful local build alone cannot
   verify a Marketplace release.
2. From the matching tag, repeat that check against the published asset.
   Compare the printed bundle SHA-256 with the release and the Marketplace
   preview in a fresh installation. Review the four hosts and two credential
   bindings above before approving access. Leave historical six-host versions
   disabled on the live bench.
3. Use a dedicated test account and a disposable spreadsheet. With just the
   three Sheets hosts, test tab name and ID searches, import `smoke.json`, and compare
   individual and combined reads, including a range of several thousand rows.
   Verify that read-only access blocks writes. With a separate edit grant,
   load columns, append a unique test row, check the receipt and read it back.
4. Try an unshared spreadsheet and revoked consent. Record sanitized errors,
   the host version, bundle digest, operations checked and remaining gaps.
   Capture the editor and finished run with demo data only. Revoke test
   grants and remove temporary data. Follow the
   [catalog checklist](https://github.com/wormation/plugin-catalog#test-a-release)
   before assigning a quality level.

### Optional cross-service test

Run `python3 -B tests/google_apps.py target/google-sheets.wormation-plugin`
from this checkout with the same loopback worker. Pack Calendar, Drive, Gmail
and YouTube to `target/<package>.wormation-plugin` in their respective sibling
checkouts first. This checks a shared Google OAuth app, separate grants,
cross-service denial, isolated token refresh and rejection of the historical
provider and its consumer. The regular Sheets tests need no sibling plugins.

Releases use the [Wormation release action](https://github.com/wormation/plugin-release-action) on version tags matching the package manifest.
