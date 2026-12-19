#!/usr/bin/env node
import path from 'node:path'
import process from 'node:process'

import { spawn } from 'node:child_process'
import { existsSync } from 'node:fs'

const binaryFileName = () =>
  process.platform === 'win32' ? 'sumu.exe' : 'sumu'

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

// Mirrors `resolveSumuBinary` in ../src/index.ts: $SUMU_BIN, then a
// workspace `target/{release,debug}/sumu` walking up from the cwd, then
// bare `sumu` for lookup on PATH.
const resolveSumuBinary = () => {
  const fromEnv = process.env.SUMU_BIN
  if (fromEnv !== undefined && fromEnv !== '') {
    return fromEnv
  }
  for (const dir of ancestorsOf(process.cwd())) {
    const found = workspaceBinaryIn(dir)
    if (found !== undefined) {
      return found
    }
  }
  return 'sumu'
}

const bin = resolveSumuBinary()
const child = spawn(bin, process.argv.slice(2), { stdio: 'inherit' })

child.on('error', (error) => {
  console.error(`sumu: cannot run ${bin}: ${error.message}`)
  console.error('sumu: install sumu, build it in this workspace, or set SUMU_BIN')
  process.exit(127)
})

child.on('exit', (code, signal) => {
  if (signal !== null) {
    process.kill(process.pid, signal)
    return
  }
  process.exit(code ?? 127)
})
