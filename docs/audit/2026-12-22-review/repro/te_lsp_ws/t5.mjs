import { start } from './drv.mjs';
import fs from 'node:fs';
const root = process.cwd() + '/ws';
const s = start('/'); await s.req('initialize', { capabilities: {} });
const uri = 'file://' + root + '/src/a.tg';
s.note('textDocument/didOpen', { textDocument: { uri, text: fs.readFileSync(root + '/src/a.tg', 'utf8') } });
const h = await s.req('textDocument/hover', { textDocument: { uri }, position: { line: 3, character: 31 } });
console.log(h.result.contents.value);
s.p.kill('SIGKILL');
