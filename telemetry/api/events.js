import { valid, stats, record } from '../counts.js';

// Per-instance guard, independent of visitor identity.
let minute = 0, writes = 0;
export default async function handler(req,res) {
  res.setHeader('Cache-Control','no-store');
  try {
    if (req.method === 'GET') {
      const result = await stats();
      res.setHeader('Cache-Control','public, max-age=30, s-maxage=120');
      return res.status(200).json(result);
    }
    if (req.method !== 'POST') {
      res.setHeader('Allow','GET, POST');
      return res.status(405).end();
    }
    if (req.headers['content-type']?.split(';')[0] !== 'application/json') return res.status(415).end();
    if (Number(req.headers['content-length']) > 128) return res.status(413).end();
    let body;
    try { body = req.body; } catch { return res.status(400).end(); }
    if (!valid(body)) return res.status(400).end();
    const current = Math.floor(Date.now()/60000);
    if (minute !== current) { minute=current; writes=0; }
    if (++writes>30) return res.status(429).end();
    await record(body.event);
    return res.status(204).end();
  } catch {
    return res.status(503).json({error:'temporarily unavailable'});
  }
}
