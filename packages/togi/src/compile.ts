import type { CompileOptions } from './binary'

import path from 'node:path'
import process from 'node:process'

import { spawnSync } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'

import { isMissingBinaryError, resolveTogiBinary, TogiCompileError } from './binary'

/** The result of compiling one `.tg` / `.tgx` file. */
export interface CompileResult {
  /** JavaScript source, with any external `sourceMappingURL` comment removed. */
  code: string
  /** TypeScript declarations emitted beside the JavaScript. */
  dts: string
  /** Emitted file extension: `.jsx` when JSX is preserved, else `.js`. */
  extension: '.js' | '.jsx'
  /** Whether native JSX is preserved (`"jsx": "preserve"`). */
  jsx: boolean
  /** Source map pointing back at the `.tg` / `.tgx` source. */
  map: TogiSourceMap
}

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

const togiExtension = /\.tgx?$/
/** Bundler ids can carry `?query` / `#hash` suffixes; strip them before matching. */
export const stripQuery = (id: string): string => id.split(/[?#]/, 1)[0] ?? id

export const isTogiPath = (id: string): boolean => togiExtension.test(stripQuery(id))

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value)

export const parseSourceMap = (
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

export const stripSourceMappingUrl = (code: string): string =>
  code.replace(/\n\/\/[#@] sourceMappingURL=[^\n]*\n?$/, '\n')

/** A `.tg` / `.tgx` source resolved for compilation. */
export interface PreparedSource {
  sourcePath: string
  sourceText: string | undefined
}

/** Resolves `filePath` and reads its text, shared by the binary and native paths. */
export const prepareSource = (filePath: string): PreparedSource => {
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
  return { sourcePath, sourceText }
}

/**
 * Compiles one `.tg` / `.tgx` file by invoking `togi build` into a
 * temporary directory (removed before returning) and reading back the
 * emitted JavaScript, source map, and declarations.
 *
 * @throws {TogiCompileError} with compiler diagnostics on failure.
 */
export const compileFileViaBinary = (
  filePath: string,
  options: CompileOptions = {},
): CompileResult => {
  const { sourcePath, sourceText } = prepareSource(filePath)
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
    // `togi build` writes `.jsx` (not `.js`) for `"jsx": "preserve"`
    // projects; check `.js` first, then fall back to `.jsx`.
    const extension: '.js' | '.jsx' = existsSync(path.join(outDir, `${stem}.js`))
      ? '.js'
      : existsSync(path.join(outDir, `${stem}.jsx`))
        ? '.jsx'
        : '.js'
    const code = stripSourceMappingUrl(readOutputFile(`${stem}${extension}`))
    const mapText = readOutputFile(`${stem}${extension}.map`)
    const dts = readOutputFile(`${stem}.d.ts`)
    return {
      code,
      dts,
      extension,
      jsx: extension === '.jsx',
      map: parseSourceMap(mapText, sourcePath, sourceText),
    }
  }
  finally {
    rmSync(outDir, { force: true, recursive: true })
  }
}
