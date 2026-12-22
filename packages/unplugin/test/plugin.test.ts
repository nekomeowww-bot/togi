import path from 'node:path'

import { TogiCompileError } from '@togi-lang/togi'
import { togi } from '@togi-lang/unplugin'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { writeFakeTogi, writeTempProject } from './fake-togi'

interface CallableHooks {
  enforce?: string
  handleHotUpdate: (context: HotUpdateContext) => unknown
  load: (id: string) => null | { code: string, map: { sources: string[] } }
  name: string
  resolveId: (source: string, importer?: string) => null | string
}

// Framework plugins type their hooks as `Hook` unions (function or
// `{ handler }` object). At runtime unplugin leaves plain-function
// hooks callable (and the e2e Rollup build exercises them through a
// real bundler), so these tests view the plugin through the callable
// shape to keep calling each hook directly.
interface HotUpdateContext {
  file: string
  modules: unknown[]
  server?: {
    moduleGraph?: {
      getModulesByFile: (file: string) => Set<unknown> | undefined
      invalidateModule: (module: unknown) => void
    }
  }
  timestamp: number
}

/* eslint-disable @masknet/type-no-force-cast-via-top-type -- test-only view of runtime function hooks */
const callable = (plugin: ReturnType<typeof togi.vite>): CallableHooks =>
  plugin as unknown as CallableHooks
/* eslint-enable @masknet/type-no-force-cast-via-top-type */

const fakeBin = writeFakeTogi()
const project = writeTempProject({
  'main.tg': 'import { add } from \'./math.tg\'\n\nconsole.log(add(20, 22))\n',
  'math.tg': 'export fn add(a: Int, b: Int) -> Int = a + b\n',
  'util.ts': 'export const x = 1\n',
  'view.tgx': 'export fn View() -> Int = 1\n',
})
const mainPath = path.join(project, 'main.tg')
const mathPath = path.join(project, 'math.tg')

afterEach(() => {
  vi.unstubAllEnvs()
})

