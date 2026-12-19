import { afterEach, describe, expect, it, vi } from 'vitest'

import {
  clockHandler,
  consoleHandler,
  createFakeClock,
  createMemoryConsole,
  createTestHandlers,
  createTestTaskHandler,
  defaultHandlers,
  exploreInterleavings,
  exploreModel,
  stdVersion,
  taskHandler,
  version,
} from '../src'

const tick = async (): Promise<void> => {
  await new Promise<void>((resolve) => {
    setTimeout(resolve, 0)
  })
}

describe('@togi-lang/std', () => {
  it('exports its version', () => {
    expect(version).toBe('0.1.0')
    expect(stdVersion()).toBe(version)
  })

  it('binds the default handlers under defaultHandlers', () => {
    expect(defaultHandlers.Console).toBe(consoleHandler)
    expect(defaultHandlers.Clock).toBe(clockHandler)
    expect(defaultHandlers.Task).toBe(taskHandler)
  })
})

describe('consoleHandler', () => {
  afterEach(() => {
    vi.restoreAllMocks()
  })

  it('writes through console.log/warn/error', () => {
    const log = vi.spyOn(console, 'log').mockImplementation(() => undefined)
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined)
    const error = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    consoleHandler.log('a')
    consoleHandler.warn('b')
    consoleHandler.error('c')
    expect(log).toHaveBeenCalledWith('a')
    expect(warn).toHaveBeenCalledWith('b')
    expect(error).toHaveBeenCalledWith('c')
  })
})

describe('createMemoryConsole', () => {
  it('captures entries in write order without touching console', () => {
    const spy = vi.spyOn(console, 'log').mockImplementation(() => undefined)
    const memory = createMemoryConsole()
    memory.log('hello')
    memory.warn('careful')
    memory.error('boom')
    memory.handler.log('again')
    expect(spy).not.toHaveBeenCalled()
    expect(memory.entries).toEqual([
      { level: 'log', message: 'hello' },
      { level: 'warn', message: 'careful' },
      { level: 'error', message: 'boom' },
      { level: 'log', message: 'again' },
    ])
    spy.mockRestore()
  })

  it('clears entries and keeps instances independent', () => {
    const first = createMemoryConsole()
    const second = createMemoryConsole()
    first.log('one')
    second.log('two')
    first.clear()
    expect(first.entries).toEqual([])
    expect(second.entries).toEqual([{ level: 'log', message: 'two' }])
  })
})

describe('clockHandler', () => {
  it('reads the current time', () => {
    const before = Date.now()
    const now = clockHandler.now()
    const after = Date.now()
    expect(now).toBeGreaterThanOrEqual(before)
    expect(now).toBeLessThanOrEqual(after)
  })

  it('sleep resolves after the delay', async () => {
    await expect(clockHandler.sleep(1)).resolves.toBeUndefined()
    await expect(clockHandler.sleep(0)).resolves.toBeUndefined()
  })
})

describe('createFakeClock', () => {
  it('starts at the given time and only moves on advance', () => {
    expect(createFakeClock().now()).toBe(0)
    const clock = createFakeClock(1000)
    expect(clock.now()).toBe(1000)
    clock.advance(50)
    expect(clock.now()).toBe(1050)
    expect(clock.handler.now()).toBe(1050)
  })

  it('rejects invalid start times and advances', () => {
    expect(() => createFakeClock(Number.NaN)).toThrow(RangeError)
    const clock = createFakeClock()
    expect(() => clock.advance(-1)).toThrow(RangeError)
    expect(() => clock.advance(Number.POSITIVE_INFINITY)).toThrow(RangeError)
    expect(clock.now()).toBe(0)
  })

  it('resolves sleepers only once their deadline is reached', async () => {
    const clock = createFakeClock()
    let resolved = false
    void clock.sleep(100).then(() => {
      resolved = true
    })
    await tick()
    expect(resolved).toBe(false)
    expect(clock.pending).toBe(1)
    clock.advance(99)
    await tick()
    expect(resolved).toBe(false)
    clock.advance(1)
    await tick()
    expect(resolved).toBe(true)
    expect(clock.pending).toBe(0)
  })

  it('wakes sleepers in deadline order, not registration order', async () => {
    const clock = createFakeClock()
    const order: string[] = []
    void clock.sleep(30).then(() => {
      order.push('late')
    })
    void clock.sleep(10).then(() => {
      order.push('early')
    })
    void clock.sleep(20).then(() => {
      order.push('middle')
    })
    clock.advance(30)
    await tick()
    expect(order).toEqual(['early', 'middle', 'late'])
  })

  it('resolves non-positive sleeps immediately', async () => {
    const clock = createFakeClock(5)
    await clock.sleep(0)
    await clock.sleep(-10)
    expect(clock.pending).toBe(0)
  })
})

