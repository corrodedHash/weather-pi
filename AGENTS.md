# AGENTS.md

Guidance for working on this repository.

## Project

`weather-pi` is a Rust application for a Raspberry Pi Zero W with a Waveshare
2.13" e-ink display. It runs one app at a time, selected on the command line:
`greeter` (watches IPs with `ping`, draws a greeting/heart animation) and
`countdown` (draws a countdown or a bitmap once expired).

The desktop simulator runs on x86_64 behind the optional `simulator` feature.
The Raspberry Pi build uses the real EPD backend on `target_arch = "arm"`.

## Commands and toolchain

- `mise run check` — `cargo fmt --check`, clippy with and without
  `--all-features` (both `-D warnings`), `cargo test --all-targets`,
  `mise run lint:ansible`, and `mise run lint:pyinfra`.
- `mise run lint:ansible` — run `ansible-lint` in the `ansible/` directory,
  including the `command-allowlist` rule for `command`/`shell`/`raw` usage.
- `mise run lint:pyinfra` — syntax-check the Python scripts under `pyinfra/`.
- `mise run sim` — run the greeter in the desktop simulator (`--features
  simulator`).
- `mise run build:armv6` — cross-build the release binary for the Pi
  (`arm-unknown-linux-gnueabihf`). `./build.sh` wraps this.
- `mise run deploy` — provision the Pi with Ansible.
- `mise run provision:pyinfra` / `mise run deploy:pyinfra` — trial the same
  provisioning and app deploy via `pyinfra/`, reusing the Ansible inventory.
  The Ansible tasks remain the primary deployment path.

The compiler is pinned in `rust-toolchain.toml`. Updating the pinned date is a
deliberate commit and must be validated with `mise run check`.

Tests and the default `cargo build` do not need SDL2. The simulator feature
does (`embedded-graphics-simulator` links SDL2), so do not make it a default
feature.

## Architecture

- `src/main.rs` — CLI parsing, usage, tracing setup, `load_config` selection
  (simulator defaults on x86_64 + `simulator`, TOML otherwise), target-specific
  display construction, and dispatch to `apps::*::run`.
- `src/apps/mod.rs` — app registry (`Command` parse/name/ALL), `AppConfig`
  (simulator default + semantic validation), and `AppError`.
- `src/apps/<app>.rs` — one app per module. Each app has:
  - a `Deserialize` config struct implementing `AppConfig`;
  - pure state machines / formatting helpers;
  - rendering helpers generic over `DrawTarget<Color = BinaryColor, Error =
    Infallible>` that clear/draw into the target and return `Result`;
  - frame/state presentation helpers generic over `Display` (e.g.
    `countdown::render_frame`, `greeter::render_state`) that are testable with
    `MockDisplay`;
  - a `run` function generic over `Display` and any injected dependencies
    (`Clock`, event receiver), never constructing hardware or reading the wall
    clock directly.
- `src/display/mod.rs` — the hardware boundary. `Display` exposes only
  `set_refresh(RefreshMode)`, `target() -> impl DrawTarget<...>`, and
  `present()`. `src/display/epd.rs` is the real hardware backend;
  `src/display/sim.rs` is the SDL simulator (`x86_64` + `simulator` feature);
  `src/display/test_support.rs` is the in-memory `MockDisplay` for tests
  (`cfg(test)`).
- `src/clock.rs` — `Clock` trait (`now`, `sleep`) and `SystemClock`.
- `src/effects/` — reusable `DrawTarget` adapters (alpha/filter/color-map/
  radial/flip) and `NoopDisplay` for the simulator.
- `src/config.rs` — Pi-only config loading (not compiled into the simulator
  build): loads `<name>.toml` from `/etc/weather-pi`, falling back to the
  deprecated `/etc/skyscreen` with a warning. App name = config file stem.
- `assets/` — `greeter.toml`, `countdown.toml`, BMPs, systemd unit. Ansible
  installs configs to `/etc/weather-pi/`, assets to `/usr/share/weather-pi/`,
  and the binary to `/usr/bin/weather-pi`.
