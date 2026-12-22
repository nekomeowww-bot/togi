import type { PluginBuild } from 'esbuild'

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
  onLoadCallback: OnLoadCallback
  onLoadFilter: RegExp
  onResolveCallback: OnResolveCallback
  onResolveFilter: RegExp
}
type OnLoadCallback = (args: {
  namespace?: string
  path: string
  suffix?: string
}) => Promise<
  | null
  | undefined
  | {
    contents?: string
    errors?: unknown[]
    loader?: string
    warnings?: unknown[]
    watchFiles?: string[]
  }
>

type OnResolveCallback = (args: {
  importer: string
  kind?: string
  path: string
}) => Promise<undefined | { namespace?: string, path: string }>

// API change (named): the hand-rolled `TogiEsbuildBuild` fake is gone.
// `togiEsbuildPlugin()` now returns a real esbuild plugin built by the
// unplugin esbuild adapter, whose `setup` expects a full `PluginBuild`;
// this fake implements the subset the adapter calls (onStart/onEnd/
// onResolve/onLoad plus `initialOptions`) and captures the callbacks
// the adapter registers on the real build.
const captureBuild = async (options: { togiBin: string }): Promise<CapturedBuild> => {
  const captured = {} as CapturedBuild
  const build = {
    initialOptions: {},
    onEnd: () => {},
    onLoad: (opts: { filter: RegExp }, callback: OnLoadCallback) => {
      captured.onLoadCallback = callback
      captured.onLoadFilter = opts.filter
    },
    onResolve: (opts: { filter: RegExp }, callback: OnResolveCallback) => {
      captured.onResolveCallback = callback
      captured.onResolveFilter = opts.filter
    },
    onStart: () => {},
  }
  // eslint-disable-next-line @masknet/type-no-force-cast-via-top-type -- fake implements the subset of PluginBuild the adapter calls
  await togiEsbuildPlugin(options).setup(build as unknown as PluginBuild)
  return captured
}

describe('togiEsbuildPlugin', () => {
  it('has the esbuild plugin shape and a create alias', () => {
    expect(togiEsbuildPlugin().name).toBe('togi')
    expect(typeof togiEsbuildPlugin().setup).toBe('function')
    expect(createTogiEsbuildPlugin).toBe(togiEsbuildPlugin)
  })

  it('registers a .tg/.tgx load filter', async () => {
    const { onLoadFilter } = await captureBuild({ togiBin: writeFakeTogi() })
    expect(onLoadFilter.test('math.tg')).toBe(true)
    expect(onLoadFilter.test('view.tgx')).toBe(true)
    expect(onLoadFilter.test('util.ts')).toBe(false)
    expect(onLoadFilter.test('math.js')).toBe(false)
  })

  it('loads compiled JavaScript with an inline source map', async () => {
    const { onLoadCallback } = await captureBuild({ togiBin: writeFakeTogi() })
    const loaded = await onLoadCallback({ namespace: 'file', path: mainPath })
    expect(loaded?.loader).toBe('js')
    expect(loaded?.contents).toContain('export const value')
    const marker = /sourceMappingURL=data:\S*?base64,([A-Za-z0-9+/=]+)/.exec(
      loaded?.contents ?? '',
    )
    expect(marker).not.toBeNull()
    const map = JSON.parse(
      Buffer.from(marker?.[1] ?? '', 'base64').toString('utf8'),
    ) as { sources: string[] }
    expect(map.sources).toEqual([mainPath])
  })

  it('uses the jsx loader for preserved JSX output', async () => {
    const jsxProject = writeTempProject({
      'tsconfig.json': '{ "compilerOptions": { "jsx": "preserve" } }\n',
      'view.tgx': 'export fn View() -> Int = 1\n',
    })
    const { onLoadCallback } = await captureBuild({ togiBin: writeFakeTogi() })
    const loaded = await onLoadCallback({
      namespace: 'file',
      path: path.join(jsxProject, 'view.tgx'),
    })
    expect(loaded?.loader).toBe('jsx')
    expect(loaded?.contents).toContain('export const value')
  })

  it('resolves emitted .js specifiers back to .tg sources', async () => {
    const { onResolveCallback, onResolveFilter } = await captureBuild({
      togiBin: writeFakeTogi(),
    })
    expect(onResolveFilter.test('math.js')).toBe(true)
    expect(
      await onResolveCallback({ importer: mainPath, kind: 'import-statement', path: './math.js' }),
    ).toMatchObject({ namespace: 'togi', path: mathPath })
    expect(
      await onResolveCallback({ importer: mainPath, kind: 'import-statement', path: './missing.js' }),
    ).toBeUndefined()
    expect(
      await onResolveCallback({ importer: mainPath, kind: 'import-statement', path: 'react' }),
    ).toBeUndefined()
  })
})
