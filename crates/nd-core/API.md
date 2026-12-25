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
- Dropping a job does not stop it; `cancel()` does, and the job ends with `Error::Cancelled` within a moment. The speed test is the exception, see below. Repairs ignore `cancel` once the system prompt is open.
- `Error` says why. Details for support go to the log (`engine.log_dir()`).

| Call | Result | Progress | Typical time |
|---|---|---|---|
| `router_access` | gateway and password for the main button | | under 50 ms |
| `quick_check` | `QuickCheck` | | under 0.1 s; 1.5 to 3 s where ping is blocked; up to 10 s when nothing answers |
| `diagnose` | `Diagnosis` | each reading, DNS, interfaces | 2 to 3 s; up to 15 s on a line that crawls or is dead |
| `dns_benchmark` | rows, fastest first | each row | under 1 s, up to 30 s on a line that crawls |
| `plan_repair` | `RepairPlan` | each link, in order | under 1 s when all is well, up to 25 s when not |
| `speed_test` | `SpeedResult` | about 10 per second | 13 s, up to a minute on a slow line |
| `wifi(scan)` | `Wifi` | | 50 ms, 4 s with a scan |
| `history(range)` | `History`, a few hundred points | | under 50 ms |
| `adapters` | `Vec<Adapter>` | | under 50 ms |
| `run_tool`, `set_adapter_enabled`, `boost`, `revert_boost` | see types | | the prompt plus 1 to 60 s |
| `outages`, `report(days)`, `export_log`, `import_net_watch` | see types | | under 1 s |
| `check_update`, `download_update` | see types | percent | network |

`settings()`, `update_settings(..)`, `monitor()`, `tools()` and `autostart()` answer at once from memory.

## Speed test

It is made for bad lines: it is right to a few percent from 0.05 Mb/s to 100 Mb/s and beyond, and ends early only when nothing at all arrives for 20 seconds.

- `SpeedProgress::elapsed_ms == 0` means "connecting": no byte has arrived yet. That can take half a minute. Show that instead of 0 Mb/s.
- `total_ms` is an estimate and grows. A fast line takes 6 s per direction, a slow one up to 25 s, until its figure settles. Compute the bar from `elapsed_ms / total_ms` each time and never let it run backwards.
- `mbps` can be far below 1. Show small figures in kb/s, not rounded to 0.
- Stopping keeps what there is. After the first data `cancel()` gives `Ok` with `interrupted: true`, the figure measured so far, and `upload_mbps: None` if the upload had not started. Before that it gives `Err(Cancelled)`.
- A line that dies halfway does the same: `Ok` with `interrupted: true`.
- `Err(Offline)`: neither ping nor a connection gets anywhere. This is "no internet", which is not "very slow".
- `Err(NoAnswer)` or `Err(ConnectionLost)`: the internet works, the test server does not. `Err(TooManyRequests)`: wait a few minutes.
- `upload_mbps: None` with `interrupted: true` can also mean that only the upload failed. The download figure is still good.

## Rights

Everything that measures works without administrator rights, and so do flushing DNS on Windows, starting with the system, and reading adapters and driver settings. `Tool::elevated` marks what asks for permission; `set_adapter_enabled`, `boost` and `revert_boost` always do. Declining gives `Error::Declined` and changes nothing. Windows shows Wi-Fi networks only with location access (`WifiUnavailable::NeedsLocation`).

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
- `watch_monitor(true)` only while the monitor screen is visible: it checks at least once a minute and probes speed each time, about 2 MB.
- With `settings.monitor.enabled`, closing the window should keep the process in the tray.
- `download_update` goes on from where a broken connection left it. Nothing needs to be started again.
- `check_update` returning `installable: false` means: open `page`.

## Files

`%APPDATA%\NetworkDoctor` on Windows, `~/Library/Application Support/NetworkDoctor` on macOS, `$XDG_CONFIG_HOME/NetworkDoctor` on Linux. On the first start the engine reads the settings, router password and boost values of the Electron version, and leaves its files alone.
