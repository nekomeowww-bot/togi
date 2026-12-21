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

/** The `Task` effect operations (ADR-0030): `spawn`/`all`/`allMap`/`race`/`sleep`, plus spawn's `join` handle. */
export interface TaskHandler {
  all: <T>(tasks: readonly TaskFunction<T>[]) => Promise<T[]>
  allMap: <A, B>(items: readonly A[], f: (item: A) => B | Promise<B>) => Promise<B[]>
  join: <T>(handle: TaskHandle<T>) => Promise<T>
  race: <T>(tasks: readonly TaskFunction<T>[]) => Promise<T>
  sleep: (ms: number) => Promise<void>
  spawn: <T>(task: TaskFunction<T>) => TaskHandle<T>
}

const assertSleepMs = (ms: number): void => {
  if (Number.isFinite(ms) && ms >= 0) {
    return
  }
  throw new RangeError(`sleep: ms must be finite and >= 0, got ${ms}`)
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
  // `Promise.all` over the mapped results preserves input order.
  allMap: async (items, f) =>
    Promise.all(items.map(async item => spawnTask(async () => f(item)).promise)),
  join: async handle => handle.promise,
  race: async tasks => Promise.race(tasks.map(async task => spawnTask(task).promise)),
  sleep: async (ms) => {
    assertSleepMs(ms)
    await new Promise<void>((resolve) => {
      const timer = setTimeout(resolve, ms)
      void timer
    })
  },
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
 * `options.onSleep`, when given, is called with each validated sleep
 * duration (used by `createTestHandlers` to advance its fake clock).
 */
export const createTestTaskHandler = (
  options: { onSleep?: (ms: number) => void } = {},
): TestTaskHandler => {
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

  // Sequential in input order, so the results preserve that order
  // under the seeded scheduler (ADR-0030/0032).
  const allMapEntries = async <A, B>(
    items: readonly A[],
    f: (item: A) => B | Promise<B>,
  ): Promise<B[]> => {
    const handles = items.map(item => spawnEntry(async () => f(item)))
    const results: B[] = []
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
    allMap: allMapEntries,
    join: joinEntry,
    race: raceEntries,
    // Virtual time: a seeded sleep elapses instantly, in the order
    // the sequential scheduler reaches it. When wired to a clock
    // (see `createTestHandlers`), it also advances that clock by the
    // slept amount — the same elapsed-time semantics as the `sumu
    // test` runner — so `Clock.now()` reads measure the sleep.
    sleep: async (ms) => {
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
