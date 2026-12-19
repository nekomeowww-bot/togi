import path from 'node:path'

import { writeFileSync } from 'node:fs'

import { TogiCompileError } from '@togi-lang/togi'
import { createTogiPlugin, togiPlugin } from '@togi-lang/unplugin'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { writeFakeTogi, writeTempProject } from './fake-togi'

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

describe('togiPlugin', () => {
  it('has the standard plugin shape and a createTogiPlugin alias', () => {
    const plugin = togiPlugin()
    expect(plugin.name).toBe('togi')
    expect(plugin.enforce).toBe('pre')
    expect(createTogiPlugin).toBe(togiPlugin)
  })

  describe('resolveId', () => {
    const plugin = togiPlugin()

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

    it('does not hijack a real .js file', () => {
      writeFileSync(path.join(project, 'math.js'), 'export const add = () => 0\n')
      expect(plugin.resolveId('./math.js', mainPath)).toBeNull()
    })
  })

  describe('load', () => {
    it('returns compiled code and source map for .tg files', () => {
      const plugin = togiPlugin({ togiBin: fakeBin })
      const loaded = plugin.load(mainPath)
      expect(loaded?.code).toContain('export const value')
      expect(loaded?.map.sources).toEqual([mainPath])
    })

    it('strips bundler queries from ids', () => {
      const plugin = togiPlugin({ togiBin: fakeBin })
      expect(plugin.load(`${mainPath}?import`)?.code).toContain('export const value')
    })

    it('returns null for files it does not handle', () => {
      const plugin = togiPlugin({ togiBin: fakeBin })
      expect(plugin.load(path.join(project, 'util.ts'))).toBeNull()
    })

    it('propagates compiler diagnostics as typed errors', () => {
      vi.stubEnv('FAKE_TOGI_MODE', 'diagnostics')
      const plugin = togiPlugin({ togiBin: fakeBin })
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
      const plugin = togiPlugin()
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
      const plugin = togiPlugin()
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
      const plugin = togiPlugin()
      expect(() =>
        plugin.handleHotUpdate({ file: mainPath, modules: [], timestamp: 1 }),
      ).not.toThrow()
    })
  })
})
