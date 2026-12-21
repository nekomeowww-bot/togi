/** The `Random` effect operation (ADR-0016): an integer in a range. */
export interface RandomHandler {
  randomInt: (min: number, max: number) => number
}

/**
 * A hermetic {@link RandomHandler} for tests: a seeded generator whose
 * sequence is reproducible from the seed. It is the handler itself and
 * also exposes {@link SeededRandom.next} for raw draws in `[0, 1)`.
 */
export interface SeededRandom extends RandomHandler {
  readonly handler: RandomHandler
  next: () => number
}

const intRange = (min: number, max: number): { hi: number, lo: number } => {
  const lo = Math.ceil(min)
  const hi = Math.floor(max)
  if (!Number.isFinite(lo) || !Number.isFinite(hi) || hi < lo) {
    throw new RangeError(`randomInt: empty range ${min}..${max}`)
  }
  return { hi, lo }
}

/** The default {@link RandomHandler}, backed by `Math.random`. */
export const randomHandler: RandomHandler = {
  randomInt: (min, max) => {
    const { hi, lo } = intRange(min, max)
    return lo + Math.floor(Math.random() * (hi - lo + 1))
  },
}

/**
 * Creates a seeded {@link SeededRandom} (mulberry32): the same seed
 * reproduces the same sequence on every run. `randomInt(min, max)` is
 * inclusive at both ends; an empty or non-finite range is a
 * `RangeError`.
 */
export const createSeededRandom = (seed: number): SeededRandom => {
  if (!Number.isFinite(seed)) {
    throw new RangeError(`createSeededRandom: seed must be finite, got ${seed}`)
  }
  let state = seed >>> 0
  if (state === 0) {
    state = 0x9E37_79B9
  }
  const next = (): number => {
    state = (state + 0x6D2B_79F5) | 0
    let t = state
    t = Math.imul(t ^ (t >>> 15), t | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4_294_967_296
  }
  const handler: RandomHandler = {
    randomInt: (min, max) => {
      const { hi, lo } = intRange(min, max)
      return lo + Math.floor(next() * (hi - lo + 1))
    },
  }
  return {
    ...handler,
    handler,
    next,
  }
}
