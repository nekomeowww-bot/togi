import { U$decode, Sh$decode, Deep$decode, Tree$decode } from './d6.js'
const show = (l, v) => console.log(l, JSON.stringify(v, (k, x) => x === undefined ? '<undef>' : typeof x === 'symbol' ? x.toString() : x instanceof Set ? ['SET', ...x] : x instanceof Map ? ['MAP', ...x] : x))
// holes
const holes = [1, , 3]
show('holes', U$decode({ id: 1, tags: holes, s: [1, , 2], pair: [1, 2] }))
// getter TOCTOU
let n = 0
const tricky = { get id() { n++; return n <= 2 ? 1 : 'evil' }, tags: [], s: [], pair: [1, 2] }
show('getter', U$decode(tricky))
// proto-inherited fields
const inh = Object.create({ id: 1, tags: [], s: [], pair: [1, 2] })
show('inherited', U$decode(inh))
// array as struct? class instance
show('tuple long', U$decode({ id: 1, tags: [], s: [], pair: Object.assign([1, 2], { length: 2 }) }))
show('enum str', Sh$decode('constructor'))
show('enum Empty obj', Sh$decode({ type: 'Empty' }))
show('enum extra', Sh$decode({ type: 'Circle', radius: NaN, __proto__: { x: 1 } }))
show('enum wrap', Sh$decode({ type: 'Wrap', value: 1.5 }))
show('String obj', Sh$decode(new String('Empty')))
show('deep1', Deep$decode({ o: { some: null }, r: { ok: true, value: 1, error: 'x' }, m: JSON.parse('{"__proto__": 1, "a": 2}') }))
show('deep2', Deep$decode({ o: { some: { some: 1 } }, r: { ok: false, error: 'x' }, m: [] }))
show('deep3', Deep$decode({ o: { some: Symbol.for('togi.none:5') }, r: { ok: false, error: 'x' }, m: new Map([['a', 1]]) }))
show('deep4', Deep$decode({ o: { some: 'str' }, r: { ok: false, error: 'x' }, m: {} }))
// deep recursion
let t = { kids: [] }
for (let i = 0; i < 20000; i++) t = { kids: [t] }
try { show('tree', Tree$decode(t).ok) } catch (e) { console.log('tree threw', e.constructor.name, e.message) }
