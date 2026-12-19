import type { CompileOptions, TogiSourceMap } from '@togi-lang/togi'

import path from 'node:path'

import { Buffer } from 'node:buffer'
import { existsSync } from 'node:fs'

import { compileFile, isTogiPath, stripQuery } from '@togi-lang/togi'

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

/** The minimal Vite / Rolldown / Rollup plugin shape this package returns. */
export interface TogiPlugin {
  enforce: 'pre'
  handleHotUpdate: (context: TogiHotUpdateContext) => never[] | undefined
  load: (id: string) => null | { code: string, map: TogiSourceMap }
  name: 'togi'
  resolveId: (source: string, importer?: string) => null | string
}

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
 * A zero-dependency Vite / Rolldown / Rollup plugin that compiles
 * `.tg` / `.tgx` modules with the `togi` binary.
 */
export const togiPlugin = (options: TogiPluginOptions = {}): TogiPlugin => ({
  enforce: 'pre',
  handleHotUpdate: (context) => {
    if (!isTogiPath(context.file)) {
      return undefined
    }
    const invalidate = context.server?.moduleGraph?.invalidateModule
    if (invalidate !== undefined) {
      const affected = new Set<unknown>(context.modules)
      const byFile = context.server?.moduleGraph?.getModulesByFile(context.file)
      if (byFile !== undefined) {
        for (const mod of byFile) {
          affected.add(mod)
        }
      }
      for (const mod of affected) {
        invalidate(mod)
      }
    }
    // No self-accepting boundary exists in compiled output, so Vite's
    // default propagation performs a full reload with fresh modules.
    return undefined
  },
  load: (id) => {
    const filePath = cleanId(id)
    if (!isTogiPath(filePath)) {
      return null
    }
    const { code, map } = compileFile(filePath, options)
    return { code, map }
  },
  name: 'togi',
  resolveId: (source, importer) => resolveSpecifier(source, importer),
})

/** Alias for {@link togiPlugin}. */
export const createTogiPlugin = togiPlugin

/** The parts of esbuild's plugin build object the plugin uses. */
export interface TogiEsbuildBuild {
  onLoad: (
    options: { filter: RegExp, namespace?: string },
    callback: (args: {
      path: string
    }) => undefined | { contents: string, loader: string, pluginData?: unknown },
  ) => void
  onResolve: (
    options: { filter: RegExp, namespace?: string },
    callback: (args: {
      importer: string
      path: string
    }) => undefined | { namespace?: string, path: string },
  ) => void
}

/** An esbuild plugin that compiles `.tg` / `.tgx` modules with the `togi` binary. */
export interface TogiEsbuildPlugin {
  name: 'togi'
  setup: (build: TogiEsbuildBuild) => void
}

/**
 * The esbuild counterpart of {@link togiPlugin}. Emitted `.js`
 * specifiers whose `.tg` source exists resolve back to that source,
 * and compiled output carries its source map inline.
 */
export const togiEsbuildPlugin = (options: TogiPluginOptions = {}): TogiEsbuildPlugin => ({
  name: 'togi',
  setup: (build) => {
    build.onResolve({ filter: /\.(js|jsx)$/ }, (args) => {
      const resolved = resolveSpecifier(args.path, args.importer)
      return resolved === null ? undefined : { path: resolved }
    })
    build.onLoad({ filter: /\.tgx?$/ }, (args) => {
      const result = compileFile(args.path, options)
      const { code, map } = result
      const inlineMap = Buffer.from(JSON.stringify(map), 'utf8').toString('base64')
      return {
        contents: `${code.replace(/\n?$/, '\n')}//# sourceMappingURL=data:application/json;base64,${inlineMap}\n`,
        // Preserved JSX must go through esbuild's JSX loader, not `js`.
        loader: result.extension === '.jsx' || result.jsx ? 'jsx' : 'js',
      }
    })
  },
})

/** Alias for {@link togiEsbuildPlugin}. */
export const createTogiEsbuildPlugin = togiEsbuildPlugin
