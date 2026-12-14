# AUTO_CLICK implementation report

Date: 7 December 2026. This workspace started empty. It now contains a runnable native Windows application, its receiver fixture, source, tests, build scripts, and documentation. The release package is in `dist/`. Automated checks and measurements are recorded separately in [VALIDATION.md](VALIDATION.md); the full Roblox compatibility matrix remains unverified.

## Implemented features

| Area | Implementation |
|---|---|
| Native UI | Seven Slint pages: Dashboard, Macro Recorder, Auto Clicker, Keyboard Macro, Macro Library, Settings, Diagnostics. Dark default, optional light theme, live state and measured statistics. |
| Unified playback | One action model and one worker for click points, manual sequences and recordings. Countdown, speed, finite/continuous repeats, loop delays, nested repeats, stop action, rate limits, cancellation and pause/resume. |
| Mouse | Screen/client/normalized coordinates, single/double/multiple clicks, separate button down/up for holds and drags, movement, vertical/horizontal wheel, point CRUD/reorder/test, action-specific target binding. |
| Keyboard | Key press/release, timed tap/hold, combinations with reverse release order, virtual keys and scan/extended data, waits and repeats. Key capture and an advanced nested-action JSON editor. |
| Recorder | Low-level Windows mouse/keyboard hooks, explicit start, target-only/default or explicitly global scope, independent input filters, optional movement capture, monotonic timing, timeline, playback, copy into custom builder, local persistence. Injected events and control virtual keys are excluded. |
| Target manager | Visible application enumeration with title, executable name, PID, HWND, state and dimensions. Refresh, exact identity matching, PID/process validation, child mapping, move/resize conversion, foreground/minimize/closure checks. Transient handles are not persisted. |
| Input backends | Independent mouse and keyboard choices. SendInput foreground delivery; documented PostMessage background delivery and SendMessageTimeout responsiveness checks. Optional cursor restore checks for genuine user activity. |
| Compatibility | Separate mouse/key probes, automatic receipt counters only for the cooperative receiver, explicit human observation for other apps. Untested, API-delivered/unverified, verified response, failed and unsupported remain distinct. Background playback requires verification; foreground fallback is explicit. |
| Hotkeys | Six configurable per-profile bindings, RegisterHotKey conflict reports, stop/pause directly on the native host thread, independent default emergency-chord hook check. |
| Persistence | Profile create/rename/describe/duplicate/delete/search/sort/import/export, autosave, versioned validated JSON, atomic replace, previous-valid backup, preserved corrupt originals and recovery. |
| Tray | Restore/start/pause/stop/exit, explicit hide, configurable close-to-tray and manually launched hidden startup. Normal close shuts down playback. No autostart job is installed. |
| Diagnostics | Actual process CPU and working set, target/backend state, actual engine input/cycle counts, maximum schedule lateness, errors and per-window compatibility. Native receiver reports actual messages. |

There is no network client, service, DLL injection, process-memory modification, driver, or game-specific bypass. All unsafe Win32 calls are isolated in `src/platform`.

## Architecture decisions

The UI runs on the main thread. A dedicated Windows message thread owns hooks, hotkeys and tray messages. A single cancellation-aware worker owns playback. Bounded native-to-UI notifications and recorder capacity limit accumulation; inactive workers block on condition variables. UI notification processing is batched every 100 ms, resource sampling every second, and changed configuration autosaves every three seconds.

The engine uses `Instant` deadlines instead of sleep-after-each-action scheduling. Pause shifts the deadline and releases owned inputs; resume restores the held set. Explicit tap/click/combo holds anchor to the actual completed press so a delayed backend call cannot consume the requested hold. Stop, backend errors, normal shutdown and worker unwind attempt release. This cannot promise cleanup after power loss or forced process termination.

Foreground delivery validates focus immediately before input. Background delivery uses the selected window and mapped child without moving the cursor. Both validate identity and stop on unsuitable target state. Bound targets are cached for a run so a recreated window is not silently adopted. Physical screen/client coordinates under per-monitor-v2 awareness are not scaled twice; normalized points map to the current client extent.