describe('taskHandler', () => {
  it('all preserves order regardless of completion order', async () => {
    const delay = (ms: number, value: string): (() => Promise<string>) =>
      async () => {
        await clockHandler.sleep(ms)
        return value
      }
    await expect(taskHandler.all([delay(10, 'slow'), delay(1, 'fast')])).resolves.toEqual([
      'slow',
      'fast',
    ])
    await expect(taskHandler.all([])).resolves.toEqual([])
  })

  it('race settles with the first task to finish', async () => {
    await expect(
      taskHandler.race([
        async () => {
          await clockHandler.sleep(10)
          return 'slow'
        },
        async () => 'fast',
      ]),
    ).resolves.toBe('fast')
  })

  it('spawn runs the task and join returns its result', async () => {
    const handle = taskHandler.spawn(() => 42)
    await expect(handle.join()).resolves.toBe(42)
    await expect(taskHandler.join(handle)).resolves.toBe(42)
    await expect(handle.promise).resolves.toBe(42)
  })

  it('spawn surfaces synchronous throws as rejections', async () => {
    const handle = taskHandler.spawn(() => {
      throw new Error('boom')
    })
    await expect(handle.join()).rejects.toThrow('boom')
  })

  it('cancel aborts the signal given to the task', async () => {
    let seenSignal: AbortSignal | undefined
    const handle = taskHandler.spawn(async (signal) => {
      seenSignal = signal
      await clockHandler.sleep(20)
      return 'done'
    })
    handle.cancel()
    expect(seenSignal).toBeDefined()
    expect(seenSignal?.aborted).toBe(true)
    await expect(handle.promise).resolves.toBe('done')
  })
})

