import path from 'node:path'

import { togi } from '@togi-lang/unplugin'
import { build } from 'esbuild'
import { rollup } from 'rollup'
import { describe, expect, it } from 'vitest'

import { writeFakeTogi, writeTempProject } from './fake-togi'

const fakeBin = writeFakeTogi()
const mathSource = 'export fn add(a: Int, b: Int) -> Int = a + b\n'

describe('real bundler builds', () => {
  it('transforms a .tg module through a real Rollup build', async () => {
    const project = writeTempProject({
      'main.js': 'import { value } from \'./math.tg\'\nconsole.log(value)\n',
      'math.tg': mathSource,
    })
    const bundle = await rollup({
      input: path.join(project, 'main.js'),
      plugins: [togi.rollup({ togiBin: fakeBin })],
    })
    const { output } = await bundle.generate({ format: 'es' })
    expect(output[0]?.code).toContain('console.log')
    expect(output[0]?.code).toMatch(/const \w+ = 4;/)
    await bundle.close()
  })

  it('resolves an emitted .js specifier back to its .tg source in Rollup', async () => {
    const project = writeTempProject({
      'main.js': 'import { value } from \'./math.js\'\nconsole.log(value)\n',
      'math.tg': mathSource,
    })
    const bundle = await rollup({
      input: path.join(project, 'main.js'),
      plugins: [togi.rollup({ togiBin: fakeBin })],
    })
    const { output } = await bundle.generate({ format: 'es' })
    expect(output[0]?.code).toMatch(/const \w+ = 4;/)
    await bundle.close()
  })

  it('ignores a stale emitted .js beside the .tg source in Rollup', async () => {
    const project = writeTempProject({
      'main.js': 'import { value } from \'./math.js\'\nconsole.log(value)\n',
      'math.js': 'export const value = 999\n',
      'math.tg': mathSource,
    })
    const bundle = await rollup({
      input: path.join(project, 'main.js'),
      plugins: [togi.rollup({ togiBin: fakeBin })],
    })
    const { output } = await bundle.generate({ format: 'es' })
    expect(output[0]?.code).toMatch(/const \w+ = 4;/)
    expect(output[0]?.code).not.toContain('999')
    await bundle.close()
  })

  it('passes a lone .js file (no .tg source) through in Rollup', async () => {
    const project = writeTempProject({
      'main.js': 'import { value } from \'./real.js\'\nconsole.log(value)\n',
      'real.js': 'export const value = 7\n',
    })
    const bundle = await rollup({
      input: path.join(project, 'main.js'),
      plugins: [togi.rollup({ togiBin: fakeBin })],
    })
    const { output } = await bundle.generate({ format: 'es' })
    expect(output[0]?.code).toMatch(/const \w+ = 7;/)
    await bundle.close()
  })

  it('ignores a stale emitted .js beside the .tg source in esbuild', async () => {
    const project = writeTempProject({
      'main.js': 'import { value } from \'./math.js\'\nconsole.log(value)\n',
      'math.js': 'export const value = 999\n',
      'math.tg': mathSource,
    })
    const result = await build({
      bundle: true,
      entryPoints: [path.join(project, 'main.js')],
      logLevel: 'silent',
      plugins: [togi.esbuild({ togiBin: fakeBin })],
      write: false,
    })
    const text = result.outputFiles[0]?.text ?? ''
    expect(text).toMatch(/(?:const|var) \w+ = 4;/)
    expect(text).not.toContain('999')
  })

  it('transforms a .tg module through a real esbuild build', async () => {
    const project = writeTempProject({
      'main.js': 'import { value } from \'./math.js\'\nconsole.log(value)\n',
      'math.tg': mathSource,
    })
    const result = await build({
      bundle: true,
      entryPoints: [path.join(project, 'main.js')],
      logLevel: 'silent',
      plugins: [togi.esbuild({ togiBin: fakeBin })],
      write: false,
    })
    const text = result.outputFiles[0]?.text ?? ''
    expect(text).toContain('console.log')
    expect(text).toMatch(/(?:const|var) \w+ = 4;/)
  })
})
