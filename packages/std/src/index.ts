/** Version of the togi standard library. */
export const version = '0.1.0' as const

/** Returns the standard library version. */
export const stdVersion = (): string => version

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
  // The default handler is defined by writing through `console.log`.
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

/** The `Clock` effect operations: reading the time and sleeping. */
export interface ClockHandler {
  now: () => number
  sleep: (ms: number) => Promise<void>
}

/**
 * A hermetic {@link ClockHandler} for tests. Time stands still until
 * {@link FakeClock.advance} moves it, and sleepers wake deterministically.
 */
export interface FakeClock extends ClockHandler {
  advance: (ms: number) => void
  readonly handler: ClockHandler
  /** Number of sleepers still waiting for time to advance past their deadline. */
  readonly pending: number
}

/** The default {@link ClockHandler}, backed by `Date.now()` and timers. */
export const clockHandler: ClockHandler = {
  now: () => Date.now(),
  sleep: async ms => new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, ms)
    void timer
  }),
}

/**
 * Creates a fake clock starting at `initialMs` (default `0`, the epoch).
 * `sleep(ms)` resolves only once `advance` has moved time to or past the
 * deadline; a non-positive sleep resolves immediately. `advance` rejects
 * negative or non-finite amounts with a `RangeError`.
 */
export const createFakeClock = (initialMs: number = 0): FakeClock => {
  if (!Number.isFinite(initialMs)) {
    throw new RangeError(`createFakeClock: initialMs must be finite, got ${initialMs}`)
  }
  let current = initialMs
  let sequence = 0
  const waiters: { due: number, resolve: () => void, sequence: number }[] = []
  const handler: ClockHandler = {
    now: () => current,
    // Not `async`: wrapping the waiter promise in an async function would
    // reorder wakeups to registration order (promise assimilation), losing
    // the deadline order `advance` resolved them in.
    // eslint-disable-next-line ts/promise-function-async
    sleep: (ms) => {
      const due = ms > 0 ? current + ms : current
      if (due <= current) {
        return Promise.resolve()
      }
      return new Promise<void>((resolve) => {
        waiters.push({ due, resolve, sequence: sequence++ })
      })
    },
  }
  return {
    advance: (ms) => {
      if (!Number.isFinite(ms) || ms < 0) {
        throw new RangeError(`FakeClock.advance: ms must be finite and >= 0, got ${ms}`)
      }
      current += ms
      waiters.sort((a, b) => a.due - b.due || a.sequence - b.sequence)
      let dueCount = 0
      while (dueCount < waiters.length && (waiters[dueCount]?.due ?? Infinity) <= current) {
        dueCount++
      }
      for (const waiter of waiters.splice(0, dueCount)) {
        waiter.resolve()
      }
    },
    ...handler,
    handler,
    get pending() {
      return waiters.length
    },
  }
}

/**
 * A unit of work a {@link TaskHandler} runs. It receives the task's abort
 * signal so cooperative tasks can stop early when cancelled; the argument
 * may be ignored.
 */
export type TaskFunction<T> = (signal: AbortSignal) => Promise<T> | T

/** A handle to a task started by {@link TaskHandler.spawn}. */
export interface TaskHandle<T> {
  cancel: () => void
  join: () => Promise<T>
  readonly promise: Promise<T>
  readonly signal: AbortSignal
}

/** The `Task` effect operations (ADR-0030): concurrent composition plus spawn/join. */
export interface TaskHandler {
  all: <T>(tasks: readonly TaskFunction<T>[]) => Promise<T[]>
  join: <T>(handle: TaskHandle<T>) => Promise<T>
  race: <T>(tasks: readonly TaskFunction<T>[]) => Promise<T>
  spawn: <T>(task: TaskFunction<T>) => TaskHandle<T>
}

const spawnTask = <T>(task: TaskFunction<T>): TaskHandle<T> => {
  const controller = new AbortController()
  let promise: Promise<T>
  try {
    promise = Promise.resolve(task(controller.signal))
  }
  catch (error) {
    promise = Promise.reject(error)
  }
  // A spawned task nobody joins must not crash the process as an
  // unhandled rejection; joiners still observe the rejection.
  void promise.catch(() => undefined)

  return ({
    cancel: () => {
      controller.abort()
    },
    join: async () => promise,
    promise,
    signal: controller.signal,
  })
}

/** The default {@link TaskHandler}, backed by the JavaScript event loop. */
export const taskHandler: TaskHandler = {
  all: async tasks => Promise.all(tasks.map(async task => spawnTask(task).promise)),
  join: async handle => handle.promise,
  race: async tasks => Promise.race(tasks.map(async task => spawnTask(task).promise)),
  spawn: spawnTask,
}

/**
 * A deterministic, cancellable {@link TaskHandler} for tests. Spawned tasks
 * do not run until they are joined or {@link TestTaskHandler.runAll} runs
 * them, and queued tasks then run one at a time in spawn order, so every
 * interleaving is reproducible.
 */
export interface TestTaskHandler extends TaskHandler {
  cancelAll: () => void
  readonly handler: TaskHandler
  /** Number of spawned tasks that have not started yet. */
  readonly pending: number
  runAll: () => Promise<void>
}

/**
 * Creates the deterministic test task handler. `all` runs its tasks one at
 * a time in array order and cancels the rest on the first rejection;
 * `race` runs tasks in order and returns the first success, throwing the
 * first error when every task fails (and a `RangeError` for no tasks).
 */