describe('createTestTaskHandler', () => {
  it('does not run spawned tasks until joined', async () => {
    const tasks = createTestTaskHandler()
    const ran: string[] = []
    const handle = tasks.spawn(() => {
      ran.push('ran')
      return 7
    })
    expect(ran).toEqual([])
    expect(tasks.pending).toBe(1)
    await expect(tasks.join(handle)).resolves.toBe(7)
    expect(ran).toEqual(['ran'])
    expect(tasks.pending).toBe(0)
  })

  it('runAll runs queued tasks in spawn order', async () => {
    const tasks = createTestTaskHandler()
    const order: number[] = []
    tasks.spawn(() => {
      order.push(1)
    })
    tasks.spawn(() => {
      order.push(2)
    })
    tasks.spawn(() => {
      order.push(3)
    })
    await tasks.runAll()
    expect(order).toEqual([1, 2, 3])
    expect(tasks.pending).toBe(0)
  })

  it('runAll runs every task, then throws the first error', async () => {
    const tasks = createTestTaskHandler()
    const order: string[] = []
    tasks.spawn(() => {
      order.push('first')
      throw new Error('first failed')
    })
    tasks.spawn(() => {
      order.push('second')
    })
    await expect(tasks.runAll()).rejects.toThrow('first failed')
    expect(order).toEqual(['first', 'second'])
  })

  it('cancelling a queued task prevents it from running', async () => {
    const tasks = createTestTaskHandler()
    let ran = false
    const handle = tasks.spawn(() => {
      ran = true
      return 1
    })
    handle.cancel()
    expect(handle.signal.aborted).toBe(true)
    await expect(handle.promise).rejects.toThrow()
    await tasks.runAll()
    expect(ran).toBe(false)
    expect(tasks.pending).toBe(0)
  })

  it('cancelAll cancels every queued task', async () => {
    const tasks = createTestTaskHandler()
    const first = tasks.spawn(() => 1)
    const second = tasks.spawn(() => 2)
    tasks.cancelAll()
    await expect(first.promise).rejects.toThrow()
    await expect(second.promise).rejects.toThrow()
    expect(tasks.pending).toBe(0)
  })

  it('all runs tasks in order and collects results', async () => {
    const tasks = createTestTaskHandler()
    const order: string[] = []
    const results = await tasks.all([
      () => {
        order.push('a')
        return 'a'
      },
      () => {
        order.push('b')
        return 'b'
      },
    ])
    expect(results).toEqual(['a', 'b'])
    expect(order).toEqual(['a', 'b'])
    await expect(tasks.all([])).resolves.toEqual([])
  })

  it('all cancels the remaining tasks on the first rejection', async () => {
    const tasks = createTestTaskHandler()
    let ran = false
    await expect(
      tasks.all([
        () => {
          throw new Error('nope')
        },
        () => {
          ran = true
          return 'never'
        },
      ]),
    ).rejects.toThrow('nope')
    expect(ran).toBe(false)
    expect(tasks.pending).toBe(0)
  })

  it('race returns the first success in order', async () => {
    const tasks = createTestTaskHandler()
    const order: string[] = []
    const winner = await tasks.race([
      () => {
        order.push('first')
        throw new Error('first failed')
      },
      () => {
        order.push('second')
        return 'won'
      },
      () => {
        order.push('third')
        return 'lost'
      },
    ])
    expect(winner).toBe('won')
    expect(order).toEqual(['first', 'second'])
    expect(tasks.pending).toBe(0)
  })

  it('race throws the first error when every task fails', async () => {
    const tasks = createTestTaskHandler()
    await expect(
      tasks.race([
        () => {
          throw new Error('first')
        },
        () => {
          throw new Error('second')
        },
      ]),
    ).rejects.toThrow('first')
  })

  it('race requires at least one task', async () => {
    const tasks = createTestTaskHandler()
    await expect(tasks.race([])).rejects.toThrow(RangeError)
  })
})

