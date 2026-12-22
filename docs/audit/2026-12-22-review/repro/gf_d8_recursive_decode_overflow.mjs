import { Tree$decode } from './d6.js'
for (const depth of [1000, 2000, 4000, 8000]) {
  const s = '{"kids":['.repeat(depth) + '{"kids":[]}' + ']}'.repeat(depth)
  const raw = JSON.parse(s)
  try { console.log(depth, s.length, Tree$decode(raw).ok) } catch (e) { console.log(depth, s.length, 'threw', e.constructor.name) }
}
