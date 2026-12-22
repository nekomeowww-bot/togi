import fs from 'node:fs';
const [,, mode, src, dst] = process.argv;
let t = fs.readFileSync(src, 'utf8');
const kw = new Set('fn let mut if else match for in while return import export from as type struct enum effect with handle resume true false extern unsafe await try loop break continue where impl self ctl data newtype trait and or not is use mod pub const var null undefined do then of on off test requires ensures invariant decreases forall exists old result'.split(' '));
if (mode === 'long') {
  // lengthen identifiers outside strings/comments (rough)
  t = t.replace(/('(?:\\.|[^'\\\n])*'|"(?:\\.|[^"\\\n])*"|`(?:\\.|[^`\\])*`|\/\/[^\n]*|\/\*[\s\S]*?\*\/)|\b([a-z][A-Za-z0-9]*)\b/g, (m, s, id) => s ? s : (kw.has(id) ? id : id + '_abcdefghijklmnopqrstuv'));
} else if (mode === 'join') {
  // join lines ending with an opening bracket or comma with the next line
  t = t.replace(/([(\[,])[ \t]*\n[ \t]*/g, '$1 ').replace(/[ \t]*\n[ \t]*([)\]])/g, '$1');
} else if (mode === 'crlf') {
  t = t.replace(/\r?\n/g, '\r\n');
}
fs.writeFileSync(dst, t);
