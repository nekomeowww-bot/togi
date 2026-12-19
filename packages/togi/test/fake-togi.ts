import path from 'node:path'

import { chmodSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'

const script = `#!/usr/bin/env node
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs'
import path from 'node:path'

const [command, file, ...rest] = process.argv.slice(2)
const outIndex = rest.indexOf('--out-dir')
const outDir = outIndex >= 0 ? rest[outIndex + 1] : '.'
const parsedFile = path.parse(file)
const stem = parsedFile.name
const ext = parsedFile.ext
const mode = process.env.FAKE_TOGI_MODE ?? 'ok'

if (command !== 'build') {
  console.error('error: unknown command')
  process.exit(2)
}
if (mode === 'diagnostics') {
  console.error(stem + ".tg:1:13 x togi/unresolved-name: unknown name \\\`nope\\\`")
  process.exit(1)
}
if (mode === 'usage') {
  console.error('error: cannot read ' + file + ': no such file')
  process.exit(2)
}
if (mode === 'missing') {
  process.exit(0)
}
mkdirSync(outDir, { recursive: true })
const source = readFileSync(file, 'utf8')
let preserved = mode === 'jsx-preserve'
try {
  preserved = preserved || readFileSync(path.join(path.dirname(file), 'tsconfig.json'), 'utf8').includes('"preserve"')
} catch {}
const outExt = preserved ? '.jsx' : '.js'
writeFileSync(
  path.join(outDir, stem + outExt),
  '// fake-out-dir:' + outDir + '\\nexport const value = ' + stem.length + ';\\n//# sourceMappingURL=' + stem + outExt + '.map\\n',
)
writeFileSync(
  path.join(outDir, stem + outExt + '.map'),
  mode === 'badmap'
    ? 'not json'
    : JSON.stringify({ version: 3, sources: [stem + ext], sourcesContent: [source], names: [], mappings: 'AAAA' }),
)
writeFileSync(path.join(outDir, stem + '.d.ts'), 'export declare const value: number;\\n')
`

/** Writes an executable stand-in for `togi build` and returns its path. */
export const writeFakeTogi = (): string => {
  const dir = mkdtempSync(path.join(tmpdir(), 'togi-fake-bin-'))
  const bin = path.join(dir, 'togi')
  writeFileSync(bin, script)
  chmodSync(bin, 0o755)
  return bin
}

/** Writes `files` into a fresh temporary directory and returns its path. */
export const writeTempProject = (files: Record<string, string>): string => {
  const dir = mkdtempSync(path.join(tmpdir(), 'togi-plugin-test-'))
  for (const [rel, text] of Object.entries(files)) {
    const target = path.join(dir, rel)
    mkdirSync(path.dirname(target), { recursive: true })
    writeFileSync(target, text)
  }
  return dir
}