describe('togi.vite()', () => {
  it('has the standard plugin shape', () => {
    const plugin = callable(togi.vite())
    expect(plugin.name).toBe('togi')
    expect(plugin.enforce).toBe('pre')
  })

  it('exposes framework factories on the unplugin instance', () => {
    expect(togi.vite().name).toBe('togi')
    expect(togi.rollup().name).toBe('togi')
    expect(togi.rolldown().name).toBe('togi')
    expect(togi.esbuild().name).toBe('togi')
  })

  describe('resolveId', () => {
    const plugin = callable(togi.vite())

    it('resolves relative .tg and .tgx specifiers against the importer', () => {
      expect(plugin.resolveId('./math.tg', mainPath)).toBe(mathPath)
      expect(plugin.resolveId('./view.tgx', mainPath)).toBe(path.join(project, 'view.tgx'))
      expect(plugin.resolveId('./math.tg?import', mainPath)).toBe(mathPath)
    })

    it('leaves bare specifiers and other extensions to the bundler', () => {
      expect(plugin.resolveId('react', mainPath)).toBeNull()
      expect(plugin.resolveId('./util.ts', mainPath)).toBeNull()
      expect(plugin.resolveId('./math.tg')).toBeNull()
    })

    it('passes absolute .tg paths through', () => {
      expect(plugin.resolveId(mathPath)).toBe(mathPath)
    })

    it('maps emitted .js specifiers back to their .tg source', () => {
      expect(plugin.resolveId('./math.js', mainPath)).toBe(mathPath)
    })

    it('prefers the .tg source over a stale emitted .js beside it', () => {
      const stale = writeTempProject({
        'foo.js': 'export const value = 999\n',
        'foo.tg': 'export fn value() -> Int = 1\n',
        'main.js': 'import { value } from \'./foo.js\'\n',
      })
      expect(plugin.resolveId('./foo.js', path.join(stale, 'main.js'))).toBe(path.join(stale, 'foo.tg'))
      expect(plugin.resolveId('./foo', path.join(stale, 'main.js'))).toBeNull()
    })

    it('does not hijack a real .js file with no .tg source beside it', () => {
      const lone = writeTempProject({
        'main.js': 'import { value } from \'./real.js\'\n',
        'real.js': 'export const value = 1\n',
      })
      expect(plugin.resolveId('./real.js', path.join(lone, 'main.js'))).toBeNull()
    })

    it('maps root-relative (absolute) emitted .js specifiers back to their .tg source', () => {
      const stale = writeTempProject({
        'foo.js': 'export const value = 999\n',
        'foo.tg': 'export fn value() -> Int = 1\n',
        'main.js': 'import { value } from \'./foo.js\'\n',
      })
      const mainPathStale = path.join(stale, 'main.js')
      expect(plugin.resolveId(path.join(stale, 'foo.js'), mainPathStale)).toBe(path.join(stale, 'foo.tg'))
      expect(plugin.resolveId(path.join(stale, 'foo.tg'), mainPathStale)).toBe(path.join(stale, 'foo.tg'))
      expect(plugin.resolveId(`/@fs${path.join(stale, 'foo.js')}`, mainPathStale)).toBe(path.join(stale, 'foo.tg'))
    })
  })

  describe('load', () => {
    it('returns compiled code and source map for .tg files', () => {
      const plugin = callable(togi.vite({ togiBin: fakeBin }))
      const loaded = plugin.load(mainPath)
      expect(loaded?.code).toContain('export const value')
      expect(loaded?.map.sources).toEqual([mainPath])
    })

    it('strips bundler queries from ids', () => {
      const plugin = callable(togi.vite({ togiBin: fakeBin }))
      expect(plugin.load(`${mainPath}?import`)?.code).toContain('export const value')
    })

    it('returns null for files it does not handle', () => {
      const plugin = callable(togi.vite({ togiBin: fakeBin }))
      expect(plugin.load(path.join(project, 'util.ts'))).toBeNull()
    })

    it('propagates compiler diagnostics as typed errors', () => {
      vi.stubEnv('FAKE_TOGI_MODE', 'diagnostics')
      const plugin = callable(togi.vite({ togiBin: fakeBin }))
      let caught: unknown
      try {
        plugin.load(mainPath)
      }
      catch (error) {
        caught = error
      }
      expect(caught).toBeInstanceOf(TogiCompileError)
      expect((caught as TogiCompileError).diagnostics).toContain('togi/unresolved-name')
    })
  })

  describe('handleHotUpdate', () => {
    it('invalidates affected modules for .tg changes', () => {
      const plugin = callable(togi.vite())
      const invalidated: unknown[] = []
      const fromContext = { id: 'context-module' }
      const fromGraph = { id: 'graph-module' }
      const result = plugin.handleHotUpdate({
        file: mainPath,
        modules: [fromContext],
        server: {
          moduleGraph: {
            getModulesByFile: () => new Set([fromGraph]),
            invalidateModule: (mod) => {
              invalidated.push(mod)
            },
          },
        },
        timestamp: 1,
      })
      expect(result).toBeUndefined()
      expect(invalidated).toEqual([fromContext, fromGraph])
    })

    it('does nothing for other files', () => {
      const plugin = callable(togi.vite())
      const invalidated: unknown[] = []
      const result = plugin.handleHotUpdate({
        file: path.join(project, 'util.ts'),
        modules: [{ id: 'util' }],
        server: {
          moduleGraph: {
            getModulesByFile: () => new Set([{ id: 'util' }]),
            invalidateModule: (mod) => {
              invalidated.push(mod)
            },
          },
        },
        timestamp: 1,
      })
      expect(result).toBeUndefined()
      expect(invalidated).toEqual([])
    })

    it('tolerates a missing dev server', () => {
      const plugin = callable(togi.vite())
      expect(() =>
        plugin.handleHotUpdate({ file: mainPath, modules: [], timestamp: 1 }),
      ).not.toThrow()
    })
  })
})
