import path from 'node:path'
import process from 'node:process'

import { Buffer } from 'node:buffer'
import { spawnSync } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'

/** Name of the togi CLI package. */
export const name = '@togi-lang/togi' as const

/** Options shared by {@link compileFile} and the bundler plugins. */
export interface CompileOptions {
  /** Directory the compiler process runs in. Defaults to `process.cwd()`. */
  cwd?: string
  /** Path to the `togi` binary. Overrides `TOGI_BIN` and workspace discovery. */
  togiBin?: string
}

/** The result of compiling one `.tg` / `.tgx` file. */
export interface CompileResult {
  /** JavaScript source, with any external `sourceMappingURL` comment removed. */
  code: string
  /** TypeScript declarations emitted beside the JavaScript. */
  dts: string
  /** Source map pointing back at the `.tg` / `.tgx` source. */
  map: TogiSourceMap
}

/** Why a compile failed. */
export type TogiErrorCode
  = | 'BINARY_NOT_FOUND'
    | 'COMPILE_FAILED'
    | 'INVALID_EXTENSION'
    | 'INVALID_OUTPUT'
    | 'SOURCE_NOT_FOUND'

/** A source map in the shape bundlers accept from a `load` hook. */
export interface TogiSourceMap {
  file?: string
  mappings: string
  names: string[]
  sourceRoot?: string
  sources: string[]
  sourcesContent?: string[]
  version: 3
}

/** A typed failure from invoking the `togi` binary. */
export class TogiCompileError extends Error {
  readonly code: TogiErrorCode
  readonly diagnostics?: string
  readonly exitCode?: number

  constructor(
    message: string,
    options: {
      cause?: unknown
      code: TogiErrorCode
      diagnostics?: string
      exitCode?: number
    },
  ) {
    super(message, options.cause === undefined ? undefined : { cause: options.cause })
    this.name = 'TogiCompileError'
    this.code = options.code
    this.exitCode = options.exitCode
    this.diagnostics = options.diagnostics
  }
}

