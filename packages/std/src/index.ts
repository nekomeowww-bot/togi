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

/** An invariant failed; `counterexample` is a shortest (fewest steps) trace. */
export interface ModelCheckFailure<State, Action> {
  counterexample: readonly ModelTraceStep<State, Action>[]
  ok: false
  statesExplored: number
  transitionsExplored: number
  truncated: false
  violatedInvariant: NamedInvariant<State>
}

/** The result of exploring a model with {@link exploreModel}. */
export type ModelCheckResult<State, Action>
  = | ModelCheckFailure<State, Action>
    | ModelCheckSuccess

/** Every reachable state satisfied every invariant and exploration finished. */
export interface ModelCheckSuccess {
  ok: true
  statesExplored: number
  transitionsExplored: number
  /**
   * Whether exploration stopped early because discovering another distinct
   * state would have exceeded `maxStates`. A truncated success is not a
   * proof: states beyond the bound were never checked.
   */
  truncated: boolean
}

/**
 * A finite state machine to explore: `actions` lists the actions enabled in
 * a state and the pure `step` function applies one. `initial` is a single
 * state or, when an array, the list of starting states (so a state that is
 * itself an array must be wrapped in a one-element list). `maxStates` bounds
 * exploration (default `10_000`).
 */
export interface ModelSpec<State, Action> {
  actions: (state: State) => readonly Action[]
  initial: readonly State[] | State
  invariants: readonly NamedInvariant<State>[]
  maxStates?: number
  stateKey?: (state: State) => string
  step: (state: State, action: Action) => State
}

/** One step of a counterexample trace. The first step carries no `action`. */
export interface ModelTraceStep<State, Action> {
  action?: Action
  state: State
}

/** One named safety invariant checked on every reachable state. */
export interface NamedInvariant<State> {
  check: (state: State) => boolean
  name: string
}

const canonicalStateKey = (value: unknown): string => {
  const ancestors = new Set<object>()
  const writeObject = (
    current: Record<string, unknown>,
    write: (value: unknown) => string,
  ): string => {
    const keys = Object.keys(current).sort((a, b) => a.localeCompare(b, 'en'))
    const entries: string[] = []
    for (const key of keys) {
      const entry = current[key]
      // JSON drops undefined/function/symbol valued properties.
      if (entry !== undefined && typeof entry !== 'function' && typeof entry !== 'symbol') {
        entries.push(`${JSON.stringify(key)}:${write(entry)}`)
      }
    }
    return `{${entries.join(',')}}`
  }
  const write = (current: unknown): string => {
    if (current === null) {
      return 'null'
    }
    switch (typeof current) {
      case 'bigint': {
        return `bigint:${current.toString()}`
      }
      case 'boolean': {
        return current ? 'true' : 'false'
      }
      case 'function':
      case 'symbol':
      case 'undefined': {
        return 'undefined'
      }
      case 'number': {
        return Number.isFinite(current) ? String(current) : 'null'
      }
      case 'string': {
        return JSON.stringify(current)
      }
      case 'object': {
        if (ancestors.has(current)) {
          throw new TypeError('exploreModel: state is circular; provide a custom stateKey')
        }
        ancestors.add(current)
        try {
          return Array.isArray(current)
            ? `[${current.map(item => write(item)).join(',')}]`
            : writeObject(current as Record<string, unknown>, write)
        }
        finally {
          ancestors.delete(current)
        }
      }
    }
    // Unreachable: the switch covers every typeof result.
    return 'undefined'
  }
  return write(value)
}

interface ExploredNode<State, Action> {
  action: Action | undefined
  hasAction: boolean
  parent: ExploredNode<State, Action> | undefined
  state: State
}

/**
 * Explores a state machine breadth-first (ADR-0029), checking every invariant
 * on every reachable state, including the initial states. States are deduped
 * by `stateKey` (default: canonical JSON serialization with sorted object
 * keys, so states should be plain JSON-like values or supply a custom key;
 * the first state discovered for a key is its representative). Exploration
 * stops at the first violation with a minimal-length counterexample trace —
 * BFS discovers states in order of increasing trace length — or when the
 * state space is exhausted, or when discovering another distinct state would
 * exceed `maxStates` (`10_000` by default), reported as `truncated: true`.
 * `statesExplored` counts distinct states checked (including a violating
 * state); `transitionsExplored` counts `step` applications evaluated.
 */
