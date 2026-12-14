# Validation record

Date: 7 December 2026, Asia/Saigon. Host: Windows 11 Pro, build 26200, x64; Intel Core i5-11400H at 2.70 GHz; 12 logical processors. Toolchain: Rust stable 1.100.1, `x86_64-pc-windows-msvc`, Visual Studio 2022 Build Tools. Windows 10 was not tested.

## Build and regression results

The final source passed the full `scripts/build.ps1` pipeline:

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | Passed |
| `cargo check --all-targets` | Passed |
| `cargo clippy --all-targets --all-features -- -D warnings` | Passed, no warnings |
| `cargo test --all-targets` | Passed: 29 core integration tests + 1 native Windows receiver test; 30 total, 0 failed |
| `cargo build --release` | Passed |

Core coverage includes serialization of nested groups, unknown schemas/actions, control-hotkey exclusion, coordinate bounds, negative monitor positions, normalized resize mapping, physical client pixel/DPI handling, validation limits, sequential holds, delayed backend hold duration, playback speed, reverse combo release, finite/nested repeats, disabled actions, stop actions, rate limiting, emergency cancellation, countdown cancellation, pause/resume, stop while paused, overlapping-job rejection, backend failure cleanup, recorder filtering/timing/capacity, import/export and corrupt-config recovery.

The Windows test launches a **separate real receiver process**, sends background left-button down/up, vertical/horizontal wheel and E down/up, and checks actual received counters: four mouse and two key messages. It checks that the physical cursor is unchanged. It then holds W, minimizes the receiver, confirms playback validation rejects that state, and verifies cleanup still releases W. It restores/moves/resizes the receiver, checks normalized and screen/client mapping, rejects a wrong PID, terminates the receiver and rejects its stale target. The test uses only the cooperative fixture and background messages.

The native UI was launched and inspected. Adding/editing a click point updated the list and action JSON, confirming that editor callbacks reach the action model. This is a UI smoke check, not a claim that every physical-input/tray workflow was manually certified. All page callbacks have implemented handlers in `src/app.rs`.

## Measured performance

Final-release raw samples are retained in [idle-benchmark.json](idle-benchmark.json) and [engine-benchmark.json](engine-benchmark.json). CPU percentages divide process CPU time by elapsed wall time and all 12 logical processors; memory values are MiB. Samples vary with window visibility, machine load, power settings and scheduling. Earlier development samples varied, so these are observations rather than guarantees.

| Measurement | Observed result | Scope |
|---|---:|---|
| GUI idle CPU | 0.0694% | Actual release process, 3 s warmup, 15.003 s sample |
| GUI idle working set | 26.08 MiB | End of the same sample |
| GUI idle private memory | 7.65 MiB | End of the same sample |
| Engine harness idle CPU / working set | 0.0000% / 6.92 MiB | 5 s idle sample; CPU timer quantization applies |
| Engine harness active CPU / working set | 0.0651% / 7.04 MiB | 10 s native background workload; **no Slint UI in this process** |
| Actual workload | 99 cycles, 198 engine inputs | About 9.9 clicks/s, down and up counted separately |
| Receiver counters | 198 mouse, 0 keyboard | Actual receipt, matching this workload |
| Maximum schedule lateness | 9.073 ms | Observed maximum in this sample |
| Stop request through cleanup and worker join | 0.470 ms | One programmatic stop; not an end-to-end physical hotkey measurement |
| Engine error | Empty | No error reported by this sample |

These samples meet the initial idle resource targets on this host. The active result measures the engine/harness, so it does not establish active GUI CPU usage. Fifteen seconds is insufficient to establish long-duration memory stability. Startup time, power use and hour-scale endurance were not benchmarked. Lateness is measured against the engine's scheduled deadlines; it is not a guarantee of target/game response latency.

Reproduce with:

```powershell
.\scripts\build.ps1
.\scripts\measure-idle.ps1 -Seconds 15
cargo run --release --example benchmark
```

The engine benchmark opens the cooperative receiver, never a game. Stop latency includes its worker join and cleanup. The harness shuts down and closes its fixture afterward.

## Release artifacts

| Artifact | Size | SHA-256 |
|---|---:|---|
| `dist/AUTO_CLICK.exe` | 12,288,512 bytes (11.72 MiB) | `2e19c8cfed7e83bb044d303424ce900cd582925e74a7867723cc2062118b2c57` |
| `dist/input_test_window.exe` | 135,168 bytes (132 KiB) | `bf0514dfed289a8a7bcb57f0bdea278e502d3c26c5d2ac95a452729855c6ee03` |

The release is unsigned. Keep both executables together; README, source license and this documentation are included in the package. The main executable is also available at `target/release/AUTO_CLICK.exe`.

## Compatibility results

| Target / condition | Mouse | Keyboard | Evidence |
|---|---|---|---|
| Cooperative Windows receiver, background messages | Actual receipt verified | Actual receipt verified | Automated Windows test and native benchmark |
| Cooperative receiver, minimized | Playback rejected; cleanup permitted | Playback rejected; held-key cleanup received | Automated Windows test |
| Cooperative receiver, moved/resized | Coordinate mapping checked | Not applicable | Automated Windows test |
| Cooperative receiver, terminated / wrong PID | Rejected | Rejected | Automated Windows test |
| Roblox, windowed focused/unfocused | Unverified | Unverified | No completed interaction test |
| Roblox, fullscreen focused/unfocused | Unverified | Unverified | No completed interaction test |
| Roblox, minimized | App policy rejects playback | App policy rejects playback | Policy implemented; no Roblox-specific execution test |
| Foreground SendInput response in a game | Unverified | Unverified | Implementation present; manual response checks pending |

Roblox was open during this session, but desktop control was stopped with the physical Escape key before compatibility interactions were completed. No background Roblox success or failure is claimed. The app reports untested/unverified until a probe's response is explicitly verified. API delivery alone never proves gameplay acceptance.

## Pending manual validation

1. In a harmless receiver/application, capture physical down/up, hold, modifier/combo, drag, double-click and both scroll directions. Verify target-only and explicit global scope, saved timeline, replay timing, excluded control keys and excluded generated input.
2. In Roblox, select a harmless menu point/key. Probe mouse and keyboard separately in windowed/fullscreen and focused/unfocused states. Record visible response, delivery status, Roblox build and experience. Mark no-response unsupported; choose foreground explicitly if desired. Avoid spending currency or triggering gameplay purchases as a test.
3. For foreground playback, focus the receiver during countdown; verify mouse/key receipt, then change focus and close the target during a hold. Check stop/error cleanup and that input is not redirected to another application.
4. Verify F5–F9 and emergency stop while the app is minimized/hidden, including a hotkey conflict and a custom binding. Check tray restore/start/pause/stop/exit, normal close and close-to-tray behavior.
5. Verify genuine mouse/key input pauses a running job and prevents cursor restoration from overwriting the user's new cursor position. Confirm focus changes during countdown remain possible.
6. On multiple physical monitors, including a negative desktop origin and mixed scaling, move/resize the target and test screen/client/normalized coordinates, picker cancellation and automatic overlay disappearance.
7. Run ordinary and high-rate workloads for hours; sample working set/private memory and stop responsiveness over time. Include background/foreground, error recovery, profile switching after stop, and shutdown. This session's short benchmarks do not substitute for endurance testing.
8. Validate Windows 10, other CPUs/GPUs, different DPI/display configurations, standard runtime installation and deployment to a clean account.

Known UI/format limits and architectural details are documented in [IMPLEMENTATION.md](IMPLEMENTATION.md) and the [README](../README.md).
