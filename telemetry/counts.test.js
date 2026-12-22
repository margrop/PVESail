import test from 'node:test';
import assert from 'node:assert/strict';
import {valid, summarize, record} from './counts.js';
test('only accepts the two enumerated fields',()=>{
  const sample = {event:'install',version:'v0.2.0'};
  assert.ok(valid(sample));
  for (const value of [null, {}, {...sample,ip:'test'}, {...sample,event:'other'}, {...sample,version:'test'}])
    assert.equal(valid(value),false);
});
test('30 UTC days, including today',()=>{
  const summary = summarize({'2026-01-01':{install:4},'2026-01-31':{install:1}},Date.parse('2026-01-31T23:59Z'));
  assert.equal(summary.days.length,30);
  assert.deepEqual(summary.totals,{install:1,update:0,failure:0});
});
test('concurrent creation retries without overwriting the other count',async()=>{
  let attempts=0;
  await record('update',async()=>attempts ? {etag:'x', records:{[new Date().toISOString().slice(0,10)]:{update:1,install:0,failure:0}}} : {records:{}},
    async (_,raw,opts)=>{
      if(!attempts++) throw Error('created concurrently');
      assert.equal(opts.ifMatch,'x');
      assert.equal(summarize(JSON.parse(raw)).totals.update,2);
    });
  assert.equal(attempts,2);
});
