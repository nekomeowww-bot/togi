import type { CompileOptions, CompileResult } from '@togi-lang/togi'
import type { EsbuildPlugin, UnpluginInstance, VitePlugin } from 'unplugin'

import path from 'node:path'

import { existsSync } from 'node:fs'

import { compileFile, isTogiPath, stripQuery } from '@togi-lang/togi'
import { createUnplugin } from 'unplugin'

/** An esbuild plugin that compiles `.tg` / `.tgx` modules. */
export type TogiEsbuildPlugin = EsbuildPlugin

/** The parts of Vite's hot-update context the plugin uses. */
export interface TogiHotUpdateContext {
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

/** A Vite plugin (a Rollup-compatible plugin) that compiles `.tg` / `.tgx` modules. */
export type TogiPlugin = VitePlugin

/** Options for the bundler plugins. */
export interface TogiPluginOptions extends CompileOptions {}

/** Resolves a relative specifier against its importer, or `null` when left to the bundler. */
const isRelativeSpecifier = (source: string): boolean =>
  source.startsWith('./') || source.startsWith('../') || source.startsWith('/')

const resolveTogiSpecifier = (cleanSource: string, importer?: string): null | string => {
  if (path.isAbsolute(cleanSource)) {
    return cleanSource
  }
  if (importer === undefined || importer === '') {
    return null
  }
  return path.resolve(path.dirname(stripQuery(importer)), cleanSource)
}

// `togi build` rewrites `.tg` specifiers to `.js` (or `.jsx` when
// JSX is preserved); when only the `.tg` source exists on disk, map
// the emitted specifier back to it.
const emittedExtension = (cleanSource: string): '.js' | '.jsx' | undefined =>
  cleanSource.endsWith('.jsx') ? '.jsx' : cleanSource.endsWith('.js') ? '.js' : undefined

const resolveEmittedJsSpecifier = (cleanSource: string, importer: string): null | string => {
  const emitted = emittedExtension(cleanSource)
  if (emitted === undefined) {
    return null
  }
  const jsPath = path.resolve(path.dirname(stripQuery(importer)), cleanSource)
  if (existsSync(jsPath)) {
    return null
  }
  for (const extension of ['.tg', '.tgx']) {
    const candidate = `${jsPath.slice(0, -emitted.length)}${extension}`
    if (existsSync(candidate)) {
      return candidate
    }
  }
  return null
}

const resolveSpecifier = (source: string, importer?: string): null | string => {
  const cleanSource = stripQuery(source)
  if (!isRelativeSpecifier(cleanSource)) {
    return null
  }
  if (isTogiPath(cleanSource)) {
    return resolveTogiSpecifier(cleanSource, importer)
  }
  if (emittedExtension(cleanSource) !== undefined && importer !== undefined && importer !== '') {
    return resolveEmittedJsSpecifier(cleanSource, importer)
  }
  return null
}

const cleanId = (id: string): string => {
  const withoutPrefix = id.startsWith('\0') ? id.slice(1) : id
  const withoutFsPrefix = withoutPrefix.startsWith('/@fs/')
    ? withoutPrefix.slice('/@fs'.length)
    : withoutPrefix
  return stripQuery(withoutFsPrefix)
}

/**
 * The universal togi plugin, created with `createUnplugin` from the
 * `unplugin` package (github.com/unjs/unplugin). Framework accessors
 * adapt the single factory to each bundler: `togi.vite()`,
 * `togi.rollup()`, `togi.rolldown()`, `togi.esbuild()`,
 * `togi.webpack()`, and so on. The shared hooks resolve relative
 * `.tg` / `.tgx` specifiers — and the `.js` specifiers `togi build`
 * emits for them when only the `.tg` source exists — and compile each
 * module with `compileFile` from `@togi-lang/togi`, returning JavaScript
 * with a source map pointing back at the `.tg` source.
 *
 * Framework-specific handling is declared where unplugin prescribes
 * it: HMR invalidation under the `vite` override, and the esbuild
 * resolve/load filters and loader under the `esbuild` override.
 */
export const togi: UnpluginInstance<TogiPluginOptions | undefined, false> = createUnplugin<TogiPluginOptions | undefined, false>(
  (rawOptions, meta) => {
    const options: TogiPluginOptions = rawOptions ?? {}
    // Preserved-JSX compiles must go through a `jsx` loader rather
    // than `js`; remember each compile so the esbuild loader choice
    // below can follow the compiler's own decision. Only the esbuild
    // adapter asks for a loader, so only it needs the stash.
    const trackCompiles = meta.framework === 'esbuild'
    const compiled = new Map<string, CompileResult>()
    return {
      enforce: 'pre',
      esbuild: {
        loader: (_code, id) => {
          const result = compiled.get(cleanId(id))
          compiled.delete(cleanId(id))
          return result?.extension === '.jsx' || result?.jsx ? 'jsx' : 'js'
        },
        onLoadFilter: /\.tgx?$/,
        onResolveFilter: /\.(?:tgx?|jsx?)$/,
      },
      load: (id) => {
        const filePath = cleanId(id)
        if (!isTogiPath(filePath)) {
          return null
        }
        const result = compileFile(filePath, options)
        if (trackCompiles) {
          compiled.set(filePath, result)
        }
        const { code, map } = result
        return { code, map }
      },
      name: 'togi',
      resolveId: (source, importer) => resolveSpecifier(source, importer),
      vite: {
        handleHotUpdate: (context) => {
          if (!isTogiPath(context.file)) {
            return undefined
          }
          const affected = new Set<unknown>(context.modules)
          const byFile = context.server?.moduleGraph?.getModulesByFile(context.file)
          if (byFile) {
            for (const mod of byFile) {
              affected.add(mod)
            }
          }
          for (const mod of affected) {
            context.server?.moduleGraph?.invalidateModule(mod as never)
          }
          // No self-accepting boundary exists in compiled output, so Vite's
          // default propagation performs a full reload with fresh modules.
          return undefined
        },
      },
    }
  },
)

/**
 * The Vite plugin for togi, as before: `togiPlugin()` returns a plugin
 * usable directly in a Vite config. For Rollup or Rolldown configs,
 * prefer the matching framework accessors on {@link togi}
 * (`togi.rollup()`, `togi.rolldown()`), whose types those bundlers
 * accept directly.
 */
export const togiPlugin = (options: TogiPluginOptions = {}): TogiPlugin => togi.vite(options)

/** Alias for {@link togiPlugin}. */
export const createTogiPlugin = togiPlugin

/**
 * The esbuild plugin for togi, as before: `togiEsbuildPlugin()`
 * returns an esbuild plugin. (`togi.esbuild()` is the same plugin
 * reached through the universal instance.)
 */
export const togiEsbuildPlugin = (options: TogiPluginOptions = {}): TogiEsbuildPlugin =>
  togi.esbuild(options)

/** Alias for {@link togiEsbuildPlugin}. */
export const createTogiEsbuildPlugin = togiEsbuildPlugin

/** The default export is the universal {@link togi} unplugin instance. */
export default togi
