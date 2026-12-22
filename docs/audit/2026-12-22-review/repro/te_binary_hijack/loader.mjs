// resolve extensionless relative TS imports + workspace package names so the repo's TS sources run unbuilt
import { existsSync } from 'node:fs'; import { fileURLToPath, pathToFileURL } from 'node:url'; import path from 'node:path';
const PK = 'packages';
export async function resolve(spec, ctx, next) {
  if (spec === '@togi-lang/togi') return { url: pathToFileURL(PK + '/togi/src/index.ts').href, shortCircuit: true };
  if (spec === '@togi-lang/sumu') return { url: pathToFileURL(PK + '/sumu/src/index.ts').href, shortCircuit: true };
  if (spec.startsWith('.') && ctx.parentURL?.startsWith('file:')) { const p = path.resolve(path.dirname(fileURLToPath(ctx.parentURL)), spec); if (!existsSync(p) && existsSync(p + '.ts')) return { url: pathToFileURL(p + '.ts').href, shortCircuit: true }; }
  return next(spec, ctx);
}
