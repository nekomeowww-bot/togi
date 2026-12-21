import { defineConfig } from '@moeru/eslint-config'

export default defineConfig()
  .append({
    ignores: [
      'pnpm-workspace.yaml',
      '**/Cargo.toml',
      '**/target/**',
    ],
  })