describe('exploreModel', () => {
  it('reports an initial-state violation with a single-step trace', () => {
    const result = exploreModel<number, string>({
      actions: () => ['inc'],
      initial: 5,
      invariants: [{ check: state => state < 3, name: 'small' }],
      step: state => state + 1,
    })
    expect(result.ok).toBe(false)
    if (!result.ok) {
      expect(result.violatedInvariant.name).toBe('small')
      expect(typeof result.violatedInvariant.check).toBe('function')
      expect(result.counterexample).toEqual([{ state: 5 }])
      expect(result.statesExplored).toBe(1)
      expect(result.transitionsExplored).toBe(0)
      expect(result.truncated).toBe(false)
    }
  })

  it('finds a minimal-length BFS counterexample trace', () => {
    const edges: Record<number, readonly string[]> = {
      0: ['a', 'b'],
      1: ['a'],
      2: ['a'],
      3: ['b'],
    }
    const step = (state: number, action: string): number =>
      state === 0 ? (action === 'a' ? 1 : 3) : state === 3 ? 4 : action === 'a' ? state + 1 : state
    const result = exploreModel<number, string>({
      actions: state => edges[state] ?? [],
      initial: 0,
      invariants: [{ check: state => state < 4, name: 'below-four' }],
      step,
    })
    // The 'a' path reaches 4 in three steps; BFS finds the two-step 'b' path.
    expect(result.ok).toBe(false)
    if (!result.ok) {
      expect(result.violatedInvariant.name).toBe('below-four')
      expect(result.counterexample).toEqual([
        { state: 0 },
        { action: 'b', state: 3 },
        { action: 'b', state: 4 },
      ])
      expect(result.statesExplored).toBe(5)
      expect(result.transitionsExplored).toBe(4)
      expect(result.truncated).toBe(false)
    }
  })

  it('explores every reachable state from every initial state', () => {
    const result = exploreModel<number, string>({
      actions: state => (state < 2 ? ['inc'] : []),
      initial: [0, 0, 2],
      invariants: [{ check: state => state <= 2, name: 'bounded' }],
      step: state => state + 1,
    })
    expect(result).toEqual({
      ok: true,
      statesExplored: 3,
      transitionsExplored: 2,
      truncated: false,
    })
  })

  it('truncates at maxStates instead of exploring forever', () => {
    const result = exploreModel<number, string>({
      actions: () => ['inc'],
      initial: 0,
      invariants: [{ check: () => true, name: 'always' }],
      maxStates: 3,
      step: state => state + 1,
    })
    expect(result).toEqual({
      ok: true,
      statesExplored: 3,
      transitionsExplored: 3,
      truncated: true,
    })
    expect(() =>
      exploreModel<number, string>({
        actions: () => [],
        initial: 0,
        invariants: [],
        maxStates: 0,
        step: state => state,
      }),
    ).toThrow(RangeError)
    expect(() =>
      exploreModel<number, string>({
        actions: () => [],
        initial: 0,
        invariants: [],
        maxStates: 1.5,
        step: state => state,
      }),
    ).toThrow(RangeError)
  })

  it('dedupes states under a custom stateKey, and by sorted keys by default', () => {
    interface Labelled {
      label: string
      value: number
    }
    const spec = {
      actions: (): readonly string[] => ['go'],
      initial: { label: 'start', value: 0 },
      invariants: [{ check: () => true, name: 'always' }],
      step: (state: Labelled): Labelled =>
        state.label === 'start'
          ? { label: 'x', value: 1 }
          : state.label === 'x'
            ? { label: 'y', value: 1 }
            : state,
    }
    expect(exploreModel(spec)).toEqual({
      ok: true,
      statesExplored: 3,
      transitionsExplored: 3,
      truncated: false,
    })
    expect(exploreModel({ ...spec, stateKey: (state: Labelled) => String(state.value) })).toEqual({
      ok: true,
      statesExplored: 2,
      transitionsExplored: 2,
      truncated: false,
    })

    interface Pair {
      a: number
      b: number
    }
    const reordered = exploreModel<Pair, string>({
      actions: () => ['same', 'swap'],
      initial: { a: 1, b: 2 },
      invariants: [],
      // 'swap' rebuilds the state with its keys inserted in the opposite order.
      step: (state, action) => {
        if (action !== 'swap') {
          return state
        }
        const swapped: Partial<Pair> = {}
        swapped.b = state.b
        swapped.a = state.a
        return swapped as Pair
      },
    })
    expect(reordered).toEqual({
      ok: true,
      statesExplored: 1,
      transitionsExplored: 2,
      truncated: false,
    })
  })
})

