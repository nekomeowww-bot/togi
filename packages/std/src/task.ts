/**
 * A unit of work a {@link TaskHandler} runs. It receives the task's abort
 * signal so cooperative tasks can stop early when cancelled; the argument
 * may be ignored.
 */
export type TaskFunction<T> = (signal: AbortSignal) => Promise<T> | T

/** A handle to a task started by {@link TaskHandler.spawn}. */
export interface TaskHandle<T> {
  cancel: () => void
  join: () => T
  /** Legacy async view of the outcome (already settled by `join` time). */
  readonly promise: Promise<T>
  readonly signal: AbortSignal
}

/**
 * The `Task` effect operations (ADR-0030): `spawn`/`all`/`allMap`/`race`/`sleep`, plus spawn's `join` handle.
 *
 * Handlers are synchronous and deterministic, matching the togi
 * signatures (results are values, never `Promise`s): tasks run one at
 * a time in input order, and `sleep` advances a virtual clock instead
 * of waiting in real time. A task closure returning a thenable fails
 * loudly rather than leaking a `Promise` where a value was typed.
 */
export interface TaskHandler {
  all: <T>(tasks: readonly TaskFunction<T>[]) => T[]
  allMap: <A, B>(items: readonly A[], f: (item: A) => B | Promise<B>) => B[]
  join: <T>(handle: TaskHandle<T>) => T
  race: <T>(tasks: readonly TaskFunction<T>[]) => T
  sleep: (ms: number) => void
  spawn: <T>(task: TaskFunction<T>) => TaskHandle<T>
}

const assertSleepMs = (ms: number): void => {
  if (Number.isFinite(ms) && ms >= 0) {
    return
  }
  throw new RangeError(`sleep: ms must be finite and >= 0, got ${ms}`)
}

const isThenable = (value: unknown): value is PromiseLike<unknown> =>
  value !== null
  && (typeof value === 'object' || typeof value === 'function')
  && typeof (value as { then?: unknown }).then === 'function'

interface UnsupportedTaskError extends Error {
  unsupportedTaskAsync: true
}

const unsupportedTaskError = (): UnsupportedTaskError => {
  const error = new Error(
    'Task: async closures are not supported (a Task closure returned a thenable); '
    + 'Task handlers are synchronous — handle the async work elsewhere',
  ) as UnsupportedTaskError
  error.unsupportedTaskAsync = true
  return error
}

const isUnsupportedTaskError = (error: unknown): error is UnsupportedTaskError =>
  typeof error === 'object' && error !== null
  && (error as { unsupportedTaskAsync?: unknown }).unsupportedTaskAsync === true

/**
 * Runs one task closure synchronously. A thenable result is discarded
 * (its rejection swallowed so it cannot crash the process as an
 * unhandled rejection) and reported with the unsupported-async error.
 */
const runSyncTask = <T>(task: () => Promise<T> | T): T => {
  const result = task()
  if (isThenable(result)) {
    result.then(() => undefined, () => undefined)
    throw unsupportedTaskError()
  }
  return result
}

const runSyncFunction = <T>(task: TaskFunction<T>): T => {
  const controller = new AbortController()
  // eslint-disable-next-line ts/promise-function-async
  return runSyncTask(() => task(controller.signal))
}

/** Outcome of a spawned task that ran to completion (or threw). */
type Outcome<T> = { error: unknown, ok: false } | { ok: true, value: T }

const spawnTask = <T>(task: TaskFunction<T>): TaskHandle<T> => {
  const controller = new AbortController()
  let outcome: Outcome<T>
  try {
    // eslint-disable-next-line ts/promise-function-async
    outcome = { ok: true, value: runSyncTask(() => task(controller.signal)) }
  }
  catch (error) {
    // An async closure fails loudly from `spawn` itself (as in the
    // `sumu test` runner); a synchronous throw is captured on the
    // handle, so an unjoined spawn failure does not by itself fail
    // the caller — joiners still observe it.
    if (isUnsupportedTaskError(error)) {
      throw error
    }
    outcome = { error, ok: false }
  }
  const promise: Promise<T> = outcome.ok
    ? Promise.resolve(outcome.value)
    : Promise.reject(outcome.error)
  // A spawned task nobody joins must not crash the process as an
  // unhandled rejection; joiners still observe the failure.
  void promise.catch(() => undefined)

  return {
    cancel: () => {
      controller.abort()
    },
    join: () => {
      if (outcome.ok) {
        return outcome.value
      }
      throw outcome.error
    },
    promise,
    signal: controller.signal,
  }
}

/**
 * Creates a synchronous, deterministic {@link TaskHandler}. `sleep`
 * advances the handler's virtual clock (and `options.onSleep`, used
 * to wire a clock so `sleep` is visible to `Clock.now()`).
 */
export const createTaskHandler = (
  options: { onSleep?: (ms: number) => void } = {},
): TaskHandler => {
  return {
    all: tasks => tasks.map(task => runSyncFunction(task)),
    // Mapping in input order preserves that order in the results.
    // eslint-disable-next-line ts/promise-function-async
    allMap: (items, f) => items.map(item => runSyncTask(() => f(item))),
    join: handle => handle.join(),
    race: (tasks) => {
      if (tasks.length === 0) {
        throw new RangeError('race: at least one task is required')
      }
      let firstError: unknown
      let hasError = false
      for (const task of tasks) {
        try {
          return runSyncFunction(task)
        }
        catch (error) {
          if (isUnsupportedTaskError(error)) {
            throw error
          }
          if (!hasError) {
            hasError = true
            firstError = error
          }
        }
      }
      throw firstError
    },
    sleep: (ms) => {
      assertSleepMs(ms)
      options.onSleep?.(ms)
    },
    spawn: spawnTask,
  }
}

