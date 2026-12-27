# Frontend

React application built with Vite, written in TypeScript, using shadcn/ui for
components. Lives in `frontend/`.

## Stack

- Vite for the dev server and the production build.
- React with TypeScript.
- Tailwind CSS v4 through `@tailwindcss/vite`.
- shadcn/ui components. Generated files live in `frontend/src/components/ui/`,
  the helper `cn` re-export lives in `frontend/src/lib/utils.ts`.

Components are copied into the repository by the shadcn CLI, not installed as a
package. Regenerate or extend them with `bunx shadcn@latest add <component>`
from inside `frontend/`. The registry configuration is `frontend/components.json`.

## Structure

| Path                          | What it is                                    |
| ----------------------------- | --------------------------------------------- |
| `src/App.tsx`                 | The single page. Currently one button.        |
| `src/components/ui/`          | Generated shadcn/ui components.               |
| `src/lib/utils.ts`            | The `cn` class-name helper.                   |
| `src/index.css`               | Tailwind entry point and theme tokens.        |

Path alias `@/*` maps to `src/*`, configured in `tsconfig.app.json` and mirrored
in `tsconfig.json` for tooling.

## Build

```bash
cd frontend
bun install
bun run build
```

Output goes to `frontend/dist`. This folder is embedded into the server binary
at compile time, so build the frontend before the backend and rebuild the
backend after any frontend change.

## Development

`bun run dev` runs the Vite dev server with hot reload. The backend is not
required for UI work. When API calls matter, run the Rust binary as well and
talk to its port; CORS is not configured because in production both come from
the same origin.

## Checks

- `bun run build` runs `tsc -b` first, so type errors fail the build.
- `bun run lint` runs oxlint.