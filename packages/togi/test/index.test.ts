import { describe, expect, it } from 'vitest'

import { name } from '../src'

describe('togi', () => {
  it('exports its package name', () => {
    expect(name).toBe('@togi-lang/togi')
  })
})