/** The default {@link TaskHandler}: synchronous and deterministic (see {@link createTaskHandler}). */
export const taskHandler: TaskHandler = createTaskHandler()

/**
 * A deterministic, cancellable {@link TaskHandler} for tests. Spawned tasks
 * do not run until they are joined or {@link TestTaskHandler.runAll} runs
 * them, and queued tasks then run one at a time in spawn order, so every
 * interleaving is reproducible. Execution itself is synchronous, with
 * the same thenable rejection as the default handler.
 */
export interface TestTaskHandler extends TaskHandler {
  cancelAll: () => void
  readonly handler: TaskHandler
  /** Number of spawned tasks that have not started yet. */
  readonly pending: number
  runAll: () => void
}

/**
 * Creates the deterministic test task handler. `all` runs its tasks one at
 * a time in array order and cancels the rest on the first failure;
 * `race` runs tasks in order and returns the first success, throwing the
 * first error when every task fails (and a `RangeError` for no tasks).
 * `options.onSleep`, when given, is called with each validated sleep
 * duration (used by `createTestHandlers` to advance its fake clock).
 */
export const createTestTaskHandler = (
  options: { onSleep?: (ms: number) => void } = {},
): TestTaskHandler => {
  interface Entry {
    controller: AbortController
    outcome?: Outcome<unknown>
    reject: (reason: unknown) => void
    resolve: (value: unknown) => void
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

  const finish = (entry: Entry, outcome: Outcome<unknown>): void => {
    dequeue(entry)
    entry.state = 'settled'
    entry.outcome = outcome
    if (outcome.ok) {
      entry.resolve(outcome.value)
    }
    else {
      entry.reject(outcome.error)
    }
  }

  const cancelEntry = (entry: Entry): void => {
    if (entry.state === 'settled') {
      return
    }
    entry.controller.abort()
    if (entry.state === 'queued') {
      finish(entry, { error: entry.controller.signal.reason, ok: false })
    }
  }

  const runEntry = (entry: Entry): void => {
    if (entry.state !== 'queued') {
      return
    }
    dequeue(entry)
    entry.state = 'running'
    try {
      const value = runSyncTask(() => entry.task(entry.controller.signal))
      finish(entry, { ok: true, value })
    }
    catch (error) {
      finish(entry, { error, ok: false })
    }
  }

  const joinEntry = <T>(handle: TaskHandle<T>): T => {
    const entry = entries.get(handle)
    if (entry === undefined) {
      return handle.join()
    }
    runEntry(entry)
    if (entry.outcome?.ok) {
      // The erased entry outcome originates from this spawn's
      // `TaskFunction<T>`, so narrowing back is safe.
      return entry.outcome.value as T
    }
    throw entry.outcome?.error
  }

  const spawnEntry = <T>(task: TaskFunction<T>): TaskHandle<T> => {
    const controller = new AbortController()
    let resolvePromise: ((value: T) => void) | undefined
    let rejectPromise: ((reason: unknown) => void) | undefined
    const promise = new Promise<T>((resolve, reject) => {
      resolvePromise = resolve
      rejectPromise = reject
    })
    void promise.catch(() => undefined)
    const entry: Entry = {
      controller,
      reject: reason => rejectPromise?.(reason),
      // The erased entry resolves with `unknown`; the value originates
      // from this spawn's `TaskFunction<T>`, so narrowing back is safe.
      resolve: value => resolvePromise?.(value as T),
      state: 'queued',
      task,
    }
    const handle: TaskHandle<T> = {
      cancel: () => {
        cancelEntry(entry)
      },
      join: () => joinEntry(handle),
      promise,
      signal: controller.signal,
    }
    entries.set(handle, entry)
    queue.push(entry)
    return handle
  }

  const allEntries = <T>(tasks: readonly TaskFunction<T>[]): T[] => {
    const handles = tasks.map(task => spawnEntry(task))
    try {
      return handles.map(handle => joinEntry(handle))
    }
    catch (error) {
      for (const handle of handles) {
        handle.cancel()
      }
      throw error
    }
  }

  // Sequential in input order, so the results preserve that order
  // under the seeded scheduler (ADR-0030/0032).
  const allMapEntries = <A, B>(
    items: readonly A[],
    f: (item: A) => B | Promise<B>,
  // eslint-disable-next-line ts/promise-function-async
  ): B[] => allEntries(items.map(item => () => f(item)))

  const raceEntries = <T>(tasks: readonly TaskFunction<T>[]): T => {
    if (tasks.length === 0) {
      throw new RangeError('race: at least one task is required')
    }
    const handles = tasks.map(task => spawnEntry(task))
    let firstError: unknown
    let hasError = false
    try {
      for (const handle of handles) {
        try {
          return joinEntry(handle)
        }
        catch (error) {
          if (isUnsupportedTaskError(error)) {
            throw error
          }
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
    allMap: allMapEntries,
    join: joinEntry,
    race: raceEntries,
    // Virtual time: a seeded sleep elapses instantly, in the order
    // the sequential scheduler reaches it. When wired to a clock
    // (see `createTestHandlers`), it also advances that clock by the
    // slept amount — the same elapsed-time semantics as the `sumu
    // test` runner — so `Clock.now()` reads measure the sleep.
    sleep: (ms) => {
      assertSleepMs(ms)
      options.onSleep?.(ms)
    },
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
    runAll: () => {
      let firstError: unknown
      let hasError = false
      while (queue.length > 0) {
        const entry = queue[0]
        runEntry(entry)
        if (entry.outcome && !entry.outcome.ok && !hasError) {
          hasError = true
          firstError = entry.outcome.error
        }
      }
      if (hasError) {
        throw firstError
      }
    },
  }
}
