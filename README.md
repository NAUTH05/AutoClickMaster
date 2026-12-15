# AutoClickMaster

A local Windows 10/11 desktop utility for repeat clicks and mouse and keyboard macros. Built in Rust with Slint and a native Windows input backend. No account or background service is required.

![Macro Studio](docs/screenshots/macro-studio.png)

## Get started

Run **AUTO_CLICK.exe** from the release folder. Keep **input_test_window.exe** beside it to use the included test receiver. Click the target bar to search open windows or pick a window directly. The selector lists recent matches first.

- **Quick Click** starts at the current cursor position. Choose **Pick fixed position** to save a point. Set the mouse button, count, hold and interval. Count controls a burst of clicks. Cycles and the interval between cycles control repetition of the whole burst.
- **Multi point** includes a transactional **Visual Point Editor** directly over the target window. Click to add numbered points, drag markers to reposition, press Delete to remove, Ctrl+Z to undo, Enter to save all changes atomically, or Escape to cancel without modifying the profile. Each row offers inline position replacement, single-point testing, drag reordering, and bulk timing copy.
- **Auto Focus on Start & Smart Focus Recovery** (under Playback & Focus): Foreground profiles automatically activate and verify the selected target window when you click Start, press the playback hotkey, or Resume—no manual Alt-Tab required (background-only playback never steals focus). Independent **On Focus Loss** policies let each profile choose *Stop playback*, *Pause until focused*, or *Auto refocus & continue*, with optional minimized-window restoration, bounded retries, stabilization delay, and user-switch protection.
- **Macro Studio** combines recording and editing. Choose the recording scope and devices under Recording options. Start recording and focus the target. Stop to review the take. Keep it as a new macro, append it, insert it before the selected action, or confirm replacement. Discard also asks for confirmation. Closing normally with a nonempty pending take saves it separately.
- **Library** lets you search, sort, favorite, rename, duplicate, import, export, open or run a profile. A profile remembers its target, execution source, sequences, timing and shortcuts. Select the profile card to edit its name and description.
- **Settings** contains individual shortcut bindings, appearance, tray behavior, rate limits and diagnostics. Click a shortcut and press a combination. Escape cancels capture.

## Edit and run

Use Add action to search by action or category. Select a row for its inspector. Use the checkmarks for additional actions at the same nesting level. Choose consecutive actions to group, then edit the repeat count and interval. The chevron folds a group. Tools offers insertion, duplication through copy and paste, ungrouping, trim, motion removal and delay cleanup. With a row focused, use the arrow keys to reorder, Delete to remove, and Ctrl+C, V, Z or Y to copy, paste, undo or redo. The clipboard is internal to the app.

Durations accept values like `50 ms`, `1.5 s`, `2 min` or `1 h`. Plain numbers mean milliseconds. Window pixels follow the client origin. Normalized coordinates span 0–1 and scale with the client area. Screen pixels stay fixed on the virtual desktop. Foreground playback needs an uncovered, focused target. Switch to it during the countdown. Use harmless actions with the test window first.

| Command | Default |
| --- | --- |
| Start / finish recording | F5 / Shift+F5 |
| Start current source | F6 |
| Pause or resume | F7 |
| Stop | F8 |
| Capture cursor position | F9 |
| Emergency stop | Ctrl+Shift+Esc |

The emergency chord remains available through the input hook even if Windows reserves it for Task Manager. The tray menu shows the active profile and offers Open, Start, Pause or resume, Stop and Exit. Stop releases owned inputs. Test runs a single selected action or group for one outer cycle, including any explicitly configured inner repeats.

**Background input is experimental.** Choose Compatibility and test mouse and keyboard individually. The included receiver verifies actual message counts. For other windows, check for an observable response and report the result. A successful send alone cannot prove an app responded. If an app ignores window messages, choose Foreground explicitly. Roblox support is unverified. There is no security bypass.

## Local data and build

The application stores profiles and preferences under `%LOCALAPPDATA%\AUTO_CLICK`. Export important profiles before moving to another computer. Recording captures the chosen input locally. Use target scope and avoid entering sensitive data while recording.

From a Windows MSVC Rust environment with Visual Studio C++ Build Tools, run `.\scripts\build.ps1` in PowerShell. It runs formatting checks, all-target checks, Clippy, tests and the release build, then packages the executables and documentation in `dist\`. Run the native tests in an interactive Windows session.

See the [development report](docs/IMPLEMENTATION.md), [validation and measurements](docs/VALIDATION.md) and [original audit](docs/AUDIT.md).
