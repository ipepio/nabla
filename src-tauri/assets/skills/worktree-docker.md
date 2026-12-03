---
name: worktree-docker
description: Run an isolated Docker Compose preview stack for this git worktree with non-colliding ports and open it in Nabla's embedded Browser.
---
Set up and launch an **isolated Docker Compose stack** for the current git worktree so it can run side-by-side with the main branch and other worktrees without port or container collisions, and **without modifying any tracked files in git**.

Follow these steps transparently and report the exact project name, mapped ports, and preview URL:

1. **Inspect git worktree & Compose setup**
   - Run `git rev-parse --show-toplevel`, `git branch --show-current`, and `git worktree list --porcelain` to identify the current worktree path, branch slug, and main worktree path.
   - Locate the project's Compose file (`compose.yaml`, `compose.yml`, `docker-compose.yml`, or `docker-compose.yaml`) and inspect its services, `ports`, `container_name`, `env_file`, and `localhost` cross-service URLs (`API_URL`, `VITE_API_URL`, `NEXT_PUBLIC_*`, `APP_URL`, `CORS_ORIGIN`, etc.).
   - If the project has no Docker Compose file, inspect `Dockerfile` / dev scripts and adapt the same isolated-name + offset-port pattern.

2. **Compute deterministic isolated project name & port offset**
   - Derive `COMPOSE_PROJECT_NAME="<repo-slug>-<branch-slug>"` (lowercase `[a-z0-9-]`, max 48 chars).
   - Check if `.env.nabla-worktree` already exists in the current worktree:
     - If it exists, reuse its `COMPOSE_PROJECT_NAME` and `NABLA_PORT_OFFSET` so ports stay stable across restarts.
     - Otherwise, choose a deterministic port offset in multiples of `100` (`100`, `200`, `300`, …) based on the worktree index (or next free slot) and verify with `lsof` / `nc` / `ss` that every mapped host port (`base_port + offset`) is currently free before committing to that offset.
   - Write `.env.nabla-worktree` with `COMPOSE_PROJECT_NAME`, `NABLA_PORT_OFFSET`, and each mapped host port variable.

3. **Keep git 100% clean (never touch `.gitignore`)**
   - Resolve the shared git exclude file via `git rev-parse --git-path info/exclude` and ensure `.env.nabla-worktree` and `docker-compose.nabla.override.yml` are listed there (idempotently, without duplicating lines).
   - Never modify tracked `docker-compose.yml` or `.gitignore` unless the user explicitly asks.

4. **Bootstrap untracked `.env` files**
   - If the main worktree has `.env` or `.env.local` that are missing in this worktree (and ignored by git), copy them into this worktree before starting Compose.

5. **Generate `docker-compose.nabla.override.yml`**
   - For every service in the base Compose file:
     - If the base file sets a static `container_name`, override it with a worktree-unique name (`<project>-<service>`).
     - For services with published `ports`, override `ports: !reset` (or replace the port mapping using Compose override syntax supported by the installed Docker Compose version) so each host port is `base_port + NABLA_PORT_OFFSET` while keeping the container port unchanged.
     - Update any `localhost:<base_port>` environment variables (`APP_URL`, `API_URL`, `VITE_API_URL`, `CORS_ORIGIN`, etc.) to point to the remapped host ports.

6. **Start the isolated stack & open live preview**
   - Run:
     `docker compose --env-file .env.nabla-worktree -p <COMPOSE_PROJECT_NAME> -f <base-compose-file> -f docker-compose.nabla.override.yml up -d --build`
   - Wait until the primary web/HTTP service responds (check `docker compose -p <COMPOSE_PROJECT_NAME> ps` and a quick HTTP probe).
   - Open the live preview URL (`http://localhost:<mapped-web-port>`) directly in Nabla's embedded Browser using `navigate` (or `open_tool` with `browser` if needed).

7. **Report clearly & provide teardown command**
   - Show a compact summary table: worktree branch, `COMPOSE_PROJECT_NAME`, service -> host URL/port mappings, and the exact teardown command:
     `docker compose -p <COMPOSE_PROJECT_NAME> down -v --remove-orphans`
