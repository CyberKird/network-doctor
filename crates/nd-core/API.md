# nd-core API

The engine returns numbers, enums and addresses, never text for the user. Types are in `src/types.rs`, methods in `src/engine.rs`.

## Start

```rust
fn main() {
    // First thing: repairs run this same program again, elevated, for one task.
    if let Some(code) = nd_core::elevated_entry() {
        std::process::exit(code);
    }
    let engine = if demo { Engine::demo() } else { Engine::start(StartOptions::default()) };
}
```

- `Engine` is a cheap handle. Clone it into every task.
- `Engine::demo()` answers with believable data and real timing, without touching the network or the disk. Good for UI work and screenshots.
- `StartOptions::data_dir` moves settings, history and logs. Tests always set it.
- `--tray` on the command line means: started with the system, show no window.
- Call `engine.shutdown()` before exit.

## Jobs

Nothing blocks the UI thread. Slow work returns `Job<T, P>`:

```rust
let job = engine.speed_test();
let progress = job.progress();       // async_channel::Receiver<SpeedProgress>
let stop = job.canceller();          // keep it for the Stop button
cx.spawn(async move |this, cx| {
    while let Ok(p) = progress.recv().await { /* draw */ }
    match job.await { Ok(result) => {}, Err(Error::Cancelled) => {}, Err(error) => {} }
});
```

- The progress stream closes when the work ends.
- Dropping a job does not stop it; `cancel()` does. Repairs ignore `cancel` once the system prompt is open.
- `Error` says why. Details for support go to the log (`engine.log_dir()`).

| Call | Result | Progress | Typical time |
|---|---|---|---|
| `router_access` | gateway and password for the main button | | under 50 ms |
| `quick_check` | `QuickCheck` | | under 0.5 s, 2.5 s offline |
| `diagnose` | `Diagnosis` | each reading, DNS, interfaces | 3.5 s |
| `dns_benchmark` | rows, fastest first | each row | 1 s |
| `plan_repair` | `RepairPlan` | each link, in order | 1 to 6 s |
| `speed_test` | `SpeedResult` | about 10 per second | 13 s |
| `wifi(scan)` | `Wifi` | | 50 ms, 4 s with a scan |
| `history(range)` | `History`, a few hundred points | | under 50 ms |
| `adapters` | `Vec<Adapter>` | | under 50 ms |
| `run_tool`, `set_adapter_enabled`, `boost`, `revert_boost` | see types | | the prompt plus 1 to 60 s |
| `outages`, `report(days)`, `export_log`, `import_net_watch` | see types | | under 1 s |
| `check_update`, `download_update` | see types | percent | network |

`settings()`, `update_settings(..)`, `monitor()`, `tools()` and `autostart()` answer at once from memory.

## Events

`engine.events()` opens a stream with everything from now on.

| Event | Meaning |
|---|---|
| `NetworkChanged` | Something changed; run `quick_check` again. The system pushes this, there is no polling. |
| `Monitor(status)` | After every monitor check, and when it starts measuring. |
| `MonitorAlert` | The state changed; show a system notification. |
| `SettingsNotSaved` | The disk refused. Settings hold until the app closes. |

## Rules for the UI

- `Verdict` and `MonitorState` have a `severity()` for the colour. The words belong to the app.
- "Offline" is `online == false`, never "ping did not answer": many networks block ping.
- `Verdict::PingBlocked` is good news without numbers.
- `MonitorState::V4only` is harmless.
- `Tool::cost` other than `None` needs a confirmation. So does switching off an adapter, more so with `only_connection`.
- `RepairPlan::action` is a proposal. Ask, then call the matching method, then run `plan_repair` again.
- `BoostOutcome::refused > 0` is a partial success.
- `AutomaticDns` undoes `PublicDns`.
- `watch_monitor(true)` only while the monitor screen is visible: it probes speed every minute, about 2 MB each.
- With `settings.monitor.enabled`, closing the window should keep the process in the tray.
- `check_update` returning `installable: false` means: open `page`.

## Files

`%APPDATA%\NetworkDoctor` on Windows, `~/Library/Application Support/NetworkDoctor` on macOS, `$XDG_CONFIG_HOME/NetworkDoctor` on Linux. On the first start the engine reads the settings, router password and boost values of the Electron version, and leaves its files alone.
