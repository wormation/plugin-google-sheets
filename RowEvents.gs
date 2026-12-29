// Standalone Google Apps Script. Configure Script Properties before running
// installRowEvents. Keep the project private: the callback URL is a secret.
function installRowEvents() {
  scanRows();
  if (!ScriptApp.getProjectTriggers().some(t => t.getHandlerFunction() === 'scanRows')) {
    ScriptApp.newTrigger('scanRows').timeBased().everyMinutes(5).create();
  }
}

function fingerprint_(text) {
  const bytes = Utilities.computeDigest(Utilities.DigestAlgorithm.SHA_256, text, Utilities.Charset.UTF_8);
  return Utilities.base64EncodeWebSafe(bytes);
}

function scanRows() {
  const lock = LockService.getScriptLock();
  if (!lock.tryLock(1000)) return;
  try {
    const store = PropertiesService.getScriptProperties();
    const props = store.getProperties();
    const { SPREADSHEET_ID: spreadsheetId, SHEET_ID: sheetId, KEY_COLUMN: key,
      CALLBACK_URL: url } = props;
    if (!spreadsheetId || !/^\d+$/.test(sheetId) || !key ||
        !/^https:\/\/[^/?#@\s]+\/callbacks\/google-sheets\/[\w-]+\/[\w-]{32,128}$/.test(url)) {
      throw new Error('Check SPREADSHEET_ID, SHEET_ID, KEY_COLUMN and the HTTPS CALLBACK_URL.');
    }
    const tab = SpreadsheetApp.openById(spreadsheetId).getSheets()
      .find(s => String(s.getSheetId()) === sheetId);
    if (!tab) throw new Error('Sheet ID not found.');
    const count = tab.getLastRow(), width = tab.getLastColumn();
    if (!count || count > 2001 || width > 100) throw new Error('Use a header and up to 2,000 rows and 100 columns.');
    const [first, ...values] = tab.getRange(1, 1, count, width).getValues();
    const header = first.map(String);
    const column = header.indexOf(key);
    if (column < 0 || header.some(n => !n.trim()) || new Set(header).size !== width) {
      throw new Error('Use unique nonempty headers including KEY_COLUMN.');
    }
    const source = fingerprint_(JSON.stringify([spreadsheetId, sheetId, key, url]));
    const meta = props.cursor && JSON.parse(props.cursor);
    const baseline = !meta || meta.source !== source;
    const previous = new Map(baseline ? [] : JSON.parse(Array.from({length:meta.parts},
      (_, i) => props[meta.slot + i]).join('')));
    const next = new Map();
    const deliveries = [];
    values.forEach((cells, i) => {
      if (cells.every(v => v === '')) return;
      const id = fingerprint_(String(cells[column]));
      if (!String(cells[column]).trim() || next.has(id)) throw new Error('Empty or duplicate key at row ' + (i+2));
      const row = Object.fromEntries(header.map((name, j) => [name, cells[j]]));
      const hash = fingerprint_(JSON.stringify(row));
      next.set(id, hash);
      if (!baseline && previous.get(id) !== hash) {
        if (deliveries.length === 25) {
          // Keep the old value until a later scan can deliver this change.
          // Retain the key in `next` during validation to catch duplicates.
          next.set(id, previous.get(id));
          return;
        }
        const payload = JSON.stringify({spreadsheetId, sheetId, rowNumber:i+2,
          change:previous.has(id) ? 'updated' : 'added', row,
          eventId:fingerprint_(meta.revision + id + hash)});
        if (Utilities.newBlob(payload).getBytes().length > 16384) throw new Error('Row exceeds 16 KiB: ' + (i+2));
        deliveries.push(payload);
      }
    });
    // Keep a stable event ID across retries. A successful chunk commits only
    // the rows it delivered; the next scan picks up the rest.
    for (const payload of deliveries) {
      let ok = false;
      try {
        ok = UrlFetchApp.fetch(url, {method:'post', contentType:'application/json', payload,
          followRedirects:false, muteHttpExceptions:true}).getResponseCode() === 200;
      } catch (_) { /* Do not log the private URL. */ }
      if (!ok) throw new Error('Callback failed. The next scan will retry.');
    }
    if (!baseline && !deliveries.length && previous.size === next.size) return;
    // Each property has a 9 KiB limit. Switch slots only after every part is stored.
    const slot = meta && meta.slot === 'a' ? 'b' : 'a';
    const committed = [...next].filter(([, hash]) => hash !== undefined);
    const parts = JSON.stringify(committed).match(/.{1,8000}/g);
    store.setProperties(Object.fromEntries(parts.map((part, i) => [slot+i, part])));
    store.setProperty('cursor', JSON.stringify({source, slot, parts:parts.length, revision:Utilities.getUuid()}));
  } finally {
    lock.releaseLock();
  }
}