Compatibility is scoped to a live HWND/PID and input type, and resets across application launches. A successful Windows API call is insufficient to enable normal background playback. The test receiver has explicit counters; other applications require observed behavior. Unsupported results never trigger automatic foreground input.

Schema version 1 supplies defaults for later optional fields. Unknown schema versions are rejected and recovered safely, with an explicit migration-required error. A migration of an undefined future format is intentionally not invented.

## Source and delivery inventory

All listed project files were created in this workspace:

| Files | Responsibility |
|---|---|
| `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `build.rs`, `.gitignore`, `LICENSE` | Package, pinned resolution, Windows MSVC toolchain, Slint compilation, release optimization and source license. |
| `ui/app.slint` | Complete native UI and callbacks. |
| `src/main.rs`, `src/lib.rs`, `src/app.rs` | Startup/DPI/error dialog, module exports and UI-to-backend integration. |
| `src/core/mod.rs`, `action.rs`, `engine.rs`, `recorder.rs`, `fake.rs` | Common action/profile schema, validation, state machine, scheduler, recorder and observable test backend. |
| `src/platform/mod.rs`, `target.rs`, `input.rs`, `hooks.rs`, `test_window.rs` | Win32 integration, window/coordinate validation, input backends, hook/hotkey/tray/picker host, resource counters and test receiver. |
| `src/profiles.rs` | JSON import/export, catalog, backup/recovery and atomic writes. |
| `src/bin/input_test_window.rs` | Standalone cooperative receiver executable. |
| `tests/core.rs`, `tests/windows_delivery.rs` | Core regressions and real Windows background delivery test. |
| `examples/benchmark.rs` | Measured engine/receiver workload with CPU, memory, timing and stop latency. |
| `scripts/build.ps1`, `scripts/measure-idle.ps1` | Required check/build/package pipeline and GUI idle measurement. |
| `README.md`, `docs/IMPLEMENTATION.md`, `docs/VALIDATION.md`, `docs/*-benchmark.json` | Usage, design/report, evidence and raw measurements. |
| `dist/AUTO_CLICK.exe`, `dist/input_test_window.exe`, `dist/README.md`, `dist/LICENSE`, `dist/docs/*` | Runnable release and accompanying documentation. |

## Dependencies and release choices

Rust stable/MSVC; Slint and slint-build 1.19.1; windows-rs 0.62.2; Serde and serde_json 1.x; tracing 0.1 and tracing-subscriber 0.3; rfd 0.18. Resolved versions are in Cargo.lock. Slint uses winit, Fluent widgets and its software renderer. No embedded Chromium, WebView, Electron or Python runtime ships with the app.

Release settings use size optimization, thin LTO, one codegen unit and stripped symbols. Panic unwind is retained so worker failure can attempt cleanup. The binary is unsigned and uses the standard Microsoft x64 runtime. Upstream dependency licenses still apply to distribution.

## Limits and remaining validation

The implementation and Windows receiver checks are functional; broad production certification is not established by this session. Roblox foreground/gameplay response and background mouse/keyboard response in focused, unfocused, windowed and fullscreen states remain pending. Desktop control was stopped with Escape before those interactions were tested.

Other pending manual checks include physical recorder capture/replay across real applications, genuine-user pause/cursor-restoration behavior, tray/global-hotkey operation while hidden, multiple physical monitors with mixed DPI, Windows 10, hour-scale endurance and diverse hardware. See the concrete checklist in [VALIDATION.md](VALIDATION.md).

The editor uses move-up/down rather than drag reorder. Nested repeats use JSON for arbitrary group contents. There is a transient coordinate picker, without a persistent point-display overlay or separate window picker. The native minimize button minimizes normally; hide-to-tray is explicit or configured on close. Minimized playback targets are rejected. Double clicks are two down/up sequences; an application requiring a special `WM_*DBLCLK` message may behave differently. Recordings use millisecond timestamps and Windows scheduling cannot guarantee microsecond precision. Active GUI workload CPU and long-run memory stability have not been measured; the active benchmark isolates the native engine and its harness.
