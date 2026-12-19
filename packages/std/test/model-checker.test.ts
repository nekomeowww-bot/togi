import { describe, expect, it } from 'vitest'

import { exploreInterleavings, exploreModel } from '../src'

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
