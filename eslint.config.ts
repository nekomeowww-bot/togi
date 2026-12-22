import { defineConfig } from '@moeru/eslint-config'

export default defineConfig()
  .append({
    // docs/audit holds historical review repro fixtures kept verbatim:
    // they are evidence for the audit, not project sources to restyle.
    ignores: [
      'pnpm-workspace.yaml',
      '**/Cargo.toml',
      '**/target/**',
      'docs/audit/**',
    ],
  })
