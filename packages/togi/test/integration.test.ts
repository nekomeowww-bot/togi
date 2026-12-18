import path from 'node:path'

import { existsSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

import { compileFile, resolveTogiBinary, TogiCompileError, togiPlugin } from '../src'
import { writeTempProject } from './fake-togi'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..')
const candidates = ['release', 'debug'].map(profile =>
  path.join(root, 'target', profile, process.platform === 'win32' ? 'togi.exe' : 'togi'),
)
const realBin = candidates.find(candidate => existsSync(candidate))
const hasRealBin = realBin !== undefined

describe.skipIf(!hasRealBin)('real togi binary', () => {
  const bin = realBin ?? 'togi'
  const project = writeTempProject({
    'bad.tg': 'console.log(nope)\n',
    'main.tg': 'import { add } from \'./math.tg\'\n\nconsole.log(add(20, 22))\n',
    'math.tg': 'export fn add(a: Int, b: Int) -> Int = a + b\n',
    'view.tgx':
      'export struct Props { title: String, count: Int }\n\n'
      + 'export fn Badge({ title, count }: Props) -> Jsx {\n'
      + '  <div className="badge">\n    <h1>{title}</h1>\n    <span>{count}</span>\n  </div>\n}\n',
  })

  it('discovers the workspace binary from the repo root', () => {
    const resolved = resolveTogiBinary({ cwd: root })
    expect(resolved).toBe(bin)
    expect(existsSync(resolved)).toBe(true)
  })

  it('compiles a file with relative imports', () => {
    const mainPath = path.join(project, 'main.tg')
    const result = compileFile(mainPath, { togiBin: bin })
    expect(result.code).toContain('from \'./math.js\'')
    expect(result.code).not.toContain('.tg\'')
    expect(result.code).not.toContain('sourceMappingURL=')
    expect(result.map.sources).toEqual([mainPath])
    expect(result.map.sourcesContent?.[0]).toContain('./math.tg\'')
    expect(result.dts).toContain('export')
  })

  it('emits declarations for the imported module', () => {
    const result = compileFile(path.join(project, 'math.tg'), { togiBin: bin })
    expect(result.dts).toContain('add')
  })

  it('compiles .tgx with the automatic JSX runtime', () => {
    const result = compileFile(path.join(project, 'view.tgx'), { togiBin: bin })
    expect(result.code).toContain('react/jsx-runtime')
    expect(result.dts).toContain('Badge')
  })

  it('surfaces real compiler diagnostics', () => {
    let caught: unknown
    try {
      compileFile(path.join(project, 'bad.tg'), { togiBin: bin })
    }
    catch (error) {
      caught = error
    }
    expect(caught).toBeInstanceOf(TogiCompileError)
    const error = caught as TogiCompileError
    expect(error.code).toBe('COMPILE_FAILED')
    expect(error.exitCode).toBe(1)
    expect(error.diagnostics).toContain('togi/unresolved-name')
  })

  it('loads through the bundler plugin', () => {
    const plugin = togiPlugin({ togiBin: bin })
    const loaded = plugin.load(path.join(project, 'main.tg'))
    expect(loaded?.code).toContain('from \'./math.js\'')
    expect(loaded?.map.sources).toEqual([path.join(project, 'main.tg')])
    expect(plugin.resolveId('./math.js', path.join(project, 'main.tg'))).toBe(
      path.join(project, 'math.tg'),
    )
  })
})
