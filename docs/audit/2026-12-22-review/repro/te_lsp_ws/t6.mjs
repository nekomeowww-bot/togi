import { start } from './drv.mjs';
import fs from 'node:fs';
const s = start('/'); await s.req('initialize', { capabilities: {} });
const uri = 'file:///big/a.tg';
let text = ''; for (let i = 0; i < 1500; i++) text += `fn f${i}(a: Int, b: Int) -> Int = a + b * ${i}\n`;
text += 'console.log(f1(1, 2))\n';
s.note('textDocument/didOpen', { textDocument: { uri, text } });
const rss = () => +/VmRSS:\s+(\d+)/.exec(fs.readFileSync(`/proc/${s.p.pid}/status`, 'utf8'))[1] / 1024;
await s.req('textDocument/hover', { textDocument: { uri }, position: { line: 0, character: 4 } });
console.log('size', text.length, 'rss after open MB', rss().toFixed(0));
const t0 = Date.now(); const N = 150;
for (let i = 0; i < N; i++) { s.note('textDocument/didChange', { textDocument: { uri }, contentChanges: [{ range: { start: { line: 1500, character: 0 }, end: { line: 1500, character: 0 } }, text: ' ' }] }); }
await s.req('textDocument/hover', { textDocument: { uri }, position: { line: 0, character: 4 } }, 300000);
console.log(N, 'edits:', ((Date.now() - t0) / N).toFixed(1), 'ms/edit; rss MB', rss().toFixed(0));
s.p.kill('SIGKILL');
