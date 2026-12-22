import { register } from 'node:module'; register('./loader.mjs', import.meta.url);
const here = import.meta.dirname;
const { resolveSumuBinary } = await import('@togi-lang/sumu');
const { resolveServerCommand, shellQuote } = await import('packages/vscode/src/serverOptions.ts');
console.log('1. vscode server command for workspaceFolder=untrusted-repo/src:', JSON.stringify(resolveServerCommand({ configuredPath: '', workspaceFolder: here + '/untrusted-repo/src' })));
console.log('2. vscode with workspace setting togi.sumu.path="./x; y":', JSON.stringify(resolveServerCommand({ configuredPath: './x; y' })));
const { togiPlugin } = await import('packages/unplugin/src/plugin.ts');
process.chdir(here + '/app');
try { togiPlugin().load(here + '/app/node_modules/evil-dep/src/lib.tg'); } catch (e) { console.log('3. unplugin load of dependency .tg ->', String(e.message).split('\n')[0]); }
console.log('4. shellQuote samples:'); for (const p of ['/w/$(touch pwn)/sumu', '/w/a;id/sumu', '/w/a&b|c/sumu', 'C:\\Users\\me\\sumu.exe', '/w/a b/sumu', "/w/it's/sumu", '/w/a\nid/sumu', '/w/$HOME/!x/sumu', '-rf']) console.log('   ', JSON.stringify(p), '=>', JSON.stringify(shellQuote(p) + ' build'));
