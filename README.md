# Scatter

A freeform corkboard workspace: scatter notes, todo lists, and kanban boards on one draggable canvas, with a local AI assistant that can read your cards and help you plan.

- **Notes** support markdown and raw HTML, including interactive checkboxes (both `- [ ]` task-list syntax and `<input type="checkbox">`), with their checked state persisted independently of the source text.
- **Todo lists** and **kanban boards** are structured card types with their own editing UI.
- Everything is **local-first**, saved to IndexedDB in your browser (with a localStorage fallback so an edit right before closing the tab isn't lost). No account needed.
- Optional **account + cloud sync**: log in from Settings > Account to sync workspaces and images across devices, with a 12MB-per-account cap. Sync runs on a small self-hosted Rust server (see "Cloud sync server" below); the app works fully local-only without it.
- The assistant runs a small LLM **entirely in your browser** via [WebLLM](https://webllm.mlc.ai/) (WebGPU), no API key, nothing leaves your machine. Needs a recent Chrome or Edge; the model downloads once (~1-2.4GB depending on which tier you pick) and is cached after that.

## Developing

```bash
npm install
npm run dev      # start the dev server
npm run build    # typecheck + production build
npm run lint     # oxlint
```

## Cloud sync server

Cross-device sync talks to a small Rust server in [`server/`](server/) - accounts, workspace sync, image storage, the per-user storage cap, and the logged-in devices list. It keeps everything in one folder (a SQLite database plus image files), so there's no external database to run.

Which server the app talks to is decided at build time in [`vite.config.ts`](vite.config.ts):

| Where the app runs | API URL |
| --- | --- |
| `npm run dev` / local builds | `http://localhost:9189` |
| Vercel production + preview deployments | `https://scapi.neokit.org` |
| Anywhere, if `VITE_API_URL` is set | that value |

### Running it locally

```bash
cd server
cargo run          # listens on http://0.0.0.0:9189, stores data in ./data
```

Then `npm run dev` in another terminal. Without the server running, the app still works local-only - logging in just shows a "couldn't reach the sync server" error.

### Configuration

All optional, set as environment variables on the server:

| Variable | Default | |
| --- | --- | --- |
| `PORT` | `9189` | |
| `HOST` | `0.0.0.0` | Use `127.0.0.1` if a reverse proxy on the same machine is the only thing that should reach it. |
| `DATA_DIR` | `./data` | Holds `scatter.db` and `images/`. Back this folder up. |
| `QUOTA_MB` | `12` | Per-account storage cap (workspaces + images), enforced by the server. |
| `ALLOW_SIGNUPS` | `true` | Set `false` to close registration once your accounts exist. |
| `CORS_ORIGINS` | any | Comma-separated allowlist, e.g. `https://your-app.vercel.app`. |
| `RUST_LOG` | `info` | Log level. |

### Deploying (scapi.neokit.org)

```bash
cd server
cargo build --release   # binary: target/release/scatter-api
```

Run the binary under systemd (or similar) with `DATA_DIR` set to a persistent path. Put it behind a reverse proxy that terminates HTTPS for `scapi.neokit.org` and forwards to port 9189 - the Vercel site is served over HTTPS, so browsers will block calls to a plain `http://` API. With Caddy, for example:

```
scapi.neokit.org {
    reverse_proxy 127.0.0.1:9189
}
```

`GET /health` returns `ok` for uptime checks.

Deleting your account removes your cloud data but never touches any device's local data - sync is additive, not the source of truth.
