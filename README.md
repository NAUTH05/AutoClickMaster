# AUTO_CLICK

Native Windows 10/11 x64 mouse and keyboard automation, written in Rust with a Slint software-rendered UI. Input recordings and profiles stay on this computer. No service, administrator requirement, network client, injection, or game-specific bypass is included.

## Run and build

Run `dist/AUTO_CLICK.exe` after building. Keep `input_test_window.exe` beside it to use Diagnostics → Open input test window.

Runtime target: Windows 10/11 x64 with the Microsoft Visual C++ x64 runtime. Only Windows 11 was tested here. The supplied executable is unsigned.

Build requirements: Rust stable **MSVC**, version 1.95 or newer, Visual Studio Build Tools with Desktop development with C++, and the Windows SDK. The repository's `rust-toolchain.toml` selects MSVC. If Cargo is absent from PATH, use `%USERPROFILE%\.cargo\bin\cargo.exe`.

```powershell
cargo fmt --all -- --check
cargo check --all-targets
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets
cargo build --release
# Or validate and package both executables:
.\scripts\build.ps1
```

The UI uses Slint's winit backend, Fluent widgets, and software rendering. There is no embedded browser. Direct dependencies are Slint, windows-rs 0.62, Serde/serde_json, tracing/tracing-subscriber, and rfd for native file dialogs. Cargo.lock fixes resolved versions. Slint's transitive text, font, image and windowing dependencies account for most of the dependency tree. Review Slint's upstream licensing terms before redistributing a product; the project's source license does not replace dependency licenses.

## Usage

1. Select a target window from the top dropdown. Refresh after opening a new application. Persisted identities contain executable name and title; transient HWNDs are never stored.
2. In **Auto Clicker**, choose physical screen pixels, client pixels, or normalized coordinates. Type X/Y, use F9, or use the temporary screen picker. Add a point, select it to edit, duplicate, enable/disable, reorder, or test it. Count 2 produces two clicks; count N produces N. Button hold/release are separate action types. Optionally bind an action to the currently selected target.
3. In **Keyboard Macro**, choose press, release, tap/hold, combination, wait, move, click, scroll, or stop. Key names accept letters, digits, F1–F24, modifiers, arrows, common special keys, and hexadecimal virtual keys. A combination uses `CTRL+E` notation. Timings use milliseconds. **Group in repeat** wraps the selected step; count and interval come from the editor. Advanced action JSON supports editing arbitrary nested groups and scroll deltas.
4. In **Macro Recorder**, choose input types and movement capture. Recording defaults to the selected target only. Global recording requires explicitly selecting its scope. Click Start or press F5. Press F5/F8 to finish. The timeline can play directly or copy into the custom builder. Injected events are excluded; movement is sampled at most every 10 ms when enabled. Recording is bounded to 100,000 events.
5. On **Dashboard**, choose the sequence, independent mouse/keyboard backends, speed, repeat count (0 means continuous), loop delay, and countdown. Choose foreground explicitly when needed. Press F6 and focus the target during the countdown. F7 pauses/resumes; F8 stops.
6. Use **Macro Library** to name, describe, search, sort, duplicate, import, export, or delete profiles. Edits to actions save immediately; other profile edits autosave every three seconds when changed. Imported files are validated and receive a new profile ID.
7. Settings controls theme, close-to-tray, manually launched hidden startup, hotkeys, rate limits, and log level. Click Apply. No Windows autostart or automatic playback is installed. A tray menu provides restore/start/pause/stop/exit. Closing normally stops the worker and exits; close-to-tray is an explicit setting.

## Hotkeys

| Default | Command |
|---|---|
| F5 | Start/stop recording |
| F6 | Start selected sequence |
| F7 | Pause/resume |
| F8 | Stop |
| F9 | Capture cursor coordinates |
| Ctrl+Shift+Escape | Emergency stop |

Six semicolon-separated bindings can be changed in Settings and are saved with the active profile. Windows may reserve Ctrl+Shift+Escape: the UI reports registration conflicts, and the low-level keyboard hook independently checks the emergency chord. The chord can also open Task Manager; physical input is never suppressed. Application control virtual keys are blocked during replay, including inside nested groups. Stop and pause commands reach the engine directly on the Windows message thread, independently of UI redraws.

## Background compatibility

Foreground uses SendInput and requires the selected target to be focused. Background uses documented window messages with client/child coordinate mapping, button-state flags, key scan/extended bits and a bounded responsiveness check. Successful PostMessage delivery **does not prove that a game processed the input**.

Diagnostics has independent mouse and keyboard probes. A mouse probe sends one click at the current editor point; a keyboard probe taps the editor key (default E). Select a harmless point and key first. The bundled receiver reports actual messages and supports an application-specific counter query. For other applications, inspect their response and use Observed response or No response / unsupported. Results are specific to the current window, PID, and input type, and are not persisted as universal application claims.

Normal background playback requires a verified response for every used background input type. Unsupported/failed/unverified backends do not repeatedly run. Foreground fallback always requires an explicit selection. Minimized targets are rejected even for background messages. Games using raw input often do not react to window messages.

