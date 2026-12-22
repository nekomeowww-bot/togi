import { start } from './drv.mjs';
async function probe(name, f) {
  const s = start('/');
  await s.req('initialize', { capabilities: {} });
  await f(s);
  await s.sleep(400);
  const alive = !s.exited ? await s.req('textDocument/hover', { textDocument: { uri: 'file:///x.tg' }, position: { line: 0, character: 0 } }, 3000) : null;
  console.log(name.padEnd(28), 'exited=' + JSON.stringify(s.exited), 'alive=' + (alive && !alive.timeout && !alive.exited), 'stderr=' + JSON.stringify(s.stderr.slice(0, 160)));
  s.p.kill('SIGKILL');
}
await probe('negative content-length', s => s.raw('Content-Length: -5\r\n\r\n{}'));
await probe('no content-length', s => s.raw('Foo: bar\r\n\r\n{}'));
await probe('huge content-length 1e12', s => s.raw('Content-Length: 1000000000000\r\n\r\n{}'));
await probe('content-length 2^64', s => s.raw('Content-Length: 18446744073709551615\r\n\r\n{}'));
await probe('invalid json', s => s.raw('Content-Length: 5\r\n\r\n{abc}'));
await probe('invalid utf8', s => { s.raw('Content-Length: 4\r\n\r\n'); s.raw(Buffer.from([0xff, 0xfe, 0x7b, 0x7d])); });
await probe('json array', s => s.raw('Content-Length: 2\r\n\r\n[]'));
await probe('no method', s => s.send({ jsonrpc: '2.0', id: 77 }));
await probe('deep json', s => { const d = '['.repeat(200000) + ']'.repeat(200000); const b = `{"jsonrpc":"2.0","method":"textDocument/didOpen","params":${d}}`; s.raw(`Content-Length: ${b.length}\r\n\r\n${b}`); });
await probe('params wrong type', s => s.note('textDocument/didOpen', 'str'));
await probe('uri number', s => s.note('textDocument/didOpen', { textDocument: { uri: 5, text: 3 } }));
await probe('didChange unknown doc', s => s.note('textDocument/didChange', { textDocument: { uri: 'file:///nope.tg' }, contentChanges: [{ range: { start: { line: 5, character: 5 }, end: { line: 1, character: 0 } }, text: 'let x = 1\n' }] }));
await probe('astral splice', async s => {
  const uri = 'file:///u.tg'; const text = "let s = '😀😀漢字'\nlet t = 'é'\n";
  s.note('textDocument/didOpen', { textDocument: { uri, text } });
  for (let c = 0; c < 20; c++) s.note('textDocument/didChange', { textDocument: { uri }, contentChanges: [{ range: { start: { line: 0, character: c }, end: { line: 0, character: c + 1 } }, text: '𝒳' }] });
  for (let c = 0; c < 20; c++) { await s.req('textDocument/hover', { textDocument: { uri }, position: { line: 0, character: c } }); await s.req('textDocument/completion', { textDocument: { uri }, position: { line: 0, character: c } }); await s.req('textDocument/definition', { textDocument: { uri }, position: { line: 0, character: c } }); await s.req('textDocument/references', { textDocument: { uri }, position: { line: 0, character: c }, context: {} }); await s.req('textDocument/rename', { textDocument: { uri }, position: { line: 0, character: c }, newName: 'q' }); await s.req('textDocument/codeAction', { textDocument: { uri }, range: { start: { line: 0, character: c }, end: { line: 9, character: 0 } }, context: { diagnostics: [{ code: 'x', range: { start: { line: 0, character: c }, end: { line: 0, character: 99 } } }] } }); }
});
await probe('weird uris', async s => {
  for (const uri of ['untitled:Untitled-1', 'file:///a/../../../etc/x.tg', 'file:///c%3A/Users/x/a.tg', 'file://host/share/a.tg', 'file:///%zz%4', 'vscode-vfs://github/o/r/a.tg', '', 'file:///', 'file:///a%00b.tg', 'file:///' + 'a/'.repeat(5000) + 'x.tg']) {
    s.note('textDocument/didOpen', { textDocument: { uri, text: "import { a } from './b.tg'\nextern fn f() -> Int\nlet x = a\n" } });
    await s.req('textDocument/hover', { textDocument: { uri }, position: { line: 2, character: 8 } });
    await s.req('textDocument/formatting', { textDocument: { uri } });
  }
});
