import type { ClockHandler, FakeClock } from './clock'
import type { ConsoleHandler, ConsoleLevel, MemoryConsole, MemoryConsoleEntry } from './console'
import type { NetHandler } from './net'
import type { RandomHandler, SeededRandom } from './random'
import type { TaskFunction, TaskHandle, TaskHandler, TestTaskHandler } from './task'

import { clockHandler, createFakeClock } from './clock'
import { consoleHandler, createMemoryConsole } from './console'
import { netHandler } from './net'
import { createSeededRandom, randomHandler } from './random'
import { createTestTaskHandler, taskHandler } from './task'

export {
  clockHandler,
  type ClockHandler,
  createFakeClock,
  type FakeClock,
}
export {
  consoleHandler,
  type ConsoleHandler,
  type ConsoleLevel,
  createMemoryConsole,
  type MemoryConsole,
  type MemoryConsoleEntry,
}
export {
  exploreInterleavings,
  exploreModel,
  type InterleavingSpec,
  type InterleavingStep,
  type ModelCheckFailure,
  type ModelCheckResult,
  type ModelCheckSuccess,
  type ModelSpec,
  type ModelTraceStep,
  type NamedInvariant,
} from './model-checker'
export { netHandler, type NetHandler } from './net'
export {
  createTestTaskHandler,
  type TaskFunction,
  type TaskHandle,
  taskHandler,
  type TaskHandler,
  type TestTaskHandler,
}
export {
  createSeededRandom,
  randomHandler,
  type RandomHandler,
  type SeededRandom,
} from './random'

/** Version of the togi standard library. */
export const version = '0.1.0' as const

/** Returns the standard library version. */
export const stdVersion = (): string => version

/** The handler evidence for the five `std` effects, keyed by effect name. */
export interface StdHandlers {
  Clock: ClockHandler
  Console: ConsoleHandler
  Net: NetHandler
  Random: RandomHandler
  Task: TaskHandler
}

/** Handler evidence using the default (non-hermetic) `std` handlers. */
export const defaultHandlers: StdHandlers = {
  Clock: clockHandler,
  Console: consoleHandler,
  Net: netHandler,
  Random: randomHandler,
  Task: taskHandler,
}

/** The hermetic pieces behind {@link TestHandlers}. */
export interface TestHandlers {
  clock: FakeClock
  console: MemoryConsole
  handlers: StdHandlers
  net: NetHandler
  random: SeededRandom
  tasks: TestTaskHandler
}

/**
 * Creates a fully hermetic handler set for tests: captured console output,
 * a fake clock, a seeded random source, a refusing network handler, and a
 * deterministic task runner. `options.clockStartMs` sets the fake clock's
 * start time; `options.randomSeed` seeds the random source (default `0`;
 * a string seed keeps full decimal precision, see `createSeededRandom`).
 * `Task.sleep` advances the fake clock by the slept amount, matching the
 * `sumu test` runner, so elapsed-time assertions behave identically in
 * both harnesses.
 */
export const createTestHandlers = (
  options: { clockStartMs?: number, randomSeed?: number | string } = {},
): TestHandlers => {
  const memoryConsole = createMemoryConsole()
  const clock = createFakeClock(options.clockStartMs ?? 0)
  const random = createSeededRandom(options.randomSeed ?? 0)
  const tasks = createTestTaskHandler({
    onSleep: ms => clock.advance(ms),
  })
  return {
    clock,
    console: memoryConsole,
    handlers: {
      Clock: clock.handler,
      Console: memoryConsole.handler,
      Net: netHandler,
      Random: random.handler,
      Task: tasks.handler,
    },
    net: netHandler,
    random,
    tasks,
  }
}