- `pyinfra/` — trial equivalent of the Ansible provisioning and app deploy.
  `inventory.py` reuses `ansible/inventory.yml`; `provision.py` mirrors the
  provisioning roles, `deploy.py` mirrors `weather_pi_app`, and `templates/`
  intentionally matches the Ansible output and managed markers so a trial run
  on an Ansible-provisioned Pi is close to a no-op.

## Rules for changes

### Display and testability

- **Do not modify `src/display/` for app features.** Both EPD and simulator
  backends are hardware/UI glue and cannot be meaningfully unit-tested on CI.
  New apps must use the existing `Display` methods only.
- Keep app rendering functions pure and generic over `DrawTarget`; they must
  not touch `MyDisplay`, files, sockets, or system time. Test them by drawing
  into `MockDisplay` (or a local `DrawTarget`).
- Inject everything external: config as a value, display as `&mut impl Display`,
  time via `Clock`, network events via `mpsc::Receiver`/other trait. A test must
  be able to exercise app logic without GPIO, SPI, SDL, or sleeping.
- `MockDisplay` implements both `DrawTarget` (for direct render tests) and
  `Display` (for runner tests) and records pixels, refresh mode, and presents.
  Extend it for new test assertions rather than adding test hooks to production
  display code.
- Keep the `Display` trait minimal. If a genuinely new capability is required,
  update both backends and `MockDisplay`, and keep the trait object-free/simple.

### Adding or changing an app

1. Add `src/apps/<name>.rs` with config, pure state/render helpers, tests, and
   `run`.
2. Declare it in `src/apps/mod.rs` and add a `Command` variant
   (`parse`, `name`, `ALL`).
3. Add a match arm in `main.rs::run_app`, loading `<name>.toml` via
   `config::load_into`, and wire dependencies.
4. Add `simulator_default()` so desktop development works without `/etc`.
5. If it needs config/assets, add `assets/<name>.toml`, deploy it in both the
   Ansible role and `pyinfra/deploy.py`, and keep `README.md` in sync.
6. Add unit tests for config, state transitions, formatting, and rendering.
   Prefer testing behavior over implementation details.

Do not leave uncompiled/dead modules in `src/`; wire them in or delete them.

### Errors and logging

- Production/app code should return errors (`Result<_, AppError>` or specific
  errors) instead of panicking. Avoid adding `unwrap()`/`expect()` in new
  runtime paths; tests may use them freely.
- Use `tracing::{error,warn,info,debug}` for diagnostics.
- No `unsafe` code anywhere in the crate (`unsafe_code = "forbid"`).

### Lints and formatting

`Cargo.toml` enables strict lints: `clippy::all`, `clippy::cargo`,
`clippy::nursery`, and `clippy::pedantic` are denied; `unsafe_code = "forbid"`,
`unused_features = "deny"`, and `unused_qualifications = "deny"`;
`multiple_crate_versions` is the only allowed clippy lint. Fix warnings rather
than adding `#[allow(...)]`; if an allow is truly necessary, scope it as
narrowly as possible with a comment explaining why. Run `mise run check` before
finishing.

### Config, assets, and deployment

- Config errors or defaults should be handled in `main.rs` / config loading, not
  inside rendering helpers. The canonical config directory is
  `/etc/weather-pi`; keep legacy `/etc/skyscreen` fallback behavior unless a
  deprecation release removes it.
- Keep `assets/*.toml`, the Ansible role, `pyinfra/deploy.py`, and `README.md`
  consistent when adding config keys, binaries, or assets.
- Keep `pyinfra/templates/` in sync with the Ansible templates and generated
  file comments/markers; a pyinfra provisioning trial should not churn files
  that Ansible already manages.
- Ansible tasks must use builtins instead of `command`, `shell` and `raw`.
  `mise run lint:ansible` rejects unapproved uses; add a reviewed exception to
  `ansible/lint_rules/command_allowlist.py` only when no builtin exists. Use
  `argv` rather than `cmd` for remaining commands.
