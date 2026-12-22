# trace-daemon

HTTP/SSE daemon and project registry for the trace-mcp Rust rewrite (WP-I).

The full MVP contract — implemented endpoints/status shapes, session modes,
registry/lock paths, and the explicit list of post-MVP endpoints — lives in
[`docs/rust-daemon.md`](../../../docs/rust-daemon.md).

```bash
# from rust/
cargo test -p trace-daemon
cargo run -p trace-cli -- serve-http -p 3741
```

Module map:

- `src/daemon.rs` — `Daemon`/`DaemonConfig`, lifecycle, project runtime,
  sessions/clients, rate limiter, bootstrap + graceful shutdown.
- `src/api.rs` — `/health`, `/api/projects*`, `/api/clients*`, `/api/events`.
- `src/mcp.rs` — `/mcp` Streamable-HTTP subset, pure project-resolution chain,
  JSON-RPC error envelopes.
- `src/http.rs` — minimal HTTP/1.1 + chunked SSE transport.
- `src/events.rs` — event bus + 200 ms progress throttle.
- `src/registry.rs` — `registry.json`, dangerous-root guard, root markers.
- `src/locks.rs` — reindex PID locks, DB holder markers, `daemon.pid`.
- `src/time.rs` — ISO-8601 UTC timestamps and UUID v4 ids.
