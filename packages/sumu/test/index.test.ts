import { describe, expect, it } from 'vitest'

import { name } from '../src'

describe('sumu', () => {
  it('exports its package name', () => {
    expect(name).toBe('@togi-lang/sumu')
  })
})
