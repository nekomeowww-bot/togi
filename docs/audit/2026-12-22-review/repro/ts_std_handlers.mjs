import * as std from './index.ts'
const h = std.defaultHandlers
const a = h.Clock.now(); const w = Date.now()
while (Date.now() - w < 300) {}
console.log('defaultHandlers.Clock.now advanced by', h.Clock.now() - a, 'ms after 300ms busy wait')
const w2 = Date.now(); h.Task.sleep(2000); await h.Clock.sleep(2000)
console.log('Task.sleep(2000)+Clock.sleep(2000) took', Date.now() - w2, 'ms wall; clock advanced', h.Clock.now() - a)
// race: timeout pattern
let ran = []
const r = h.Task.race([() => { ran.push('slow'); return 'slow' }, () => { ran.push('fast'); return 'fast' }])
console.log('race ->', r, ran)
// spawn then cancel
const hd = h.Task.spawn(sig => { ran.push('spawned ran before cancel'); return 1 }); hd.cancel(); console.log('after cancel join ->', h.Task.join(hd), 'aborted', hd.signal.aborted)
// randomInt
console.log('randomInt(-MAX,MAX) x3', [1,2,3].map(() => h.Random.randomInt(-Number.MAX_VALUE, Number.MAX_VALUE)))
console.log('randomInt(0.2,0.8)', (() => { try { return h.Random.randomInt(0.2, 0.8) } catch (e) { return e.message } })())
// seed aliasing
const seq = s => { const r = std.createSeededRandom(s); return [r.randomInt(0, 1e6), r.randomInt(0, 1e6)].join(',') }
console.log('seed 0', seq(0), '| 0.5', seq(0.5), '| 2654435769', seq(2654435769), '| -1', seq(-1), '| 4294967295', seq(4294967295), '| 1.9', seq(1.9), '| 1', seq(1))
// test task handler: self-join
const t = std.createTestTaskHandler()
let self
self = t.spawn(() => t.join(self))
try { t.join(self); console.log('self-join returned') } catch (e) { console.log('self-join threw:', e) }
// join cancelled
const c = t.spawn(() => 1); c.cancel(); try { t.join(c) } catch (e) { console.log('join cancelled threw:', e?.name) }
// fake clock sleep with NaN
const fc = std.createFakeClock(); let woke = false; fc.sleep(NaN).then(() => { woke = true }); fc.sleep(Infinity); await null; await null
console.log('sleep(NaN) resolved immediately:', woke, 'pending', fc.pending); fc.advance(1e300); console.log('pending after huge advance', fc.pending)
// trace parse
const tr = std.parseTrace('{"args":[0,2],"effect":"Random","op":"randomInt","result":{"__proto__":{"polluted":1}}}\n')
const rep = std.createReplayingHandlers(tr); const v = rep.handlers.Random.randomInt(0, 2)
console.log('replayed randomInt(0,2) ->', JSON.stringify(v), typeof v, 'polluted?', ({}).polluted)