export const exploreModel = <State, Action>(spec: ModelSpec<State, Action>): ModelCheckResult<State, Action> => {
  const maxStates = spec.maxStates ?? 10_000
  if (!Number.isInteger(maxStates) || maxStates < 1) {
    throw new RangeError(`exploreModel: maxStates must be a positive integer, got ${maxStates}`)
  }
  const keyOf = spec.stateKey ?? canonicalStateKey

  const visited = new Map<string, ExploredNode<State, Action>>()
  const queue: ExploredNode<State, Action>[] = []
  let transitionsExplored = 0

  interface DiscoverOutcome {
    status: 'added' | 'duplicate' | 'truncated' | 'violated'
    violatedInvariant: NamedInvariant<State> | undefined
  }

  // Records a newly reached state after checking the invariants on it.
  // 'truncated' means a new distinct state would exceed maxStates.
  const discover = (
    state: State,
    parent: ExploredNode<State, Action> | undefined,
    action: Action | undefined,
    hasAction: boolean,
  ): DiscoverOutcome => {
    const key = keyOf(state)
    if (visited.has(key)) {
      return { status: 'duplicate', violatedInvariant: undefined }
    }
    if (visited.size >= maxStates) {
      return { status: 'truncated', violatedInvariant: undefined }
    }
    for (const invariant of spec.invariants) {
      if (!invariant.check(state)) {
        return { status: 'violated', violatedInvariant: invariant }
      }
    }
    const node: ExploredNode<State, Action> = { action, hasAction, parent, state }
    visited.set(key, node)
    queue.push(node)
    return { status: 'added', violatedInvariant: undefined }
  }

  const traceOf = (node: ExploredNode<State, Action>): ModelTraceStep<State, Action>[] => {
    const steps: ModelTraceStep<State, Action>[] = []
    let current: ExploredNode<State, Action> | undefined = node
    while (current !== undefined) {
      steps.push(current.hasAction
        ? { action: current.action, state: current.state }
        : { state: current.state })
      current = current.parent
    }
    return steps.reverse()
  }

  const failure = (
    violatedInvariant: NamedInvariant<State>,
    counterexample: readonly ModelTraceStep<State, Action>[],
  ): ModelCheckFailure<State, Action> => ({
    counterexample,
    ok: false,
    statesExplored: visited.size + 1,
    transitionsExplored,
    truncated: false,
    violatedInvariant,
  })

  const success = (truncated: boolean): ModelCheckSuccess => ({
    ok: true,
    statesExplored: visited.size,
    transitionsExplored,
    truncated,
  })

  const expand = (current: ExploredNode<State, Action>): ModelCheckResult<State, Action> | undefined => {
    for (const action of spec.actions(current.state)) {
      transitionsExplored++
      const next = spec.step(current.state, action)
      const outcome = discover(next, current, action, true)
      if (outcome.status === 'truncated') {
        return success(true)
      }
      if (outcome.violatedInvariant !== undefined) {
        return failure(outcome.violatedInvariant, [...traceOf(current), { action, state: next }])
      }
    }
    return undefined
  }

  const initials: readonly State[] = Array.isArray(spec.initial)
    ? (spec.initial as readonly State[])
    : [spec.initial as State]
  for (const initial of initials) {
    const outcome = discover(initial, undefined, undefined, false)
    if (outcome.status === 'truncated') {
      return success(true)
    }
    if (outcome.violatedInvariant !== undefined) {
      return failure(outcome.violatedInvariant, [{ state: initial }])
    }
  }

  // The queue grows as descendants are discovered; iterating it directly
  // visits those states too, in breadth-first order.
  for (const current of queue) {
    const result = expand(current)
    if (result !== undefined) {
      return result
    }
  }
  return success(false)
}

/**
 * Concurrent actors over a shared state: each actor maps a state to the
 * states it may move to in one step (its choices, in order).
 */
export interface InterleavingSpec<State, Actor extends string> {
  actors: Record<Actor, (state: State) => readonly State[]>
  initial: State
  invariants: readonly NamedInvariant<State>[]
  maxStates?: number
  stateKey?: (state: State) => string
}

/** One actor's chosen transition in an interleaving trace. */
export interface InterleavingStep<Actor extends string> {
  actor: Actor
  choiceIndex: number
}

/**
 * Explores every interleaving of the spec's actors by delegating to
 * {@link exploreModel}: at each state, every actor (in `actors` key order)
 * may take any of its choices (in listed order), so the shortest violating
 * trace is ordered deterministically.
 */
export const exploreInterleavings = <State, Actor extends string>(
  spec: InterleavingSpec<State, Actor>,
): ModelCheckResult<State, InterleavingStep<Actor>> => {
  const choicesOf = (actor: Actor, state: State): readonly State[] => spec.actors[actor](state)
  return exploreModel<State, InterleavingStep<Actor>>({
    actions: (state) => {
      const steps: InterleavingStep<Actor>[] = []
      for (const actor of Object.keys(spec.actors) as Actor[]) {
        const choices = choicesOf(actor, state)
        for (let choiceIndex = 0; choiceIndex < choices.length; choiceIndex++) {
          steps.push({ actor, choiceIndex })
        }
      }
      return steps
    },
    initial: spec.initial,
    invariants: spec.invariants,
    maxStates: spec.maxStates,
    stateKey: spec.stateKey,
    step: (state, step) => {
      const choices = choicesOf(step.actor, state)
      if (step.choiceIndex < 0 || step.choiceIndex >= choices.length) {
        throw new Error(
          `exploreInterleavings: actor ${step.actor} has no choice ${step.choiceIndex} in this state`,
        )
      }
      return choices[step.choiceIndex]
    },
  })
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
