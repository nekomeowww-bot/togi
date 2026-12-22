import { run, Res, mk, Shape$area } from './out/o1.js'
const n: number = run(1, { Abort: { abort(m: string): never { throw new Error(m) } } })
console.log(n + 1, typeof n)
declare const r: Res
// precedence: first arm has no brand
const plain: Res = { ok: true, value: 1 }
