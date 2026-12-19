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
