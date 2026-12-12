import { defineConfig } from '@moeru/eslint-config'

export default defineConfig()
  .append({
    ignores: [
      '**/Cargo.toml',
      '**/target/**',
    ],
  })
