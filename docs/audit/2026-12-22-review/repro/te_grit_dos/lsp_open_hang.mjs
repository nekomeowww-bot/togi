import { start } from './drv.mjs';
import fs from 'node:fs';
const root = 'repro/te_grit_dos';
for (const cwd of ['/', root]) {
  const s = start(cwd);
  await s.req('initialize', { capabilities: {}, rootUri: 'file://' + root });
  const uri = 'file://' + root + '/src/a.tg';
  s.note('textDocument/didOpen', { textDocument: { uri, text: fs.readFileSync(root + '/src/a.tg', 'utf8'), languageId: 'togi', version: 1 } });
  const t = Date.now();
  const h = await s.req('textDocument/hover', { textDocument: { uri }, position: { line: 0, character: 5 } }, 15000);
  console.log('cwd', cwd, 'hover after', Date.now() - t, 'ms', h.timeout ? 'TIMEOUT (server stuck)' : 'ok', 'diag notes:', s.notes.length);
  s.p.kill('SIGKILL');
}
