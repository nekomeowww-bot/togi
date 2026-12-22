import { run } from './out/o1.js'
const n = run(1, { Abort: { abort(m) { throw new Error(m) } } })
console.log(n + 1, typeof n, String(n))
