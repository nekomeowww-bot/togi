import { describe, expect, it } from 'vitest'

import { stdVersion, version } from '../src'

describe('@togi-lang/std', () => {
  it('exports its version', () => {
    expect(version).toBe('0.1.0')
    expect(stdVersion()).toBe(version)
  })
})
