import type { ClockHandler, FakeClock } from './clock'
import type { ConsoleHandler, ConsoleLevel, MemoryConsole, MemoryConsoleEntry } from './console'
import type { TaskFunction, TaskHandle, TaskHandler, TestTaskHandler } from './task'

import { clockHandler, createFakeClock } from './clock'
import { consoleHandler, createMemoryConsole } from './console'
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
  createTestTaskHandler,
  type TaskFunction,
  type TaskHandle,
  taskHandler,
  type TaskHandler,
  type TestTaskHandler,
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

/** Version of the togi standard library. */
export const version = '0.1.0' as const

/** Returns the standard library version. */
export const stdVersion = (): string => version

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
