/** The {@link ConsoleLevel} operation signatures, shared by every console handler. */
export interface ConsoleHandler {
  error: (message: string) => void
  log: (message: string) => void
  warn: (message: string) => void
}

/** Output severity a {@link ConsoleHandler} writes at. */
export type ConsoleLevel = 'error' | 'log' | 'warn'

/**
 * A hermetic {@link ConsoleHandler} for tests: it is the handler itself and
 * also exposes every line written to it, in order.
 */
export interface MemoryConsole extends ConsoleHandler {
  clear: () => void
  readonly entries: readonly MemoryConsoleEntry[]
  readonly handler: ConsoleHandler
}

/** One line captured by a {@link MemoryConsole}. */
export interface MemoryConsoleEntry {
  level: ConsoleLevel
  message: string
}

/** The default {@link ConsoleHandler}, writing to `console`. */
export const consoleHandler: ConsoleHandler = {
  error: message => console.error(message),
  // eslint-disable-next-line no-console
  log: message => console.log(message),
  warn: message => console.warn(message),
}

/**
 * Creates a hermetic console for tests. Everything written through it is
 * captured in `entries` (in write order) instead of reaching `console`.
 */
export const createMemoryConsole = (): MemoryConsole => {
  const entries: MemoryConsoleEntry[] = []
  const record = (level: ConsoleLevel) => (message: string): void => {
    entries.push({ level, message })
  }
  const handler: ConsoleHandler = {
    error: record('error'),
    log: record('log'),
    warn: record('warn'),
  }
  return {
    ...handler,
    clear: () => {
      entries.length = 0
    },
    entries,
    handler,
  }
}
