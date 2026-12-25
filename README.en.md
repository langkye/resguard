<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo-dark.png">
    <img src="docs/assets/logo.png" width="128" height="128" alt="ResGuard logo">
  </picture>
</p>

<h1 align="center">ResGuard</h1>

<p align="center">hold the line</p>

<p align="center">
  <strong><a href="README.md">中文</a> | <a href="README.en.md">English</a></strong>
</p>

<p align="center">
  <a href="https://github.com/langkye/resguard/actions/workflows/ci.yml"><img src="https://github.com/langkye/resguard/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS-informational" alt="Platform: Linux | macOS">
  <img src="https://img.shields.io/badge/rust-stable-orange?logo=rust" alt="Rust: stable">
</p>

**ResGuard** keeps server CPU and memory utilization on a target line. When utilization drops below the target it spawns its own load processes to fill the gap; when utilization rises above the target it reclaims them. It **only manages its own processes** and never touches anything else running on the machine.

> The Chinese README ([README.md](README.md)) is the primary, fully detailed version; this page mirrors its structure.

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/how-it-works-en-dark.png">
    <img src="docs/assets/how-it-works-en-light.png" width="880" alt="How ResGuard works: per-core CPU and a memory water level are topped up to the target line with its own workers and holder when utilization is below target, and reclaimed when it runs over. Only its own processes are ever managed.">
  </picture>
</p>

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/panel-dark.png">
    <img src="docs/assets/panel-light.png" width="880" alt="ResGuard web panel: CPU and memory trends, per-core load, events">
  </picture>
</p>

## Why

Several situations call for a machine that does not look idle:

- cloud / elastic instances getting reclaimed, downgraded, or flagged for being idle
- keeping a machine "hot" to avoid cold-start latency
- running long stability tests at a fixed utilization level

ResGuard is built for these: **low footprint, single binary, no external dependencies, install and forget**.

## Features

- **Lightweight daemon**: one static musl binary, ~3–5 MB steady-state RSS on Linux, < 0.3% CPU while idle-sampling
- **CPU line-holding**: deadband + proportional stepping; workers run on a duty-cycle budget (fine-grained even on low-core machines); gain adapts online, no per-machine tuning
- **Memory line-holding**: a single holder process that only reads its own RSS each second and faults pages back in on demand — near-zero steady-state cost
- **Safety boundary**: spawns/kills only its own processes; the memory holder runs with `oom_score_adj=1000` and yields unconditionally under memory pressure; HTTP binds 127.0.0.1 only; `flock` single-instance guard in the runtime directory
- **Panels**: both the TUI and the web panel are pure clients — toggle them freely, the daemon keeps working
- **Metrics**: `GET /metrics` serves the Prometheus text format (0.0.4, unified `resguard_` prefix, gauges only) covering whole-machine and per-core CPU, memory, self-usage and control state; it exposes exactly the same information as `/api/status`, listens on the address from `http_listen` (loopback by default), and becomes unreachable once HTTP is turned off
- **Runtime info**: `resguard -V` and a web header dialog give a read-only build / host / instance snapshot, ready to paste into an issue
- **Data**: SQLite (WAL), 1-second sampling, 7-day retention by default, automatic downsampling and cleanup
- **Orphan protection**: a crashed parent never leaves runaway busy loops behind
- **No-toolchain web UI**: static HTML + vendored uPlot, no Node required

## Installation

### Option 1: prebuilt binary from Releases (recommended)

