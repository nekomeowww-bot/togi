import { resolveSumuBinary } from '@togi-lang/sumu'

/** Where the `sumu` binary comes from: an explicit setting wins over discovery. */
export interface SumuPathOptions {
  /** The `togi.sumu.path` setting; empty or blank means discover. */
  configuredPath?: string
  /** Workspace folder the discovery walk starts from. */
  workspaceFolder?: string
}

/** Resolves the `sumu` binary: the configured path, else `@togi-lang/sumu` discovery. */
export const resolveSumuPath = (options: SumuPathOptions = {}): string => {
  const configured = options.configuredPath?.trim() ?? ''
  if (configured !== '') {
    return configured
  }
  return options.workspaceFolder === undefined
    ? resolveSumuBinary()
    : resolveSumuBinary({ cwd: options.workspaceFolder })
}

/** The server process to spawn for the language server. */
export interface ServerCommand {
  args: string[]
  command: string
}

/** The `sumu lsp` invocation for the language server. */
export const resolveServerCommand = (options: SumuPathOptions = {}): ServerCommand => ({
  args: ['lsp'],
  command: resolveSumuPath(options),
})

/** Quotes a path for a POSIX shell command line when it needs it. */
export const shellQuote = (value: string): string =>
  /[\s"'`]/.test(value) ? `'${value.replaceAll('\'', '\'\\\'\'')}'` : value