export const createTestTaskHandler = (): TestTaskHandler => {
  interface Entry {
    controller: AbortController
    reject: (reason: unknown) => void
    resolve: (value: unknown) => void
    start: () => Promise<void>
    state: 'queued' | 'running' | 'settled'
    task: TaskFunction<unknown>
  }

  const queue: Entry[] = []
  const entries = new WeakMap<TaskHandle<unknown>, Entry>()

  const dequeue = (entry: Entry): void => {
    const index = queue.indexOf(entry)
    if (index >= 0) {
      queue.splice(index, 1)
    }
  }

  const finish = (entry: Entry, settle: () => void): void => {
    dequeue(entry)
    entry.state = 'settled'
    settle()
  }

  const cancelEntry = (entry: Entry): void => {
    if (entry.state === 'settled') {
      return
    }
    entry.controller.abort()
    if (entry.state === 'queued') {
      finish(entry, () => entry.reject(entry.controller.signal.reason))
    }
  }

  const runEntry = async (entry: Entry): Promise<void> => {
    if (entry.state !== 'queued') {
      return
    }
    dequeue(entry)
    entry.state = 'running'
    try {
      const value = await entry.task(entry.controller.signal)
      entry.state = 'settled'
      entry.resolve(value)
    }
    catch (error) {
      entry.state = 'settled'
      entry.reject(error)
      throw error
    }
  }

  const spawnEntry = <T>(task: TaskFunction<T>): TaskHandle<T> => {
    const controller = new AbortController()
    let resolvePromise: ((value: T) => void) | undefined
    let rejectPromise: ((reason: unknown) => void) | undefined
    const promise = new Promise<T>((resolve, reject) => {
      resolvePromise = resolve
      rejectPromise = reject
    })
    // As in the default handler, an unjoined rejection must not surface
    // as an unhandled rejection.
    void promise.catch(() => undefined)
    const entry: Entry = {
      controller,
      reject: reason => rejectPromise?.(reason),
      // The erased entry resolves with `unknown`; the value originates
      // from this spawn's `TaskFunction<T>`, so narrowing back is safe.
      resolve: value => resolvePromise?.(value as T),
      start: async () => runEntry(entry),
      state: 'queued',
      task,
    }
    const handle: TaskHandle<T> = {
      cancel: () => {
        cancelEntry(entry)
      },
      join: async () => promise,
      promise,
      signal: controller.signal,
    }
    entries.set(handle, entry)
    queue.push(entry)
    return handle
  }

  const joinEntry = async <T>(handle: TaskHandle<T>): Promise<T> => {
    const entry = entries.get(handle)
    if (entry === undefined) {
      return handle.promise
    }
    await entry.start()
    return handle.promise
  }

  const allEntries = async <T>(tasks: readonly TaskFunction<T>[]): Promise<T[]> => {
    const handles = tasks.map(task => spawnEntry(task))
    const results: T[] = []
    try {
      for (const handle of handles) {
        results.push(await joinEntry(handle))
      }
    }
    catch (error) {
      for (const handle of handles) {
        handle.cancel()
      }
      throw error
    }
    return results
  }

  const raceEntries = async <T>(tasks: readonly TaskFunction<T>[]): Promise<T> => {
    if (tasks.length === 0) {
      throw new RangeError('race: at least one task is required')
    }
    const handles = tasks.map(task => spawnEntry(task))
    let firstError: unknown
    let hasError = false
    try {
      for (const handle of handles) {
        try {
          return await joinEntry(handle)
        }
        catch (error) {
          if (!hasError) {
            hasError = true
            firstError = error
          }
        }
      }
      throw firstError
    }
    finally {
      for (const handle of handles) {
        handle.cancel()
      }
    }
  }

  const handler: TaskHandler = {
    all: allEntries,
    join: joinEntry,
    race: raceEntries,
    spawn: spawnEntry,
  }

  return {
    ...handler,
    cancelAll: () => {
      while (queue.length > 0) {
        cancelEntry(queue[0])
      }
    },
    handler,
    get pending() {
      return queue.length
    },
    runAll: async () => {
      let firstError: unknown
      let hasError = false
      while (queue.length > 0) {
        const entry = queue[0]
        try {
          await entry.start()
        }
        catch (error) {
          if (!hasError) {
            hasError = true
            firstError = error
          }
        }
      }
      if (hasError) {
        throw firstError
      }
    },
  }
}

/** The handler evidence for the three `std` effects, keyed by effect name. */
export interface StdHandlers {
  Clock: ClockHandler
  Console: ConsoleHandler
  Task: TaskHandler
}

/** Handler evidence using the default (non-hermetic) `std` handlers. */
export const defaultHandlers: StdHandlers = {
  Clock: clockHandler,
  Console: consoleHandler,
  Task: taskHandler,
}

/** The hermetic pieces behind {@link TestHandlers}. */
export interface TestHandlers {
  clock: FakeClock
  console: MemoryConsole
  handlers: StdHandlers
  tasks: TestTaskHandler
}

/**
 * Creates a fully hermetic handler set for tests: captured console output,
 * a fake clock, and a deterministic task runner. `options.clockStartMs`
 * sets the fake clock's start time.
 */
export const createTestHandlers = (options: { clockStartMs?: number } = {}): TestHandlers => {
  const memoryConsole = createMemoryConsole()
  const clock = createFakeClock(options.clockStartMs ?? 0)
  const tasks = createTestTaskHandler()
  return {
    clock,
    console: memoryConsole,
    handlers: { Clock: clock.handler, Console: memoryConsole.handler, Task: tasks.handler },
    tasks,
  }
}
