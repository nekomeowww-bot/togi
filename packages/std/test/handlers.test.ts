import { afterEach, describe, expect, it, vi } from 'vitest'

import {
  clockHandler,
  consoleHandler,
  createFakeClock,
  createMemoryConsole,
  createSeededRandom,
  createTestHandlers,
  createTestTaskHandler,
  defaultHandlers,
  netHandler,
  randomHandler,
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
    expect(defaultHandlers.Random).toBe(randomHandler)
    expect(defaultHandlers.Net).toBe(netHandler)
    // Clock/Task are the linked deterministic pair (Task.sleep
    // advances Clock.now()), not the unlinked singletons.
    expect(defaultHandlers.Clock).not.toBe(clockHandler)
    expect(defaultHandlers.Task).not.toBe(taskHandler)
  })

  it('defaultHandlers: Task.sleep advances Clock.now() by the slept amount', () => {
    const started = defaultHandlers.Clock.now()
    defaultHandlers.Task.sleep(100)
    expect(defaultHandlers.Clock.now() - started).toBe(100)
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
  it('all returns a real array of results in input order', () => {
    const results = taskHandler.all([() => 'slow', () => 'fast'])
    expect(Array.isArray(results)).toBe(true)
    expect(results).not.toBeInstanceOf(Promise)
    expect(results).toEqual(['slow', 'fast'])
    expect(taskHandler.all([])).toEqual([])
  })

  it('race returns the first success in order', () => {
    const winner = taskHandler.race([
      () => {
        throw new Error('first failed')
      },
      () => 'fast',
    ])
    expect(winner).toBe('fast')
    expect(() => taskHandler.race([])).toThrow(RangeError)
  })

  it('spawn runs the task immediately and join returns its result', async () => {
    let ran = false
    const handle = taskHandler.spawn(() => {
      ran = true
      return 42
    })
    expect(ran).toBe(true)
    expect(handle.join()).toBe(42)
    expect(taskHandler.join(handle)).toBe(42)
    await expect(handle.promise).resolves.toBe(42)
  })

  it('spawn captures synchronous throws on the handle', () => {
    const handle = taskHandler.spawn(() => {
      throw new Error('boom')
    })
    expect(() => handle.join()).toThrow('boom')
    expect(() => taskHandler.join(handle)).toThrow('boom')
  })

  it('cancel aborts the signal given to the task', async () => {
    let seenSignal: AbortSignal | undefined
    const handle = taskHandler.spawn((signal) => {
      seenSignal = signal
      return 'done'
    })
    handle.cancel()
    expect(seenSignal).toBeDefined()
    expect(seenSignal?.aborted).toBe(true)
    await expect(handle.promise).resolves.toBe('done')
  })

  it('thenable closures fail loudly instead of leaking a Promise', () => {
    const asyncTask = async (): Promise<string> => 'late'
    expect(() => taskHandler.all([asyncTask])).toThrow(/async closures are not supported/)
    expect(() => taskHandler.race([asyncTask])).toThrow(/async closures are not supported/)
    expect(() => taskHandler.allMap([1], async id => id)).toThrow(
      /async closures are not supported/,
    )
    expect(() => taskHandler.spawn(asyncTask)).toThrow(/async closures are not supported/)
  })

  it('sleep is synchronous and validates its duration', () => {
    expect(taskHandler.sleep(100)).toBeUndefined()
    expect(() => taskHandler.sleep(-1)).toThrow(RangeError)
    expect(() => taskHandler.sleep(Number.NaN)).toThrow(RangeError)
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
    expect(tasks.join(handle)).toBe(7)
    expect(ran).toEqual(['ran'])
    expect(tasks.pending).toBe(0)
    await expect(handle.promise).resolves.toBe(7)
  })

  it('runAll runs queued tasks in spawn order', () => {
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
    tasks.runAll()
    expect(order).toEqual([1, 2, 3])
    expect(tasks.pending).toBe(0)
  })

  it('runAll runs every task, then throws the first error', () => {
    const tasks = createTestTaskHandler()
    const order: string[] = []
    tasks.spawn(() => {
      order.push('first')
      throw new Error('first failed')
    })
    tasks.spawn(() => {
      order.push('second')
    })
    expect(() => tasks.runAll()).toThrow('first failed')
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
    tasks.runAll()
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

  it('all runs tasks in order and collects results', () => {
    const tasks = createTestTaskHandler()
    const order: string[] = []
    const results = tasks.all([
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
    expect(tasks.all([])).toEqual([])
  })

  it('all cancels the remaining tasks on the first failure', () => {
    const tasks = createTestTaskHandler()
    let ran = false
    expect(() =>
      tasks.all([
        () => {
          throw new Error('nope')
        },
        () => {
          ran = true
          return 'never'
        },
      ]),
    ).toThrow('nope')
    expect(ran).toBe(false)
    expect(tasks.pending).toBe(0)
  })

  it('race returns the first success in order', () => {
    const tasks = createTestTaskHandler()
    const order: string[] = []
    const winner = tasks.race([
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

  it('race throws the first error when every task fails', () => {
    const tasks = createTestTaskHandler()
    expect(() =>
      tasks.race([
        () => {
          throw new Error('first')
        },
        () => {
          throw new Error('second')
        },
      ]),
    ).toThrow('first')
  })

  it('race requires at least one task', () => {
    const tasks = createTestTaskHandler()
    expect(() => tasks.race([])).toThrow(RangeError)
  })

  it('thenable closures fail loudly on join', () => {
    const tasks = createTestTaskHandler()
    const handle = tasks.spawn(async () => 'late')
    expect(() => tasks.join(handle)).toThrow(/async closures are not supported/)
    expect(() => tasks.all([async () => 'late'])).toThrow(/async closures are not supported/)
  })
})

describe('randomHandler', () => {
  it('draws integers inside the inclusive range', () => {
    for (let i = 0; i < 50; i++) {
      const value = randomHandler.randomInt(2, 5)
      expect(Number.isInteger(value)).toBe(true)
      expect(value).toBeGreaterThanOrEqual(2)
      expect(value).toBeLessThanOrEqual(5)
    }
    expect(randomHandler.randomInt(7, 7)).toBe(7)
  })

  it('rejects an empty range', () => {
    expect(() => randomHandler.randomInt(6, 5)).toThrow(RangeError)
    expect(() => randomHandler.randomInt(Number.NaN, 5)).toThrow(RangeError)
  })
})

describe('createSeededRandom', () => {
  it('reproduces the same sequence from the same seed', () => {
    const first = createSeededRandom(42)
    const second = createSeededRandom(42)
    const draws = { first: [first.randomInt(0, 100), first.randomInt(0, 100), first.next()], second: [second.randomInt(0, 100), second.randomInt(0, 100), second.next()] }
    expect(draws.second).toEqual(draws.first)
    const other = createSeededRandom(43)
    expect([other.randomInt(0, 100), other.randomInt(0, 100)]).not.toEqual([
      draws.first[0],
      draws.first[1],
    ])
  })

  it('rejects a non-finite seed', () => {
    expect(() => createSeededRandom(Number.POSITIVE_INFINITY)).toThrow(RangeError)
  })

  it('does not alias seeds 0 and 2^32 by 32-bit truncation', () => {
    const sequence = (seed: number | string): number[] => {
      const random = createSeededRandom(seed)
      return [random.randomInt(0, 1_000_000), random.randomInt(0, 1_000_000), random.next()]
    }
    // String seeds hash every digit, so oversized u64 seeds that
    // would collide under `seed >>> 0` now diverge.
    expect(sequence('4294967296')).not.toEqual(sequence('0'))
    expect(sequence(4_294_967_296)).not.toEqual(sequence(0))
    // The same printed decimal seed still replays its sequence.
    expect(sequence('18446744073709551615')).toEqual(sequence('18446744073709551615'))
    expect(sequence('18446744073709551615')).not.toEqual(sequence('18446744073709551614'))
  })
})

describe('netHandler', () => {
  it('refuses by default', () => {
    expect(() => netHandler.fetch('https://example.invalid/')).toThrow(/refused/)
  })
})

describe('task allMap and sleep', () => {
  it('taskHandler.allMap preserves input order and returns a real array', () => {
    const results = taskHandler.allMap([3, 1, 2], id => id * 10)
    expect(Array.isArray(results)).toBe(true)
    expect(results).toEqual([30, 10, 20])
  })

  it('the seeded scheduler runs allMap in input order', () => {
    const tasks = createTestTaskHandler()
    const seen: number[] = []
    const results = tasks.allMap([3, 1, 2], (id) => {
      seen.push(id)
      return id
    })
    expect(results).toEqual([3, 1, 2])
    expect(seen).toEqual([3, 1, 2])
  })

  it('sleep is synchronous on both handlers and rejects bad durations', () => {
    expect(taskHandler.sleep(1)).toBeUndefined()
    expect(createTestTaskHandler().sleep(1)).toBeUndefined()
    expect(() => taskHandler.sleep(-1)).toThrow(RangeError)
    expect(() => createTestTaskHandler().sleep(Number.NaN)).toThrow(RangeError)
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
    expect(test.handlers.Task.all([() => 1, () => 2])).toEqual([1, 2])
    expect(test.handlers.Net).toBe(netHandler)
    expect(() => test.handlers.Net.fetch('https://example.invalid/')).toThrow(/refused/)
    const roll = test.handlers.Random.randomInt(0, 100)
    expect(roll).toBeGreaterThanOrEqual(0)
    expect(roll).toBeLessThanOrEqual(100)
    expect(createTestHandlers().handlers.Random.randomInt(0, 100)).toBe(roll)
  })

  it('advances the fake clock on Task.sleep, like the sumu test runner', () => {
    const test = createTestHandlers({ clockStartMs: 500 })
    const started = test.handlers.Clock.now()
    test.handlers.Task.sleep(50)
    expect(test.handlers.Clock.now() - started).toBe(50)
    expect(test.clock.now()).toBe(550)
    // The exposed test task handler shares the same wiring.
    test.tasks.sleep(10)
    expect(test.clock.now()).toBe(560)
    // An invalid sleep is refused without moving time.
    expect(() => test.handlers.Task.sleep(-1)).toThrow(RangeError)
    expect(test.clock.now()).toBe(560)
  })
})