Grab a prebuilt binary for your platform from [GitHub Releases](https://github.com/langkye/resguard/releases) (Linux builds are fully static musl binaries with no system-library dependencies; the Windows build is an x86_64 executable):

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard-linux-amd64 -o resguard
chmod +x resguard
sudo mv resguard /usr/local/bin/
```

On ARM64 machines use `resguard-linux-arm64` instead. On Windows (x86_64):

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard-windows-amd64.exe -o resguard.exe
```

### Option 2: cargo install

```bash
cargo install --git https://github.com/langkye/resguard resguard
```

### Option 3: build from source

```bash
git clone https://github.com/langkye/resguard.git
cd resguard
cargo build --release    # binary at target/release/resguard
```

To cross-compile fully static musl binaries for Linux (optional):

```bash
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
cargo install cargo-zigbuild
cargo zigbuild --release --target x86_64-unknown-linux-musl
```

On Windows the same `cargo build --release` works (binary at `target\release\resguard.exe`, with the event message table embedded automatically); from macOS/Linux cross-compile with cargo-xwin. Prerequisites and artifact differences: see [Windows builds in the development guide](docs/DEVELOPMENT.md#windows-产物).

## Quick start

**1. Install as a system service** (recommended on Linux + systemd):

```bash
curl -L https://github.com/langkye/resguard/releases/latest/download/resguard.service -o resguard.service
sudo install -m 644 resguard.service /etc/systemd/system/resguard.service
sudo systemctl daemon-reload
sudo systemctl enable --now resguard
```

The system service runs as root and its socket is root-only: prefix CLI and TUI commands with `sudo`. You can also run the daemon in the foreground without systemd; if a system instance and a user instance coexist, ResGuard detects it and warns.

**2. Open a panel**:

```bash
sudo resguard tui          # terminal panel
sudo resguard http on      # enable the web panel, then open http://127.0.0.1:7788
sudo resguard status       # one-shot query, script-friendly
```

Without systemd, keep the foreground daemon under `nohup` or `tmux`:

```bash
resguard daemon
```

### Editing and saving in the panels

The terminal panel starts in **View** mode, where configuration keys do not change the daemon. Press `e` to enter **Edit** mode. Switches and target steppers first change a draft, and the panel shows the effective value alongside the draft value. Press `w` to save the groups in control, memory, HTTP, and schedule order; the panel stays in Edit mode so you can continue adjusting settings.

In Edit mode, `Esc` or `q` asks for confirmation when unsaved changes remain. `Ctrl-C` always exits immediately. `Tab` still switches between the dashboard and settings views while keeping the draft, and digits `1`–`5` change the time window immediately.

Opening the web Settings dialog starts a draft session. Switches and target steppers only change the draft until you click **Save**; **Discard changes** restores the effective values from when the dialog opened. Closing a dialog with unsaved changes shows **Keep editing**, **Discard and close**, and **Save**. The dialog footer always says that changes are staged until they are saved.

## Commands

`-h` (help), `-v` (version), and `-V` (runtime info) are global flags: they work before or after the subcommand. `resguard help [COMMAND]` is equivalent to `resguard -h`; with a subcommand name it prints that subcommand's help.

```
resguard -v                          # one-line version (--version)
resguard -V                          # full read-only runtime info (--info); works even with the daemon down
resguard daemon [--config PATH]      # the daemon, runs in the foreground
resguard tui                         # terminal panel
resguard status [--json]             # one-shot query, script-friendly
resguard http on|off                 # toggle the HTTP service
resguard schedule on|off             # toggle the run schedule
resguard memory on|off|target PERCENT # toggle memory line-holding or set its target
resguard cleanup [--older-than DAYS] # manual history cleanup
resguard config [--edit]             # show the effective config file; --edit opens it in an editor
resguard help [COMMAND]              # print help (same as -h/--help)
resguard worker --role cpu|mem       # internal: load child process
```

### Runtime info

`resguard -V` (`--info`) prints read-only runtime info: a one-line version first (same as `-v`), then three groups of `key: value` lines with paths printed verbatim for easy copy-paste:

- **Build**: this binary's version, profile (debug / release), target platform
- **Host**: hostname, OS and kernel, architecture, CPU model, logical/physical core counts, physical memory, non-loopback IP addresses
- **Instance (daemon)**: the daemon's version, PID, start time, working directory, runtime directory, socket, effective config file, HTTP panel state, and data directory, plus a ready-to-run `resguard tui` command that connects to the instance

Build and host are collected locally and always print. The instance group states its status honestly: "not running" with the socket paths it tried when the daemon is unreachable, and "daemon too old for the runtime-info endpoint" when an older daemon answers 404. Either way the command still exits 0 — paste the whole output into an issue. A version mismatch between daemon and CLI adds a "you may have upgraded without restarting" note.

The web panel header has a "Runtime info" button next to "Settings": it opens a dialog with the same three groups as a snapshot, fetched once per open, no auto-refresh.

## Configuration

### Lookup order

The daemon uses the first configuration found:

1. a file given by `--config PATH`
2. project-level config: walk from the current directory upward looking for `conf/` (nearest wins)
   - if `conf/resguard.runtime.toml` (the runtime copy) already exists next to it, that copy is used
   - when `conf/resguard.toml` is found, it is first copied to that runtime copy, and the copy is used
3. user-level `~/.config/resguard/config.toml`
4. system-level `/etc/resguard/config.toml`
5. built-in defaults

Notes:

- the repo's `conf/resguard.toml` is a development default (everything off, sampling only) — clone and run; `conf/resguard.example.toml` is the fully commented template to copy for real deployments
- runtime changes under a project-level config (panel / CLI / API) are written to the runtime copy only; the managed `conf/resguard.toml` is never written. The copy is gitignored — delete it to reset
- `--config`, user-level, and system-level files are read and written directly
- `resguard config` prints the effective config file path and its source level (as reported by the running daemon); `resguard config --edit` opens the file the daemon actually reads and writes in your editor and hot-reloads it on save (`$VISUAL`, then `$EDITOR`, then `vi`; needs a terminal)
- the web settings dialog shows the source and path of the effective config (same data as the runtime-info dialog); a project-level runtime copy carries the note "delete the copy and restart to return to the repo defaults"
- a relative `[store] path` is resolved against the directory of the config file that provides it

### Common fields

Defaults for the user-level configuration:

```toml
[control]
enabled = true
target_cpu = 30.0          # whole-machine CPU utilization target (%)
deadband = 5.0             # deadband half-width (%), no action within target ± deadband
max_workers = 0            # 0 = follow visible core count
max_cpu_share = 0.0        # reserved (optional cgroup hard cap), ignored for now
# max_target_cpu = 90.0   # soft cap on the target (%): defaults to max(90, target_cpu) when unwritten; web/CLI/TUI target changes never exceed it — write it explicitly to allow more

[memory]
enabled = true
target_percent = 40.0      # memory usage target (% of total)
deadband_percent = 3.0
safety_floor_percent = 12.0  # release everything the moment MemAvailable drops below this

[store]
path = "~/.local/share/resguard/history.db"
retention_days = 7
auto_cleanup = true

[api]
http_enabled = true
http_listen = "127.0.0.1:7788"
```

### Run schedule

One optional window schedule can use exactly one of `every`, `cron`, or `at`:

```toml
[[schedule]]
enabled = true
every = "2h"
# cron = "0 8 * * 1-5"     # alternatively: weekdays at 08:00
# at = "2030-01-01T08:00"  # alternatively: one absolute local time
duration = "15m"           # defaults to "1h"
```

Inside a window, the manual CPU and memory switches and targets apply. Outside it, workers and the holder stop; sampling, history, events and panels continue. Manual off always wins. Disabling the schedule restores the base configuration. Without a schedule, behavior is unchanged.

- `every`: integer plus `m/h/d/w`, from 1 minute to 31 days, with minute/hour steps capped at one day (use `d`/`w` for longer periods). Minute/hour grids start at local midnight each day; day grids use calendar day numbers (1970-01-01 is zero), and week grids start on Monday. Use cron for a specific start time.
- `duration`: integer plus `s/m/h/d/w`, from 1 second to 7 days; must be less than `every` for fixed-rate schedules.
- Cron follows [croner 5.1](https://docs.rs/croner/5.1.0/croner/): five fields start with minutes, six with seconds; aliases and optional years are supported. All triggers use the daemon's system local timezone.
- Nonexistent DST start times are skipped; repeated every/at wall times use the earlier instant. Avoid DST transition boundaries. Missed windows are not replayed; a restart or wake inside a window resumes it. One-shot plans show expired after their window ends.

Toggle with `resguard schedule on|off`, TUI key `p`, web settings, or `PUT /api/schedule {"enabled":true}`. Changes are written back; `overridden` indicates a failed write that applies only in memory. Omitted patch fields stay unchanged; `null` discards a pending change. Edit trigger parameters in the config file. `resguard status` and the `/api/status` `schedule` section report the window and next start; the section is `null` when unconfigured.

### Hot reload

Saving the config triggers automatic reload; `SIGHUP` also reloads it. Invalid changes keep the old values. Every schedule field reloads without a restart and takes effect on the next tick.

## Platform status

| Platform | Status | Notes |
|---|---|---|
| Linux x86_64 / arm64 (static musl binaries) | ✅ supported | production target |
| macOS (x86_64 / Apple Silicon) | ✅ supported | development and daily use; CPU sampling via Mach, same semantics as Linux |
| Windows | 🚧 step 1 implemented | read-only monitoring (sampling, panels, history) + service mode (`resguard service install\|start\|stop\|uninstall`); line-holding unavailable — a configuration with it enabled is rejected at startup; step 2 pending |

## Documentation

Most documentation is written in Chinese ([docs index](docs/README.md)):

- [Docs index](docs/README.md) — entry point for all documents and diagrams
- [Architecture](docs/architecture.md) — modules, data flow, control loops (diagrams 1–4)
- [Development guide](docs/DEVELOPMENT.md) — toolchain, build & test, running the daemon, API examples
- [Roadmap](docs/roadmap.md) — workflow stages and entry conditions (diagram 5)

## Community

- For security issues follow [SECURITY.md](SECURITY.md) and use GitHub private vulnerability reporting — please do not open public issues
- Contributions: read [CONTRIBUTING.md](CONTRIBUTING.md) first (build, test, and PR workflow; in Chinese)
- Bugs and feature requests: [GitHub Issues](https://github.com/langkye/resguard/issues)

## Roadmap

- disk IO / network traffic dimensions
- `.deb` / `.rpm` packages
- multi-host aggregate panel and alerting
- Windows support (step 1 implemented: read-only monitoring + service mode; line-holding pending in step 2)

## Non-goals

- never limit, suspend, or kill any process other than ResGuard's own
- no remote access or authentication (HTTP binds loopback only)
- no automatic cgroup quota detection inside containers

## Third-party notice

The web panel vendors uPlot 1.6.32 (`web/vendor/`), MIT-licensed; see [web/vendor/LICENSE.uplot](web/vendor/LICENSE.uplot). This project's own license: [LICENSE](LICENSE).

## License

MIT
