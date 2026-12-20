import process from 'node:process'

import { defineConfig } from '@vscode/test-cli'

// VSCODE_EXECUTABLE_PATH points at an existing VS Code install (its
// Electron binary) to skip the download, e.g. a distro-packaged VS Code
// whose libraries are already wired up on NixOS.
const executablePath = process.env.VSCODE_EXECUTABLE_PATH

export default defineConfig({
  files: 'dist-e2e/*.test.cjs',
  launchArgs: ['--disable-gpu', '--no-sandbox', '--ozone-platform=headless'],
  mocha: {
    timeout: 60_000,
    ui: 'bdd',
  },
  workspaceFolder: './e2e/fixture',
  ...(executablePath ? { useInstallation: { fromPath: executablePath } } : {}),
})
