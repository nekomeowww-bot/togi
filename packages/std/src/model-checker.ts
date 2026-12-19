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
