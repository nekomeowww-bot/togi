import type { TraceEntry } from '../src'

import { describe, expect, it } from 'vitest'

import {
  createFakeClock,
  createRecordingClockHandler,
  createRecordingRandomHandler,
  createReplayingHandlers,
  createSeededRandom,
  createTaskHandler,
  createTraceCursor,
  formatTraceEntry,
  parseTrace,

  wrapRecordingHandlers,
  wrapRecordingTaskHandler,
} from '../src'

describe('recording wrappers', () => {
  it('records Random calls with args and the live result, in order', () => {
    const entries: TraceEntry[] = []
    const random = createRecordingRandomHandler(createSeededRandom(42).handler, entry => entries.push(entry))
    const first = random.randomInt(0, 100)
    const second = random.randomInt(5, 9)
    expect(entries).toEqual([
      { args: [0, 100], effect: 'Random', op: 'randomInt', result: first },
      { args: [5, 9], effect: 'Random', op: 'randomInt', result: second },
    ])
    expect(entries.map(formatTraceEntry).join('\n')).toContain('"effect":"Random"')
  })

  it('records Clock.now and Task.sleep against a linked fake clock', async () => {
    const entries: TraceEntry[] = []
    const clock = createFakeClock(1000)
    const recordingClock = createRecordingClockHandler(clock.handler, entry => entries.push(entry))
    const recordingTask = wrapRecordingTaskHandler(
      createTaskHandler({ onSleep: ms => clock.advance(ms) }),
      entry => entries.push(entry),
    )
    expect(recordingClock.now()).toBe(1000)
    recordingTask.sleep(25)
    await recordingClock.sleep(0)
    expect(recordingClock.now()).toBe(1025)
    expect(entries).toEqual([
      { args: [], effect: 'Clock', op: 'now', result: 1000 },
      { args: [25], effect: 'Task', op: 'sleep', result: null },
      { args: [0], effect: 'Clock', op: 'sleep', result: null },
      { args: [], effect: 'Clock', op: 'now', result: 1025 },
    ])
  })

  it('does not record a call whose live handler throws', () => {
    const entries: TraceEntry[] = []
    const random = createRecordingRandomHandler(createSeededRandom(1).handler, entry => entries.push(entry))
    expect(() => random.randomInt(10, 1)).toThrow(RangeError)
    expect(entries).toEqual([])
  })

  it('wrapRecordingHandlers passes Console and compound Task ops through', () => {
    const entries: TraceEntry[] = []
    const clock = createFakeClock(7)
    const handlers = wrapRecordingHandlers(
      {
        Clock: clock.handler,
        Console: { error: () => undefined, log: () => undefined, warn: () => undefined },
        Net: { fetch: () => { throw new Error('refused') } },
        Random: createSeededRandom(3).handler,
        Task: createTaskHandler({ onSleep: ms => clock.advance(ms) }),
      },
      entry => entries.push(entry),
    )
    const results = handlers.Task.allMap([1, 2], value => handlers.Random.randomInt(0, value))
    expect(results).toHaveLength(2)
    // Only the Random calls the closures performed are recorded.
    expect(entries.map(entry => `${entry.effect}.${entry.op}`)).toEqual([
      'Random.randomInt',
      'Random.randomInt',
    ])
    expect(() => handlers.Net.fetch('https://example.invalid/')).toThrow(/refused/)
  })
})

describe('trace format', () => {
  it('round-trips JSONL through formatTraceEntry and parseTrace', () => {
    const entries: TraceEntry[] = [
      { args: [0, 100], effect: 'Random', op: 'randomInt', result: 42 },
      { args: [], effect: 'Clock', op: 'now', result: 1712 },
      { args: [10], effect: 'Task', op: 'sleep', result: null },
    ]
    const text = `${entries.map(formatTraceEntry).join('\n')}\n\n`
    expect(parseTrace(text)).toEqual(entries)
    expect(formatTraceEntry(entries[0])).toBe(
      '{"args":[0,100],"effect":"Random","op":"randomInt","result":42}',
    )
  })

  it('rejects malformed lines by number', () => {
    expect(() => parseTrace('{"effect":"Random"}\n')).toThrow(/line 1/)
    expect(() => parseTrace('not json\n')).toThrow(/line 1/)
  })
})

describe('replaying handlers', () => {
  const recordedRun = (): { entries: TraceEntry[], outputs: number[] } => {
    const entries: TraceEntry[] = []
    const clock = createFakeClock(500)
    const sink = (entry: TraceEntry): void => {
      entries.push(entry)
    }
    const random = createRecordingRandomHandler(createSeededRandom(9).handler, sink)
    const recordingClock = createRecordingClockHandler(clock.handler, sink)
    const task = wrapRecordingTaskHandler(
      createTaskHandler({ onSleep: ms => clock.advance(ms) }),
      sink,
    )
    const program = (): number[] => [
      random.randomInt(0, 100),
      task.sleep(30) === undefined ? recordingClock.now() : -1,
      random.randomInt(0, 100),
    ]
    return { entries, outputs: program() }
  }

  it('reproduces a recorded run from the trace alone', () => {
    const { entries, outputs } = recordedRun()
    const replay = createReplayingHandlers(parseTrace(entries.map(formatTraceEntry).join('\n')))
    const replayed = [
      replay.handlers.Random.randomInt(0, 100),
      replay.handlers.Task.sleep(30) === undefined ? replay.handlers.Clock.now() : -1,
      replay.handlers.Random.randomInt(0, 100),
    ]
    expect(replayed).toEqual(outputs)
    expect(replay.cursor.consumed).toBe(entries.length)
    expect(() => replay.assertExhausted()).not.toThrow()
  })

  it('fails loudly on a divergent call instead of fabricating a value', () => {
    const { entries } = recordedRun()
    const replay = createReplayingHandlers(entries)
    expect(() => replay.handlers.Random.randomInt(0, 999)).toThrow(/replay divergence/)
    expect(() => replay.handlers.Clock.now()).toThrow(/replay divergence/)
  })

  it('fails loudly when the trace runs out or is left over', () => {
    const cursor = createTraceCursor([{ args: [], effect: 'Clock', op: 'now', result: 1 }])
    expect(cursor.take('Clock', 'now', [])).toBe(1)
    expect(() => cursor.take('Random', 'randomInt', [0, 1])).toThrow(/trace exhausted/)
    const leftover = createTraceCursor([{ args: [], effect: 'Clock', op: 'now', result: 1 }])
    expect(() => leftover.assertExhausted()).toThrow(/unconsumed/)
  })

  it('runs Task closures against the cursor so inner calls replay in order', () => {
    const { entries, outputs } = recordedRun()
    const replay = createReplayingHandlers(entries.filter(entry => entry.effect !== 'Task'))
    // Without the recorded Task.sleep the sequence diverges at index 1.
    expect(() => replay.handlers.Task.allMap([0], () => replay.handlers.Random.randomInt(0, 100)))
      .not
      .toThrow()
    expect(outputs).toHaveLength(3)
  })
})
