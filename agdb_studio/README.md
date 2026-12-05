# agdb studio

Web interface for [agdb_server](https://agdb.agnesoft.com/docs/references/server): manage users and databases, run queries, explore the results as a graph and build dashboards. It is built with Vue 3, Vite and TypeScript and the server serves it at `/studio/` when built with the `studio` feature. See the [Studio guide](https://agdb.agnesoft.com/docs/guides/how-to-use-studio) for using it.

## Structure

The app (`app/`) is composed of library packages in `libs/`:

- `config/` - build and test configuration (`tsconfig`, `testing`)
- `core/` - platform packages (`api`, `auth`, `design`, `router`, `utils`) and the `profile` domain package
- `features/` - shared (`common`, `notification`) and domain (`cluster`, `dashboard`, `db`, `query`, `user`) packages

## Recommended IDE Setup

[VSCode](https://code.visualstudio.com/) with the [Vue - Official](https://marketplace.visualstudio.com/items?itemName=Vue.volar) extension. Type checking of `.vue` files is done with `vue-tsc` instead of `tsc`.

## Project Setup

From the repository root:

```sh
pnpm install --frozen-lockfile
```

### Compile and Hot-Reload for Development

```sh
pnpm run dev --filter agdb_studio
```

The app connects to the server at `VITE_API_URL` set in `app/.env` (override it in `app/.env.local`, e.g. `VITE_API_URL=http://localhost:3000` for a server started with `cargo run -p agdb_server`).

### Type-Check, Compile and Minify for Production

```sh
pnpm run build --filter agdb_studio
```

### Run Unit Tests with [Vitest](https://vitest.dev/)

```sh
pnpm run test --filter agdb_studio
```

The `agdb_studio` filter covers the app package only. Use `--filter "./agdb_studio/**"` to run the command for the app and all the `libs` packages (`@agdb-studio/*`), e.g. `pnpm run test --filter "./agdb_studio/**"`.

### Run End-to-End Tests with [Playwright](https://playwright.dev)

```sh
# Installs the browsers and runs the end-to-end tests
pnpm run test:functional --filter agdb_studio
```

From `agdb_studio/app` the tests can be narrowed down:

```sh
# Runs the tests only on Chromium
pnpm run test:functional --project=chromium
# Runs the tests of a specific file
pnpm run test:functional functional/auth.spec.ts
# Runs the tests in debug mode
pnpm run test:functional --debug
```

### Lint with [ESLint](https://eslint.org/)

```sh
pnpm run lint --filter agdb_studio
```

### Lint Architectural Boundaries

Boundary rules are always enforced via `eslint.boundaries.mjs` and define package dependency-layer constraints.

```sh
pnpm --dir agdb_studio run lint:boundaries
```

Use `lint:boundaries` from `agdb_studio/` (as above) to check app + libs together.
Use `pnpm --dir agdb_studio/app run lint` to lint only the app package.

### Architecture Boundary Rules

Boundary rules are defined once in the Studio root at `eslint.boundaries.mjs`.
The app-level boundary file only re-exports this root config.

Allowed import direction:

- platform (`api`, `auth`, `router`, `design`, `utils`) -> none of shared/domain
- shared (`common`, `notification`) -> not domain
- domain (`profile`, `dashboard`, `db`, `query`, `user`, `cluster`) -> not other domains (except `dashboard`, which may use `db` and `query`)

Practical lint commands:

- `pnpm --dir agdb_studio run lint:check` : architecture boundaries only (default CI path)
- `pnpm --dir agdb_studio/app run lint:check:local` : app package ESLint only
- `pnpm --dir agdb_studio run lint:check:full` : app local lint + architecture boundaries

Boundary contracts are also tested in `app/src/boundaries.contract.spec.ts`.
