import { strict as assert } from 'node:assert'
import { createHash, randomUUID } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from 'node:vm'

function fixture() {
  const props = {SPREADSHEET_ID:'book', SHEET_ID:'0', KEY_COLUMN:'ID',
    CALLBACK_URL:'https://example.test/callbacks/google-sheets/demo/' + 'a'.repeat(40)}
  const sheet = {rows:[['ID','Name'], [1,'Ada']], events:[], status:200, timers:[]}
  const context = {
    ScriptApp:{getProjectTriggers:()=>sheet.timers, newTrigger:name=>({
      timeBased:()=>({everyMinutes:minutes=>({create:()=>sheet.timers.push({getHandlerFunction:()=>name,minutes})})})
    })},
    PropertiesService:{getScriptProperties:()=>({getProperties:()=>({...props}),
      setProperties:o=>Object.assign(props,o), setProperty:(k,v)=>props[k]=v})},
    LockService:{getScriptLock:()=>({tryLock:()=>true,releaseLock(){}})},
    SpreadsheetApp:{openById:()=>({getSheets:()=>[{getSheetId:()=>0,getLastRow:()=>sheet.rows.length,
      getLastColumn:()=>2,getRange:()=>({getValues:()=>sheet.rows})}]})},
    Utilities:{DigestAlgorithm:{}, Charset:{}, getUuid:randomUUID,
      computeDigest:(_,s)=>createHash('sha256').update(s).digest(),
      base64EncodeWebSafe:b=>b.toString('base64url'), newBlob:s=>({getBytes:()=>Buffer.from(s)})},
    UrlFetchApp:{fetch:(_,req)=>{sheet.events.push(JSON.parse(req.payload));return {getResponseCode:()=>sheet.status}}}
  }
  runInNewContext(readFileSync(new URL('RowEvents.gs',import.meta.url),'utf8'),context)
  sheet.scan=context.scanRows
  sheet.install=context.installRowEvents
  sheet.install()
  return sheet
}

test('baseline, new rows, reordering, edits and deletion', () => {
  const s=fixture()
  s.rows.splice(1,0,[2,'Bob'])
  s.scan()
  s.rows[2][1]='Grace'
  s.scan()
  s.rows.pop()
  s.scan()
  assert.deepEqual(s.events.map(e=>[e.change,e.rowNumber,e.row.Name]),[['added',2,'Bob'],['updated',3,'Grace']])
})
test('failed delivery retries with the same ID; duplicate keys block sending', () => {
  const s=fixture()
  s.rows.push([2,'Bob'])
  s.status=503
  assert.throws(s.scan,/retry/)
  s.status=200
  s.scan()
  assert.deepEqual(s.events[0],s.events[1])
  s.rows.push([2,'Duplicate'])
  assert.throws(s.scan,/duplicate/)
  assert.equal(s.events.length,2)
})
test('multiple chunks and property parts', () => {
  const s=fixture()
  for(let i=2;i<=101;i++) s.rows.push([i,String(i)])
  for(let i=0;i<5;i++) s.scan()
  assert.equal(s.events.length,100)
  assert.equal(new Set(s.events.map(e=>e.row.ID)).size,100)
  assert.ok(s.events.every(e=>e.change==='added'))
})
test('one five-minute timer and no partial send on oversized event', () => {
  const s=fixture()
  s.install()
  assert.equal(s.timers.length,1)
  assert.equal(s.timers[0].minutes,5)
  s.rows.push([2,'Bob'],[3,'ö'.repeat(8192)])
  assert.throws(s.scan,/16 KiB/)
  assert.equal(s.events.length,0)
  s.rows[3][1]='Grace'
  s.scan()
  assert.equal(s.events.length,2)
})
test('deferred edits stay updates; duplicate keys outside the chunk prevent delivery', () => {
  const s=fixture()
  for(let i=2;i<=30;i++) s.rows.splice(1,0,[i,'New'])
  s.rows.at(-1)[1]='Changed'
  s.rows.push([1,'Duplicate'])
  assert.throws(s.scan,/duplicate/)
  assert.equal(s.events.length,0)
  s.rows.pop()
  s.scan()
  assert.equal(s.events.length,25)
  s.scan()
  assert.equal(s.events.length,30)
  assert.equal(s.events.at(-1).change,'updated')
})
