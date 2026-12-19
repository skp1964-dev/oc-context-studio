# Chat composer input fix — final report (2026-12-19)

Host: `snowdream-b650e` · user `sysadmin` · workspace
`/home/sysadmin/tmp/opencode-reinstall/`.

**Status: fixed and confirmed.** At 2026-12-19 20:40 (+08) the user confirmed that
typing in the OpenCode Dev chat composer is registered. The desktop package, PATH CLI,
bundled CLI, staged CLI, and running server are all **0.0.0-dev-1500**.

## Symptom

OpenCode Dev (native Rune desktop, originally 0.0.0-dev-1490) did not accept text in
the chat composer. Global keyboard shortcuts (for example Ctrl+`) and the integrated
terminal worked. After the KWin/IBus fix described below, other text fields in the app
(session search, model chooser) accepted input, but the composer still did not: the
mouse pointer did not change to an I-beam over the composer, clicks did not focus it,
and typing produced no visible text.

## Two independent problems

### 1. KWin's Wayland input method was disabled — fixed, but not sufficient

At diagnosis the KDE Wayland session had IBus selected, but KWin had no Wayland
input-method capability. `~/.config/kwinrc` had, under `[Wayland]`:

```ini
InputMethod[$e]=/usr/share/applications/org.freedesktop.IBus.Panel.Wayland.Gtk3.desktop
```

but no `VirtualKeyboardEnabled`. KWin's managed IBus Wayland panel aborted with
`ERROR: No input_method global`. The app was not hung; the global shortcut proved
keyboard events reached it.

Fix applied:

```ini
[Wayland]
InputMethod[$e]=/usr/share/applications/org.freedesktop.IBus.Panel.Wayland.Gtk3.desktop
VirtualKeyboardEnabled=true
```

Backups: `backup-2026-12-18/config/kwinrc.before-inputmethod` (pre-change) and
`backup-2026-12-18/config/kwinrc.after-debug`.

The user logged out and back in at ~19:53 on 2026-12-19. KWin then started its managed
IBus panel:

- `ibus-ui-gtk3 --enable-wayland-im --exec-daemon --daemon-args --xim --panel disable`
  (PID 1434751)
- `ibus-daemon --xim --panel disable` (child, PID 1434816)
- `ibus engine` → `xkb:us::eng`
- KWin `VirtualKeyboard` properties `available=true`, `enabled=true`, `active=true`,
  `activeClientSupportsTextInput=true`

Other text fields in the app then accepted text. The composer still failed, which
proved the input method was necessary but not sufficient.

Note: an unprivileged `wayland-info | grep input_method` check still shows no global;
that is expected because KWin exposes the privileged input-method protocol to its
managed panel. The positive checks are the KWin `VirtualKeyboard` properties, the
running panel, and text input working in other fields.

### 2. dev-1490 composer editor regression — the actual composer blocker

The composer *toolbar* rendered, but the editor below it was collapsed. The user's
20:17 screenshot shows the toolbar row (`Build`, model picker, send) at the top of the
card with blank space below; there was no placeholder or caret, the cursor stayed an
arrow, and clicks did nothing. The model picker and other fields still worked.

This matches upstream [Issue #72733](https://github.com/anomalyco/opencode/issues/72733)
and [PR #72738](https://github.com/anomalyco/opencode/pull/72738). In dev-1490 the
composer editor's `flex-basis` became `0` (`.grow(if held { 1.0 } else { 0.0 })`), so
the editor and its scroll/clip area collapsed to zero height after a Rune layout change.
The fix applies `.grow(1.0)` only when height is held, leaving `flex-basis: auto`
otherwise. It merged on 2026-12-18 and was published in **0.0.0-dev-1491**.

Other possible causes were ruled out:

- The `Unrecognized input` session was idle server-side: no inbox row, no job, empty
  `permission`; the basalt/qwen4 provider was up.
- A brand-new session's composer also failed.
- The server and app DBs were healthy; other app text fields and the composer toolbar
  accepted clicks.
- The KWin/IBus fix above was already active.

## Fix — upgrade to 0.0.0-dev-1500

The user approved staying on the dev channel. The latest dev build at the time was
**0.0.0-dev-1500** (fix included since dev-1491). Stable 2.6.4 was also available but
not chosen.

1. Stopped the running dev-1490 KDE app unit
   `app-ai.opencode.desktop.dev@2bb1241d2a7645bebf73375d3dc99b43.service`; the app and
   its local server stopped and port 49374 was freed.
2. Backed up the data and old binaries into
   `backup-2026-12-19-upgrade/` (contents below).
3. Fetched the official dev update feed
   (`https://opencode.ai/update/api/dev/desktop/opencode/`) and installed its Linux
   x64 `.deb` target:
   `https://opencode.ai/files/bin/0.0.0-dev-1500/opencode-desktop-linux-amd64.deb`,
   SHA-256 `b521272882d74d5443c385e7e94ff8a360a888b702f4e5bd4a6adf0156254e24`
   (202,644,624 bytes). Package: `opencode-dev 0.0.0~dev.1500`.
4. Verified the bundled CLI version file is `0.0.0-dev-1500`.
5. Replaced the PATH CLI with the package's bundled CLI:
   `install -m 0755 /usr/share/opencode-dev/opencode-cli ~/.opencode/bin/opencode`.
   Both now hash to
   `52e4b1534f4e79b81b4c6c1c8450eeb2ff87b0bc401d220b69f01bc0ba9ba719`.
6. Launched the app from a clean-environment transient systemd unit
   (`opencode-dev-1500.service`) with `XDG_SESSION_TYPE=wayland`,
   `WAYLAND_DISPLAY=wayland-0`, `DISPLAY=:0`, and the IBus environment variables. This
   avoids the inherited `APPIMAGE` incident documented in `REPORT.md`. The app started
   its own local server from
   `~/.local/share/rune-opencode/cli/0.0.0-dev-1500-x64-52e4b1534f4e/opencode-cli`.
7. The server DB migrated and the sessions were preserved.

## Final verification

| Item | Result |
|---|---|
| Desktop package | `opencode-dev 0.0.0~dev.1500` (amd64) |
| Desktop binary | `/usr/bin/opencode-dev` (package-owned) |
| PATH CLI | `opencode v0.0.0-dev-1500` |
| Bundled CLI | `0.0.0-dev-1500`; SHA-256 `52e4b153...9ba719` |
| Staged CLI | `/home/sysadmin/.local/share/rune-opencode/cli/0.0.0-dev-1500-x64-52e4b1534f4e/opencode-cli`; same SHA-256 |
| Shared server | `service.json` version `0.0.0-dev-1500`, `http://127.0.0.1:49374`, PID 1530741 at 20:40 |
| Session DB | 891 sessions; session `ses_d71f211e2ffd7gWUDBtdpMrId0` (`Unrecognized input`) present |
| Input method | `ibus engine` = `xkb:us::eng`; KWin `VirtualKeyboard active=true`; panel running |
| Config | `~/.config/opencode/opencode.jsonc` SHA-256 `4763653e8c613d17f239c52cdf9077641c93e7aa7abbdfbe04a29dcf8e51e844` — unchanged |
| DSH | AppImage SHA-256 `73b1d97ad6db0b99b7eb25b371b164f87f3c99070a4d42d77bf92aaa4630d4d2` unchanged; DSH processes alive |
| User test | Typing registered in the chat composer, confirmed 20:40 |

At verification, the app PID was 1530175, the server PID was 1530741, and the app unit
`opencode-dev-1500.service` was active. Those PIDs will change after a relaunch.

## Backups / rollback

`backup-2026-12-19-upgrade/`:

- `db/opencode.db` — server DB snapshot, 891 sessions
- `db/rune-opencode.sqlite` — desktop app DB snapshot, 18 session previews
- `cli/opencode-cli.dev-1490` — old CLI, SHA-256 `88f66f1b...b727a1`
- `packages/opencode-desktop-linux-amd64.dev-1490.deb` — old package, SHA-256
  `f551b84e...956f8d`
- `config/opencode.jsonc` — config snapshot
- `state/opencode-state`, `appstate/rune-state`, `appstate/rune-cache`,
  `appstate/stage-cache.json`, `appstate/last-exit.bin`
- `REPORT-chat-input.pre-upgrade.md` — the previous, superseded chat-input report

The earlier `backup-2026-12-18/` (KWin configs, old installations, DSH AppImage
recovery, etc.) remains in place. The new dev-1500 server migrated its DB, so a
downgrade to dev-1490 would require restoring the backed-up DBs and CLI/package, not
just reinstalling the old binary.

## Current state / notes

- The app's local server is the current shared server and is advertised through
  `~/.local/state/opencode/service.json` as before. The old TUI/server PIDs 376816/376837
  from the 2026-12-18 hand-off are gone; the app now starts its local server after login.
- The app was launched for verification with a clean-env transient unit. The normal
  **OpenCode Dev** menu entry now points at the upgraded `.deb`; closing the transient
  instance and relaunching from the menu will start the same dev-1500 app/server.
- The app log still shows the startup-time `sidecar GUI plugin sync failed` retries that
  also appeared on dev-1490; the local server came up and the composer works.
- `~/.config/opencode/opencode.jsonc`, basalt, Strata, and ollama were not modified.
  The KWin/IBus input-method configuration remains enabled.
- The old chat-input report is preserved at
  `backup-2026-12-19-upgrade/REPORT-chat-input.pre-upgrade.md` and is superseded by this
  document.

## Upstream references

- [Issue #72733 — desktop: composer text and placeholder invisible after dev-1490 update](https://github.com/anomalyco/opencode/issues/72733)
- [PR #72738 — keep composer editor flex-basis auto when height is not held](https://github.com/anomalyco/opencode/pull/72738)
- Fix published in 0.0.0-dev-1491; the installed build is 0.0.0-dev-1500.