See [validation and compatibility results](docs/VALIDATION.md) for what was actually checked. Roblox behavior is specific to its current build, game, and window state. Do not infer gameplay support from a successful API call or from the cooperative receiver.

## Format and storage

Data lives in `%LOCALAPPDATA%\AUTO_CLICK\catalog.json`; `catalog.backup.json` preserves the previous valid catalog. Malformed catalogs are preserved as `catalog.corrupt-<id>.json` before backup/default recovery. Writes use a unique temporary file, flush, and replace with `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`. Future schema versions are rejected with an explicit migration-required error; no speculative migration of unknown formats is attempted. Optional fields added to version 1 have Serde defaults.

A standalone exported profile has `version: 1`, ID/name/description/timestamps, target identity, independent backend choices, points, custom actions, recording, source (0/1/2), playback, and hotkeys. Each step has ID, name, enabled, before/after delays, optional target identity, and a tagged action. For example, an action JSON editor value is:

```json
{
  "type": "repeat",
  "count": 3,
  "interval_ms": 250,
  "actions": [{
    "id": "example-e",
    "name": "Tap E",
    "enabled": true,
    "before_ms": 0,
    "after_ms": 500,
    "target": null,
    "action": {
      "type": "tap",
      "key": {"vk": 69, "scan": 0, "extended": false},
      "hold_ms": 100
    }
  }]
}
```

The parser accepts no executable scripts. Limits include 32 MiB imported JSON, 100,000 total stored steps, eight repeat nesting levels, finite coordinates and playback speed, maximum repeat/click counts, and bounded delays/rates. Logs contain operational errors, not captured key or macro contents.

## Architecture and reliability

`src/core/action.rs` defines the common action model; `engine.rs` owns the state machine and a single worker. The worker uses Instant deadlines and condition-variable waits, checks cancellation/target health at least every 100 ms during waits, enforces a minimum interval and maximum rate, and prevents overlapping jobs. Pause releases owned inputs and the Windows backend restores the held set on resume. Stop, errors, panics, normal close, and shutdown attempt cleanup. Panic unwind is retained for that purpose.

All unsafe Win32 calls live under `src/platform`. It isolates target enumeration/validation, SendInput, PostMessage, low-level hooks, RegisterHotKey, the tray, picker, resource counters and receiver. Targets are checked for valid HWND, expected PID/process, minimize state, bounds and foreground focus as appropriate. Backend changes never happen silently. Window movement and resizing are read when mapping points. Client pixels are physical pixels under per-monitor-v2 DPI awareness, so they are not multiplied by DPI a second time. Normalized coordinates use the current client size.

`core/fake.rs` is an observable backend for tests that generates no real keyboard or mouse input. `tests/windows_delivery.rs` uses a separate cooperative receiver and only background messages. `profiles.rs` validates and atomically persists local configuration. `src/app.rs` connects every UI callback to these components.

See [implementation report](docs/IMPLEMENTATION.md) for the feature inventory, source map, design choices, dependencies, and delivery status.

## Measurements and troubleshooting

Run `cargo run --release --example benchmark` after building both executables to measure native background delivery against the receiver. Run `scripts/measure-idle.ps1` for a process CPU/working-set sample of the actual GUI. The benchmark harness and UI measurements are separate; neither is a guarantee on other machines. Raw measured results are in `docs/*-benchmark.json` and summarized in the validation report.

- **Foreground stops immediately:** select the correct target and focus it during countdown. Losing focus stops playback instead of redirecting input.
- **No background response:** mark unsupported and explicitly select foreground. Delivery can succeed while a game ignores messages.
- **Access denied / SendInput failure:** Windows UIPI may block a lower-integrity process from controlling an elevated application. Run compatible privilege levels; do not bypass Windows restrictions.
- **Relative position is wrong:** select the correct coordinate mode. Internal game layout changes can invalidate client and normalized positions after resize.
- **Hotkey unavailable:** another process or Windows owns it. Choose a different binding and apply settings.
- **Target disappeared:** stop, refresh, and select the new window. Stale handles are not treated as permanent identities.
- **Bad import/configuration:** review the reported validation error; preserve corrupt recovery files if you need to recover content.

## Known limits

The editor supports button/key holds, double/multiple clicks, scroll, and repeats through the common action model. Repeat groups use a JSON editor for nested content; drag reorder is not implemented. There is a coordinate picker overlay but no persistent position-display overlay or separate window picker. Minimize-to-tray means Hide to tray or configured close-to-tray; the native minimize button performs normal minimization. Backend probes do not verify arbitrary game state automatically. Physical recording, Windows scheduling, secure desktops, application focus restrictions, game anti-cheat behavior, and mismatched integrity levels can limit input delivery. The application does not request elevated privileges or bypass these restrictions.

Use automation under your own control and follow the target application's rules. Long-duration endurance, multiple physical monitors with mixed DPI, other hardware configurations, and the full Roblox window-state matrix require the manual checks listed in the validation report.
