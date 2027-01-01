# herdr-rs

Connect a Rust application to a running [herdr-core](https://github.com/herdrdev/herdr-core).
This workspace is maintained independently by aimpact-inc. See [NOTICE](NOTICE)
for the source grant and [LICENSE](LICENSE) for Apache-2.0.

| Package | Owns |
| --- | --- |
| herdr-client | Local transport, hello, events, instance checks, typed viewer streams, credit and detach |
| nsh-herdr-terminal | NSH 0.12 Surface, raw byte ingestion, emulator replies and observer grids |

## Host contract

Use a single host Tokio runtime. Call Client::connect_existing on it, with an
explicit socket, expected core ID, address, creation timestamp and the host's
optional minimum version. Discovery through endpoint::discover is opt-in.
It reads HC_SESSION, HC_SOCKET, the hc config and platform paths. It never
installs or starts a service. Resolve test sockets independently of the user's
environment. The protocol baseline is [generation 1, hc 0.1.23](https://github.com/herdrdev/herdr-core/blob/v0.1.23/schema/README.md).

- Client::observe requires resize notifications. ObserverStream has no input
  handle. Client::interactive requires AUTOMATIC_INPUT at both negotiation steps.
  Reconnect with fresh authorization and the exact target. A preflight and
  attach result check cannot make address reuse atomic inside the server.
- Mount one Surface per view. Render each Output in order on the UI thread.
  Batch::consume returns credit only after the synchronous consumer returns.
  A per-stream accumulator wakes the writer independently of the bounded input
  queue. Report failed input submissions to the user. Do not retry stale keys.
- Input::Focus and Input::Facts carry viewer changes. Call claim_size only
  after explicit activation. Suppress transient sizes during layout transitions.
  NSH already settles resize for 80 ms. A second timer needs measured evidence.
- InteractiveStream::park consumes the viewer and disables its senders. A
  Hold drains and credits output until dropped or timed out. It retains a live
  viewer and incurs traffic. Open a fresh view before releasing it. A parked
  stream supplies no visible-output or completion evidence.
- Boki owns launch, result acknowledgement and inbox state. Repo Harness owns
  Thread assignment, lifecycle and authorization. Products own their endpoint
  policy, version floors, install environment and reconnect decisions. Remove
  bundle-specific PATH entries when launching external services. Never archive
  a Thread on disconnect. Surface PTY allocation failures in the launcher.

## Copy on selection

Both interactive and read-only terminals copy a nonempty mouse selection
on release, including a double-clicked word. The application needs the NSH clipboard capability. NSH supplies
the same plain text as manual copy, including whitespace and line breaks.
The component does not read the system clipboard. To keep manual copy only,
construct the surface with `Surface::new(observe).copy_on_select(false)`.

## Verification and maintenance

Run `cargo test --locked --workspace` and `cargo clippy --locked --workspace --all-targets -- -D warnings`.
On macOS with hc 0.1.23, run `scripts/live.sh` to create an isolated disposable
Bash session. The test checks identity, credit, resize under backpressure,
parking and release. The script stops its own core on exit. Windows named pipe
and Linux transport need separate live platform acceptance.

Pin both crates to the same full Git revision per consumer. Commit Cargo.lock.
Upgrade Boki and RH separately and revert their individual dependency commits
on regression. Keep shared fixes here. When consumers require different NSH
minor versions, branch the last compatible revision for the older adapter and
backport client fixes while both lines are active. Do not publish to crates.io.
