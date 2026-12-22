import { get, put, BlobPreconditionFailedError } from '@vercel/blob';

const options = { access: 'private' };
const file = 'daily-v1.json';
const day = 86400000;
const date = t => new Date(t).toISOString().slice(0,10);
const keys = ['install','update','failure'];

export function valid(body) {
  return !!body && Object.keys(body).length === 2 &&
    body.version === 'v0.1.0' && keys.includes(body.event);
}

export function summarize(records, now = Date.now()) {
  const days = Array.from({length:30}, (_,i) => {
    const utc = date(now - (29-i)*day);
    return {date:utc, install:0, update:0, failure:0, ...records[utc]};
  });
  const totals = Object.fromEntries(keys.map(key =>
    [key, days.reduce((sum, row) => sum + row[key], 0)]));
  return {version:'v0.1.0', timezone:'UTC', days, totals};
}

async function read() {
  const result = await get(file, {...options, useCache:false});
  if (!result) return {records:{}};
  return {records: await new Response(result.stream).json(), etag:result.blob.etag};
}

export async function stats() {
  return summarize((await read()).records);
}

export async function record(event, load=read, save=put) {
  for (let attempt=0; attempt<4; attempt++) {
    const {records,etag} = await load();
    const now = Date.now();
    const first = date(now-29*day);
    for (const key of Object.keys(records)) if (key < first) delete records[key];
    const row = records[date(now)] ??= {install:0,update:0,failure:0};
    row[event]++;
    try {
      await save(file, JSON.stringify(records), {
        ...options, contentType:'application/json', addRandomSuffix:false,
        ...(etag ? {ifMatch:etag} : {allowOverwrite:false})
      });
      return;
    } catch (error) {
      // Concurrent creation or update: refresh counters before retrying.
      if (attempt===3 || (etag && !(error instanceof BlobPreconditionFailedError))) throw error;
      await new Promise(resolve=>setTimeout(resolve,30+Math.random()*90));
    }
  }
}
