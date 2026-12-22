// For every file under given dirs: collect diagnostics with fixes; apply each fix alone; re-check.
import fs from 'node:fs'; import path from 'node:path'; import { spawnSync } from 'node:child_process';
const B = 'bin/togi';
const check = (file) => { const r = spawnSync(B, ['check', '--json', path.basename(file)], { cwd: path.dirname(file), encoding: 'utf8', timeout: 20000 }); try { return JSON.parse(r.stdout); } catch { return null; } };
const files = []; const walk = d => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name); if (e.isDirectory()) walk(p); else if (/\.tgx?$/.test(e.name) && !e.name.startsWith('__fix')) files.push(p); } };
for (const d of process.argv.slice(2)) walk(d);
let nfix = 0, worse = 0; const shapes = new Set();
for (const file of files) {
  const diags = check(file); if (!diags) continue;
  const src = Buffer.from(fs.readFileSync(file));
  const errs = diags.filter(d => d.severity === 'error').length;
  for (const d of diags) for (const fx of d.fixes ?? []) {
    nfix++; if (nfix === 1) console.log('fix shape:', JSON.stringify(fx));
    const edits = [...fx.edits].sort((a, b) => b.start - a.start); let out = src;
    for (const e of edits) out = Buffer.concat([out.subarray(0, e.start), Buffer.from(e.replacement), out.subarray(e.end)]);
    const tmp = path.join(path.dirname(file), '__fix' + path.extname(file)); fs.writeFileSync(tmp, out);
    const after = check(tmp); fs.unlinkSync(tmp);
    if (!after) { console.log('CRASH after fix', file, d.code); continue; }
    const errs2 = after.filter(x => x.severity === 'error').length;
    const still = after.some(x => x.code === d.code && x.message === d.message && x.line === d.line);
    const newCodes = after.filter(x => !diags.some(y => y.code === x.code && y.message === x.message)).map(x => x.code + ': ' + x.message.slice(0, 70));
    if (errs2 > errs || (newCodes.length && fx.safety === 'exact')) { worse++; console.log(`WORSE [${fx.safety}] ${file}:${d.line} ${d.code} "${fx.message}" errs ${errs}->${errs2}; new: ${newCodes.slice(0, 2).join(' | ')}`); }
    else if (still && fx.safety === 'exact') console.log(`NOEFFECT [${fx.safety}] ${file}:${d.line} ${d.code} "${fx.message}"`);
  }
}
console.log('files', files.length, 'fixes', nfix, 'worse', worse);
