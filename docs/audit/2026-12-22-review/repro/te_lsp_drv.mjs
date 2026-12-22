// Minimal LSP stdio driver. usage: import {start} from './drv.mjs'
import { spawn } from 'node:child_process';
export function start(cwd = process.cwd(), env = process.env) {
  const p = spawn('bin/sumu', ['lsp', '--stdio'], { cwd, env, stdio: ['pipe', 'pipe', 'pipe'] });
  let buf = Buffer.alloc(0); const waiters = new Map(); const notes = []; let stderr = ''; let exited = null;
  p.stderr.on('data', d => stderr += d);
  p.on('exit', (c, s) => { exited = { code: c, signal: s }; for (const w of waiters.values()) w({ exited }); });
  p.stdin.on('error', () => {});
  p.stdout.on('data', d => {
    buf = Buffer.concat([buf, d]);
    for (;;) {
      const i = buf.indexOf('\r\n\r\n'); if (i < 0) break;
      const m = /Content-Length: (\d+)/i.exec(buf.subarray(0, i).toString()); const n = +m[1];
      if (buf.length < i + 4 + n) break;
      const msg = JSON.parse(buf.subarray(i + 4, i + 4 + n).toString()); buf = buf.subarray(i + 4 + n);
      if (msg.id !== undefined && waiters.has(msg.id)) { waiters.get(msg.id)(msg); waiters.delete(msg.id); } else notes.push(msg);
    }
  });
  let id = 0;
  const raw = s => p.stdin.write(s);
  const send = o => { const b = Buffer.from(JSON.stringify(o)); raw(`Content-Length: ${b.length}\r\n\r\n`); raw(b); };
  const req = (method, params, ms = 30000) => new Promise(res => { const i = ++id; const t = setTimeout(() => res({ timeout: true }), ms); waiters.set(i, m => { clearTimeout(t); res(m); }); send({ jsonrpc: '2.0', id: i, method, params }); });
  const note = (method, params) => send({ jsonrpc: '2.0', method, params });
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  return { p, req, note, raw, send, notes, sleep, get stderr() { return stderr; }, get exited() { return exited; } };
}
