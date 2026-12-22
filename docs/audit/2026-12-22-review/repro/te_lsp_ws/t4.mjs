import { start } from './drv.mjs';
import fs from 'node:fs';
const root = process.cwd() + '/ws';
for (const [cwd, file] of [['/', '/src/a.tg'], [root, '/src/a.tg'], [root, '/pkgs/inner/src/a.tg'], ['/', '/pkgs/inner/src/a.tg']]) {
  const s = start(cwd);
  await s.req('initialize', { capabilities: {}, rootUri: 'file://' + root });
  const uri = 'file://' + root + file;
  s.note('textDocument/didOpen', { textDocument: { uri, text: fs.readFileSync(root + file, 'utf8') } });
  await s.sleep(1500);
  console.log('--- cwd', cwd, file); for (const n of s.notes) for (const d of n.params.diagnostics) console.log('  ', d.severity, d.code, d.message.split('\n')[0].slice(0, 90));
  const h = await s.req('textDocument/hover', { textDocument: { uri }, position: { line: 3, character: 31 } });
  console.log('  hover greet:', JSON.stringify(h.result));
  const h2 = await s.req('textDocument/hover', { textDocument: { uri }, position: { line: 3, character: 14 } });
  console.log('  hover helper:', JSON.stringify(h2.result));
  const d = await s.req('textDocument/definition', { textDocument: { uri }, position: { line: 3, character: 14 } });
  console.log('  def helper:', JSON.stringify(d.result));
  s.p.kill('SIGKILL');
}
