<p align="center">
  <img src="branding/logo/reddington.png" alt="Reddington" width="240">
</p>

# Reddington
A high-performance visual orchestration platform for autonomous AI agents, intelligent workflows, persistent memory, continuous learning and multi-agent collaboration.

## Run the local product

Install Rust with rustup, then run from this checkout.

```sh
cargo run --locked
```

Open `http://127.0.0.1:3217`. Edit the sample workflow, save a revision and run it with a JSON object. The editor shows the node outputs, execution events and saved runs. SQLite persists revisions and checkpoints in `.reddington/workflows.sqlite` by default. Set `REDDINGTON_ADDR` to change the loopback address or port and `REDDINGTON_DB` to use a different database file. The local development server assumes a single trusted local operator.

Configure local operator and profile access through the [identity configuration](docs/phase-1/identity.md).

[Scope and contracts](docs/phase-1/core-spec.md) · [License](LICENSE) · [Notices](NOTICE)
