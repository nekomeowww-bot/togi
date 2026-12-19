#!/usr/bin/env node
import path from 'node:path'
import process from 'node:process'

import { spawn } from 'node:child_process'
import { existsSync } from 'node:fs'

const binaryFileName = () =>
  process.platform === 'win32' ? 'togi.exe' : 'togi'

const ancestorsOf = (start) => {
  const dirs = []
  let dir = path.resolve(start)
  for (;;) {
    dirs.push(dir)
    const parent = path.dirname(dir)
    if (parent === dir) {
      return dirs
    }
    dir = parent
  }
}

const workspaceBinaryIn = (dir) => {
  for (const profile of ['release', 'debug']) {
    const candidate = path.join(dir, 'target', profile, binaryFileName())
    if (existsSync(candidate)) {
      return candidate
    }
  }
  return undefined
}

// Mirrors `resolveTogiBinary` in ../src/binary.ts: $TOGI_BIN, then a
// workspace `target/{release,debug}/togi` walking up from the cwd, then
// bare `togi` for lookup on PATH.
const resolveTogiBinary = () => {
  const fromEnv = process.env.TOGI_BIN
  if (fromEnv !== undefined && fromEnv !== '') {
    return fromEnv
  }
  for (const dir of ancestorsOf(process.cwd())) {
    const found = workspaceBinaryIn(dir)
    if (found !== undefined) {
      return found
    }
  }
  return 'togi'
}

const bin = resolveTogiBinary()
const child = spawn(bin, process.argv.slice(2), { stdio: 'inherit' })

child.on('error', (error) => {
  console.error(`togi: cannot run ${bin}: ${error.message}`)
  console.error('togi: install togi, build it in this workspace, or set TOGI_BIN')
  process.exit(127)
})

child.on('exit', (code, signal) => {
  if (signal !== null) {
    process.kill(process.pid, signal)
    return
  }
  process.exit(code ?? 127)
})
