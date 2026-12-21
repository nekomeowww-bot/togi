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
    expect(defaultHandlers.Clock).toBe(clockHandler)
    expect(defaultHandlers.Task).toBe(taskHandler)
    expect(defaultHandlers.Random).toBe(randomHandler)
    expect(defaultHandlers.Net).toBe(netHandler)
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
  it('taskHandler.allMap preserves input order', async () => {
    await expect(taskHandler.allMap([3, 1, 2], async id => id * 10)).resolves.toEqual([
      30,
      10,
      20,
    ])
  })

  it('the seeded scheduler runs allMap in input order', async () => {
    const tasks = createTestTaskHandler()
    const seen: number[] = []
    const results = await tasks.allMap([3, 1, 2], (id) => {
      seen.push(id)
      return id
    })
    expect(results).toEqual([3, 1, 2])
    expect(seen).toEqual([3, 1, 2])
  })

  it('sleep resolves and rejects bad durations on both handlers', async () => {
    await expect(taskHandler.sleep(1)).resolves.toBeUndefined()
    await expect(createTestTaskHandler().sleep(1)).resolves.toBeUndefined()
    await expect(taskHandler.sleep(-1)).rejects.toThrow(RangeError)
    await expect(createTestTaskHandler().sleep(Number.NaN)).rejects.toThrow(RangeError)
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
    expect(test.handlers.Net).toBe(netHandler)
    expect(() => test.handlers.Net.fetch('https://example.invalid/')).toThrow(/refused/)
    const roll = test.handlers.Random.randomInt(0, 100)
    expect(roll).toBeGreaterThanOrEqual(0)
    expect(roll).toBeLessThanOrEqual(100)
    expect(createTestHandlers().handlers.Random.randomInt(0, 100)).toBe(roll)
  })

  it('advances the fake clock on Task.sleep, like the sumu test runner', async () => {
    const test = createTestHandlers({ clockStartMs: 500 })
    const started = test.handlers.Clock.now()
    await test.handlers.Task.sleep(50)
    expect(test.handlers.Clock.now() - started).toBe(50)
    expect(test.clock.now()).toBe(550)
    // The exposed test task handler shares the same wiring.
    await test.tasks.sleep(10)
    expect(test.clock.now()).toBe(560)
    // An invalid sleep is refused without moving time.
    await expect(test.handlers.Task.sleep(-1)).rejects.toThrow(RangeError)
    expect(test.clock.now()).toBe(560)
  })
})