const togiExtension = /\.tgx?$/
/** Bundler ids can carry `?query` / `#hash` suffixes; strip them before matching. */
const stripQuery = (id: string): string => id.split(/[?#]/, 1)[0] ?? id

const isTogiPath = (id: string): boolean => togiExtension.test(stripQuery(id))

const binaryFileName = (): string =>
  process.platform === 'win32' ? 'togi.exe' : 'togi'

const isMissingBinaryError = (error: Error): boolean =>
  'code' in error && (error as { code?: unknown }).code === 'ENOENT'

const ancestorsOf = (start: string): string[] => {
  const dirs: string[] = []
  let dir = path.resolve(start)
  for (;;) {
    dirs.push(dir)
    const parent = path.dirname(dir)
    if (parent === dir) {
      return dirs
    }
    dir = parent
  }
}

const workspaceBinaryIn = (dir: string): string | undefined => {
  for (const profile of ['release', 'debug']) {
    const candidate = path.join(dir, 'target', profile, binaryFileName())
    if (existsSync(candidate)) {
      return candidate
    }
  }
  return undefined
}

/**
 * Finds the `togi` binary: `options.togiBin`, then `$TOGI_BIN`, then a
 * workspace `target/release/togi` or `target/debug/togi` walking up from
 * `options.cwd` (default `process.cwd()`) and `options.fromDir`, and
 * finally bare `togi` for lookup on `PATH`.
 */
export const resolveTogiBinary = (options: CompileOptions & { fromDir?: string } = {}): string => {
  if (options.togiBin !== undefined && options.togiBin !== '') {
    return options.togiBin
  }
  const fromEnv = process.env.TOGI_BIN
  if (fromEnv !== undefined && fromEnv !== '') {
    return fromEnv
  }
  const seen = new Set<string>()
  const starts = [options.cwd ?? process.cwd(), options.fromDir].filter(
    (dir): dir is string => dir !== undefined && dir !== '',
  )
  for (const start of starts) {
    for (const dir of ancestorsOf(start)) {
      if (seen.has(dir)) {
        continue
      }
      seen.add(dir)
      const found = workspaceBinaryIn(dir)
      if (found !== undefined) {
        return found
      }
    }
  }
  return 'togi'
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value)

const parseSourceMap = (
  text: string,
  sourcePath: string,
  sourceText: string | undefined,
): TogiSourceMap => {
  let parsed: unknown
  try {
    parsed = JSON.parse(text) as unknown
  }
  catch (cause) {
    throw new TogiCompileError(
      `togi produced an invalid source map for ${sourcePath}: not valid JSON`,
      { cause, code: 'INVALID_OUTPUT' },
    )
  }
  if (!isRecord(parsed) || parsed.version !== 3) {
    throw new TogiCompileError(
      `togi produced an invalid source map for ${sourcePath}: expected a version 3 source map`,
      { code: 'INVALID_OUTPUT' },
    )
  }
  const sourceDir = path.dirname(sourcePath)
  const rawSources = Array.isArray(parsed.sources)
    ? parsed.sources.filter((source): source is string => typeof source === 'string')
    : []
  const sources
    = rawSources.length === 0
      ? [sourcePath]
      : rawSources.map(source =>
          path.isAbsolute(source) ? source : path.resolve(sourceDir, source),
        )
  const rawContents = Array.isArray(parsed.sourcesContent)
    ? parsed.sourcesContent.filter(
        (content): content is string => typeof content === 'string',
      )
    : undefined
  const sourcesContent
    = rawContents !== undefined && rawContents.length === sources.length
      ? rawContents
      : sourceText !== undefined && sources.length === 1
        ? [sourceText]
        : undefined
  return {
    version: 3,
    ...(typeof parsed.file === 'string' ? { file: parsed.file } : {}),
    sources,
    ...(sourcesContent === undefined ? {} : { sourcesContent }),
    ...(typeof parsed.sourceRoot === 'string' ? { sourceRoot: parsed.sourceRoot } : {}),
    mappings: typeof parsed.mappings === 'string' ? parsed.mappings : '',
    names: Array.isArray(parsed.names)
      ? parsed.names.filter((entry): entry is string => typeof entry === 'string')
      : [],
  }
}

const stripSourceMappingUrl = (code: string): string =>
  code.replace(/\n\/\/[#@] sourceMappingURL=[^\n]*\n?$/, '\n')

/**
 * Compiles one `.tg` / `.tgx` file by invoking `togi build` into a
 * temporary directory (removed before returning) and reading back the
 * emitted JavaScript, source map, and declarations.
 *
 * @throws {TogiCompileError} with compiler diagnostics on failure.
 */
export const compileFile = (filePath: string, options: CompileOptions = {}): CompileResult => {
  const cleanPath = stripQuery(filePath)
  if (!isTogiPath(cleanPath)) {
    throw new TogiCompileError(`${cleanPath} is not a .tg or .tgx file`, {
      code: 'INVALID_EXTENSION',
    })
  }
  const sourcePath = path.resolve(cleanPath)
  if (!existsSync(sourcePath)) {
    throw new TogiCompileError(`cannot read ${sourcePath}: no such file`, {
      code: 'SOURCE_NOT_FOUND',
    })
  }
  let sourceText: string | undefined
  try {
    sourceText = readFileSync(sourcePath, 'utf8')
  }
  catch {
    sourceText = undefined
  }
  const bin = resolveTogiBinary({ ...options, fromDir: path.dirname(sourcePath) })
  const outDir = mkdtempSync(path.join(tmpdir(), 'togi-compile-'))
  try {
    const result = spawnSync(bin, ['build', sourcePath, '--out-dir', outDir], {
      cwd: options.cwd ?? process.cwd(),
      encoding: 'utf8',
    })
    if (result.error !== undefined) {
      if (isMissingBinaryError(result.error)) {
        throw new TogiCompileError(
          `cannot find the togi binary (${bin}); install togi, build it in this workspace, or set TOGI_BIN`,
          { cause: result.error, code: 'BINARY_NOT_FOUND' },
        )
      }
      throw new TogiCompileError(`cannot run ${bin}: ${result.error.message}`, {
        cause: result.error,
        code: 'BINARY_NOT_FOUND',
      })
    }
    const stderr = typeof result.stderr === 'string' ? result.stderr : ''
    const stdout = typeof result.stdout === 'string' ? result.stdout : ''
    if (result.status !== 0) {
      const diagnostics = stderr.trim() === '' ? stdout.trim() : stderr.trimEnd()
      throw new TogiCompileError(
        diagnostics === ''
          ? `togi failed to compile ${sourcePath} (exit ${result.status ?? 'unknown'})`
          : `togi failed to compile ${sourcePath}:\n${diagnostics}`,
        {
          code: 'COMPILE_FAILED',
          diagnostics: diagnostics === '' ? undefined : diagnostics,
          exitCode: result.status ?? undefined,
        },
      )
    }
    const stem = path.parse(sourcePath).name
    const readOutputFile = (name: string): string => {
      const outputPath = path.join(outDir, name)
      try {
        return readFileSync(outputPath, 'utf8')
      }
      catch (cause) {
        throw new TogiCompileError(`togi did not write the expected output ${outputPath}`, {
          cause,
          code: 'INVALID_OUTPUT',
        })
      }
    }
    const code = stripSourceMappingUrl(readOutputFile(`${stem}.js`))
    const mapText = readOutputFile(`${stem}.js.map`)
    const dts = readOutputFile(`${stem}.d.ts`)
    return { code, dts, map: parseSourceMap(mapText, sourcePath, sourceText) }
  }
  finally {
    rmSync(outDir, { force: true, recursive: true })
  }
}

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

// `togi build` rewrites `.tg` specifiers to `.js`; when only the `.tg`
// source exists on disk, map the emitted specifier back to it.
const resolveEmittedJsSpecifier = (cleanSource: string, importer: string): null | string => {
  const jsPath = path.resolve(path.dirname(stripQuery(importer)), cleanSource)
  if (existsSync(jsPath)) {
    return null
  }
  for (const extension of ['.tg', '.tgx']) {
    const candidate = `${jsPath.slice(0, -'.js'.length)}${extension}`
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
  if (cleanSource.endsWith('.js') && importer !== undefined && importer !== '') {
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
    build.onResolve({ filter: /\.js$/ }, (args) => {
      const resolved = resolveSpecifier(args.path, args.importer)
      return resolved === null ? undefined : { path: resolved }
    })
    build.onLoad({ filter: /\.tgx?$/ }, (args) => {
      const { code, map } = compileFile(args.path, options)
      const inlineMap = Buffer.from(JSON.stringify(map), 'utf8').toString('base64')
      return {
        contents: `${code.replace(/\n?$/, '\n')}//# sourceMappingURL=data:application/json;base64,${inlineMap}\n`,
        loader: 'js',
      }
    })
  },
})

/** Alias for {@link togiEsbuildPlugin}. */
export const createTogiEsbuildPlugin = togiEsbuildPlugin
