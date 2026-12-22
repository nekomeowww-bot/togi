import path from 'node:path'

import { existsSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { togiPlugin } from '@togi-lang/unplugin'
import { describe, expect, it } from 'vitest'

import { writeTempProject } from './fake-togi'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..')
const candidates = ['release', 'debug'].map(profile =>
  path.join(root, 'target', profile, process.platform === 'win32' ? 'togi.exe' : 'togi'),
)
const realBin = candidates.find(candidate => existsSync(candidate))

describe.skipIf(realBin === undefined)('real togi binary through the plugin', () => {
  it('loads a compiled module and resolves emitted .js specifiers', () => {
    const bin = realBin ?? 'togi'
    const project = writeTempProject({
      'main.tg': 'import { add } from \'./math.tg\'\n\nconsole.log(add(20, 22))\n',
      'math.tg': 'export fn add(a: Int, b: Int) -> Int = a + b\n',
    })
    // Hooks are plain functions at runtime (see plugin.test.ts).
    const plugin = togiPlugin({ togiBin: bin }) as unknown as {
      load: (id: string) => null | { code: string, map: { sources: string[] } }
      resolveId: (source: string, importer?: string) => null | string
    }
    const loaded = plugin.load(path.join(project, 'main.tg'))
    expect(loaded?.code).toContain('from \'./math.js\'')
    expect(loaded?.map.sources).toEqual([path.join(project, 'main.tg')])
    expect(plugin.resolveId('./math.js', path.join(project, 'main.tg'))).toBe(
      path.join(project, 'math.tg'),
    )
  })
})
