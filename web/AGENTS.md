# Web development

- Read the task's approved behavior and relevant sections of [DESIGN.md](../DESIGN.md).
  Consult [PRODUCT.md](../PRODUCT.md) when a user or product assumption matters.
- Use only the three [shared profiles](src/shared/ui/appearance.ts): Carnet
  commun, Forge ouverte and Agora. Use the reference's themed typography
  and controls. Render and review each changed screen in all three profiles
  at narrow and wide sizes, including after redirects. A default-only
  screenshot does not establish profile support.
- Follow the [frontend delivery guide](../docs/guides/frontend-delivery.md).
  Keep React, TypeScript, Router and Material UI conventions. Reuse an existing
  component, native semantics or a suitable MUI component before adding a dependency.
- Use the checked-in lockfile, `npm ci --ignore-scripts`, `npm run lint`,
  `npm run typecheck`, and the applicable build and behavior tests. Vite build
  is not a substitute for type checking.
- Validate external values from `unknown`; support cancellation and stale
  responses. Treat Rust as the authority for authentication, authorization and
  sensitive operations. Consult the repository security guide before crossing
  a trust boundary.
- Follow the [Web import boundaries](README.md#import-boundaries). Vite
  rejects violations during module refresh and production builds.