describe('exploreInterleavings', () => {
  type Stage = 'done' | 'idle' | 'read'
  interface CounterState {
    aStage: Stage
    aValue: number
    bStage: Stage
    bValue: number
    count: number
  }
  const initialCounter: CounterState = {
    aStage: 'idle',
    aValue: 0,
    bStage: 'idle',
    bValue: 0,
    count: 0,
  }
  const noLostUpdate = {
    check: (state: CounterState) =>
      state.aStage !== 'done' || state.bStage !== 'done' || state.count === 2,
    name: 'no-lost-update',
  }

  it('finds the exact minimal lost-update interleaving', () => {
    const result = exploreInterleavings({
      actors: {
        a: (state: CounterState): readonly CounterState[] =>
          state.aStage === 'idle'
            ? [{ ...state, aStage: 'read', aValue: state.count }]
            : state.aStage === 'read'
              ? [{ ...state, aStage: 'done', count: state.aValue + 1 }]
              : [],
        b: (state: CounterState): readonly CounterState[] =>
          state.bStage === 'idle'
            ? [{ ...state, bStage: 'read', bValue: state.count }]
            : state.bStage === 'read'
              ? [{ ...state, bStage: 'done', count: state.bValue + 1 }]
              : [],
      },
      initial: initialCounter,
      invariants: [noLostUpdate],
    })
    expect(result.ok).toBe(false)
    if (!result.ok) {
      expect(result.violatedInvariant.name).toBe('no-lost-update')
      // Both actors read 0 before either writes: one increment is lost.
      expect(result.counterexample).toEqual([
        { state: initialCounter },
        {
          action: { actor: 'a', choiceIndex: 0 },
          state: { aStage: 'read', aValue: 0, bStage: 'idle', bValue: 0, count: 0 },
        },
        {
          action: { actor: 'b', choiceIndex: 0 },
          state: { aStage: 'read', aValue: 0, bStage: 'read', bValue: 0, count: 0 },
        },
        {
          action: { actor: 'a', choiceIndex: 0 },
          state: { aStage: 'done', aValue: 0, bStage: 'read', bValue: 0, count: 1 },
        },
        {
          action: { actor: 'b', choiceIndex: 0 },
          state: { aStage: 'done', aValue: 0, bStage: 'done', bValue: 0, count: 1 },
        },
      ])
      expect(result.truncated).toBe(false)
    }
  })

  it('proves the atomic version explores cleanly', () => {
    const result = exploreInterleavings({
      actors: {
        a: (state: CounterState): readonly CounterState[] =>
          state.aStage === 'idle' ? [{ ...state, aStage: 'done', count: state.count + 1 }] : [],
        b: (state: CounterState): readonly CounterState[] =>
          state.bStage === 'idle' ? [{ ...state, bStage: 'done', count: state.count + 1 }] : [],
      },
      initial: initialCounter,
      invariants: [noLostUpdate],
    })
    expect(result).toEqual({
      ok: true,
      statesExplored: 4,
      transitionsExplored: 4,
      truncated: false,
    })
  })

  it('records which choiceIndex a violating actor step took', () => {
    const result = exploreInterleavings<number, 'a' | 'b'>({
      actors: {
        a: state => (state === 0 ? [1, 2] : state === 1 ? [2] : []),
        b: () => [],
      },
      initial: 0,
      invariants: [{ check: state => state < 2, name: 'below-two' }],
    })
    expect(result.ok).toBe(false)
    if (!result.ok) {
      expect(result.violatedInvariant.name).toBe('below-two')
      expect(result.counterexample).toEqual([
        { state: 0 },
        { action: { actor: 'a', choiceIndex: 1 }, state: 2 },
      ])
      expect(result.statesExplored).toBe(3)
      expect(result.transitionsExplored).toBe(2)
    }
  })
})

describe('createTestHandlers', () => {
  it('wires the hermetic handlers together', async () => {
    const test = createTestHandlers({ clockStartMs: 500 })
    test.handlers.Console.log('captured')
    expect(test.console.entries).toEqual([{ level: 'log', message: 'captured' }])
    expect(test.handlers.Clock.now()).toBe(500)
    let slept = false
    void test.handlers.Clock.sleep(10).then(() => {
      slept = true
    })
    test.clock.advance(10)
    await tick()
    expect(slept).toBe(true)
    await expect(test.handlers.Task.all([() => 1, () => 2])).resolves.toEqual([1, 2])
  })
})
