import { start } from './drv.mjs';
const s = start();
console.log(JSON.stringify((await s.req('initialize', { capabilities: {} })).result.capabilities));
const uri = 'file:///proj/a.tg';
const text = 'fn count(count: Int) -> Int {\n  let x = count\n  x\n}\nfn other() -> Int {\n  let count = 2\n  count\n}\nstruct P { count: Int }\nlet p = P { count: 1 }\nconsole.log(count(1), other(), p.count)\n';
s.note('textDocument/didOpen', { textDocument: { uri, text, languageId: 'togi', version: 1 } });
await s.sleep(500);
console.log('diags', JSON.stringify(s.notes.map(n => n.params?.diagnostics?.map(d => d.code + ':' + d.message.slice(0,60)))));
const r = await s.req('textDocument/rename', { textDocument: { uri }, position: { line: 5, character: 7 }, newName: 'total' });
console.log('rename edits', JSON.stringify(r.result.changes[uri].map(e => e.range.start.line + ':' + e.range.start.character)));
console.log('rename kw', JSON.stringify((await s.req('textDocument/rename', { textDocument: { uri }, position: { line: 5, character: 7 }, newName: 'x' })).result?.changes[uri].length));
// out of range positions
for (const pos of [{ line: 99999, character: 0 }, { line: 0, character: 4294967295 }, { line: -1, character: -5 }, { line: 1e20, character: 1.5 }, { line: 'a' }]) {
  const h = await s.req('textDocument/hover', { textDocument: { uri }, position: pos }); console.log('hover', JSON.stringify(pos), JSON.stringify(h.result ?? h.error ?? h).slice(0, 100));
}
console.log('exited', s.exited, s.stderr.slice(0, 300));
s.p.kill();
