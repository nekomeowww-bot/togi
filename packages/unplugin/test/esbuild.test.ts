import type { TogiEsbuildBuild } from '@togi-lang/unplugin'

import path from 'node:path'

import { Buffer } from 'node:buffer'

import { createTogiEsbuildPlugin, togiEsbuildPlugin } from '@togi-lang/unplugin'
import { describe, expect, it } from 'vitest'

import { writeFakeTogi, writeTempProject } from './fake-togi'

const project = writeTempProject({
  'main.tg': 'import { add } from \'./math.tg\'\n\nconsole.log(add(20, 22))\n',
  'math.tg': 'export fn add(a: Int, b: Int) -> Int = a + b\n',
})
const mainPath = path.join(project, 'main.tg')
const mathPath = path.join(project, 'math.tg')

interface CapturedBuild {
  build: TogiEsbuildBuild
  onLoadCallback: (args: { path: string }) =>
    | undefined
    | { contents: string, loader: string, pluginData?: unknown }
  onLoadFilter: RegExp
  onResolveCallback: (args: { importer: string, path: string }) =>
    | undefined
    | { namespace?: string, path: string }
  onResolveFilter: RegExp
}

const captureBuild = (options: { togiBin: string }): CapturedBuild => {
  let captured = {} as CapturedBuild
  const build: TogiEsbuildBuild = {
    onLoad: (opts, callback) => {
      captured = { ...captured, onLoadCallback: callback, onLoadFilter: opts.filter }
    },
    onResolve: (opts, callback) => {
      captured = { ...captured, onResolveCallback: callback, onResolveFilter: opts.filter }
    },
  }
  togiEsbuildPlugin(options).setup(build)
  return captured
}

describe('togiEsbuildPlugin', () => {
  it('has the esbuild plugin shape and a create alias', () => {
    expect(togiEsbuildPlugin().name).toBe('togi')
    expect(typeof togiEsbuildPlugin().setup).toBe('function')
    expect(createTogiEsbuildPlugin).toBe(togiEsbuildPlugin)
  })

  it('registers a .tg/.tgx load filter', () => {
    const { onLoadFilter } = captureBuild({ togiBin: writeFakeTogi() })
    expect(onLoadFilter.test('math.tg')).toBe(true)
    expect(onLoadFilter.test('view.tgx')).toBe(true)
    expect(onLoadFilter.test('util.ts')).toBe(false)
    expect(onLoadFilter.test('math.js')).toBe(false)
  })

  it('loads compiled JavaScript with an inline source map', () => {
    const { onLoadCallback } = captureBuild({ togiBin: writeFakeTogi() })
    const loaded = onLoadCallback({ path: mainPath })
    expect(loaded?.loader).toBe('js')
    expect(loaded?.contents).toContain('export const value')
    const marker = /sourceMappingURL=data:application\/json;base64,([A-Za-z0-9+/=]+)/.exec(
      loaded?.contents ?? '',
    )
    expect(marker).not.toBeNull()
    const map = JSON.parse(
      Buffer.from(marker?.[1] ?? '', 'base64').toString('utf8'),
    ) as { sources: string[] }
    expect(map.sources).toEqual([mainPath])
  })

  it('uses the jsx loader for preserved JSX output', () => {
    const jsxProject = writeTempProject({
      'tsconfig.json': '{ "compilerOptions": { "jsx": "preserve" } }\n',
      'view.tgx': 'export fn View() -> Int = 1\n',
    })
    const { onLoadCallback } = captureBuild({ togiBin: writeFakeTogi() })
    const loaded = onLoadCallback({ path: path.join(jsxProject, 'view.tgx') })
    expect(loaded?.loader).toBe('jsx')
    expect(loaded?.contents).toContain('export const value')
  })

  it('resolves emitted .js specifiers back to .tg sources', () => {
    const { onResolveCallback, onResolveFilter } = captureBuild({
      togiBin: writeFakeTogi(),
    })
    expect(onResolveFilter.test('math.js')).toBe(true)
    expect(onResolveCallback({ importer: mainPath, path: './math.js' })).toEqual({
      path: mathPath,
    })
    expect(onResolveCallback({ importer: mainPath, path: './missing.js' })).toBeUndefined()
    expect(onResolveCallback({ importer: mainPath, path: 'react' })).toBeUndefined()
  })
})
