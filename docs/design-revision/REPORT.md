# OpenCode reinstall — final report (2026-12-18)

Host: `snowdream-b650e` · user `sysadmin` · session workspace
`/home/sysadmin/tmp/opencode-reinstall/`.

> **Update 2026-12-19 — chat composer fixed.** The composer/IME issue was diagnosed
> further: KWin's Wayland input method was enabled (relogin performed), and the
> remaining composer failure was an upstream dev-1490 regression (editor collapsed to
> zero height) fixed in dev-1491. The desktop, CLI, and server were upgraded to
> **0.0.0-dev-1500**; typing was confirmed by the user at 20:40. See
> [REPORT-chat-input.md](REPORT-chat-input.md) for the final state and verification.
> The dev-1490 details below are the historical 2026-12-18 outcome.

## Outcome

| Item | Result |
|---|---|
| Desktop installation | `opencode-dev` `.deb` **0.0.0~dev.1490**, installed from `https://opencode.ai/files/bin/0.0.0-dev-1490/opencode-desktop-linux-amd64.deb` (SHA-256 `f551b84e9d1f33585c8245862be0caf1700535424d76ab9c6415a0c310956f8d`) |
| Desktop binary | `/usr/bin/opencode-dev` (package-owned); menu entry `/usr/share/applications/ai.opencode.desktop.dev.desktop` (`OpenCode Dev`) |
| CLI / desktop-bundled CLI / staged CLI | all **0.0.0-dev-1490**; all three SHA-256 `88f66f1b2d702366db6a415bb1fcf1acc5db698c0a9b709933849241efb727a1` |
| Shared server | one `opencode serve --service`, PID **376837**, `http://127.0.0.1:49374`, version **0.0.0-dev-1490** (from `~/.local/state/opencode/service.json`) |
| Server discovery | unchanged: `~/.local/state/opencode/service.json`; desktop observed connecting to 49374 |
| AppImages | both OpenCode AppImages and the stale launcher symlinks/desktop entry removed (backed up) |
| Live config | `~/.config/opencode/opencode.jsonc` unchanged; SHA-256 `4763653e...` identical to the 17:44 backup |
| Strata | already absent when this session started; no binary/autostart/process/port/provider remains |
| Ollama | `inactive`, `disabled`; not listening on 11434 |
| basalt | untouched, per user decision; listening on `127.0.0.1:8080`, model `qwen4` unloaded, one slot |
| Desktop running now | no (test instance stopped); launch from the **OpenCode Dev** menu entry |

## Decisions confirmed by user
- Keep the **dev-1490** channel and install its matching `.deb` (do not downgrade/upgrade to stable 2.6.3).
- Old OpenCode session is finished; stopping/restarting the old serve/TUI was permitted, but the existing
  shared server did not need to be stopped and was left alone.
- Leave basalt untouched (no resident-budget/model change) and leave ollama inactive/disabled.
- The unexpected 17:20 config edit and prior disappearance of `~/.local/bin/strata` were intentional; the
  current config is the baseline.

## Files removed, with backups
All under `backup-2026-12-18/` (2.1 GB total):
- `AppImages/opencode_dev.appimage`, `AppImages/opencode-desktop-linux-x86_64.AppImage`, the AppImage
  install lock, and the OpenCode icon.
- `local/bin/opencode-dev`, `local/bin/opencode-desktop` and the broken
  `local/bin/opencode-desktop-linux-x86_64.AppImage` symlinks.
- `local/share/applications/opencode_dev.desktop`, `OpenCode-handler.desktop.bak-audit`
  (the live `OpenCode-handler.desktop` -> `~/.local/bin/opencode` remains).
- `config/autostart/opencode-rune.desktop` (stale; pointed at the removed `opencode-rune` binary).
- Stable desktop retirement: `config/ai.opencode.desktop/`, `cache/@opencode-aidesktop-updater/`,
  `cache/@opencodedesktop-updater/`, `cache/ai.opencode.desktop/` (live stable app data was absent).
- Not deleted: `~/.local/share/rune-opencode/`, `~/.cache/rune-opencode/`, `~/.local/state/rune-opencode/`
  are **live** for the new desktop (staged CLI, desk DB, browser data, updater state). They were kept and
  are byte-identical to the backup where they overlap.

`~/.config/kwinrulesrc`: the stale `wmclass=opencode-rune` rule was changed in place to
`wmclass=ai.opencode.desktop.dev` (description renamed) and KWin was told to reconfigure; the Desktop 7
placement target (`desktops=b10792ce-...`) was preserved.

## Incident during the work — DSH AppImage was briefly replaced (recovered)
The DSH harness itself runs as an AppImage and exports
`APPIMAGE=/home/sysadmin/.local/bin/deepseek-harness` (and `APPDIR`, `ARGV0`, `OWD`) to everything it
spawns. My first direct launch of `/usr/bin/opencode-dev` (PID 639805) inherited those variables. The
OpenCode dev updater interpreted them as its own AppImage location, downloaded **opencode dev-1491**, and
on quit swapped that AppImage into `~/.local/bin/deepseek-harness` (log:
`backup-2026-12-18/dsh/erroneous-update-state/apply.log`). The running DSH process was unaffected (it
kept the old inode mounted), but the next DSH launch would have been broken.

Recovery performed and verified:
- Recovered the original 415,215,933-byte DSH AppImage from the running runtime's inode
  (`/proc/1525733/exe`) before it could disappear.
- Restored it to `~/.local/bin/deepseek-harness`; SHA-256
  `73b1d97ad6db0b99b7eb25b371b164f87f3c99070a4d42d77bf92aaa4630d4d2` matches the backup
  (`backup-2026-12-18/dsh/deepseek-harness.original.AppImage`).
- Saved the erroneous opencode dev-1491 AppImage as
  `backup-2026-12-18/dsh/opencode-dev-1491-erroneous.appimage`.
- Removed the updater lock `~/.local/bin/.deepseek-harness.install.lock` and restored
  `~/.cache/rune-opencode/Updates/installed-linux.json` to its pre-update `0.0.0-dev-1490` state.
- DSH processes survived throughout (PIDs 1525728/1525733 are still alive; this session is running).

**Avoidance:** do not launch the OpenCode desktop from inside a DSH shell / DSH-launched terminal while
those variables are set. Launch it from the KDE menu, or clear them first:
`env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD /usr/bin/opencode-dev`.
I did **not** change the desktop's update preferences (the DB still has `installOnQuit=true`); if you
want, I can turn off its automatic checks/install to prevent this class of mishap.

## Verification (see `_work/final-verify.txt` for the raw output)
- `dpkg -l opencode-dev` -> `0.0.0~dev.1490`; `/usr/share/opencode-dev/opencode-cli.version` ->
  `0.0.0-dev-1490`; `opencode --version` -> `opencode v0.0.0-dev-1490`.
- `service.json` -> version `0.0.0-dev-1490`, URL `http://127.0.0.1:49374`, PID 376837.
- Only one OpenCode server process: `pgrep -a -x opencode` returned the single `serve --service` process;
  only `127.0.0.1:49374` is listening for OpenCode.
- Desktop launch test (via a clean-env transient systemd unit): window `OpenCode Dev` appeared
  (`resourceClass=ai.opencode.desktop.dev`), rendered, and held established connections to 49374
  (`opencode-dev` PID 659620 -> `opencode` PID 376837). Screenshot: `_work/screen-newsession.png`.
  The one unconcluded check is literal typed text in the chat composer: the user's other DSH window kept
  taking focus during the synthetic-input test, so I stopped injecting input. The app did visibly react
  to injected keyboard input (view navigation) and was responsive; please type a test message to confirm.
- Config: `diff -q` between live `opencode.jsonc` and backup -> no difference; no files under
  `~/.config/opencode` changed after the backup.
- Strata: not on PATH, no process, 8090 not listening, no autostart/systemd/desktop entries, no provider
  in `opencode.jsonc`.
- Ollama: inactive and disabled. basalt: `127.0.0.1:8080`, `qwen4`, `unloaded`, `slots=1`.

## Left in place / out of scope
- `~/.var/app/ai.opencode.opencode` (495 MB; flatpak app is not installed) and
  `~/.config.bak/opencode` + `~/.config.bak/ai.opencode.desktop` (57 MB old config backup) were left
  untouched — they are memory-note purge candidates but not in TASKS' T3 list.
- The `.bak*` files under `~/.config/opencode/` were deliberately left (T3 says not to touch that tree).
- `~/.local/bin/opencode-prune` is a user tool and was left.
- No new desktop autostart entry was created (the stale `opencode-rune` entry was only removed). If you
  want the new OpenCode Dev to start at login, that is a one-line follow-up.
- The desktop app is currently not running; launch it from the menu (or from a clean environment).

## Test artifacts left in this scratch folder
- `_work/opencode-desktop-linux-amd64.dev-1490.deb` — the package that was installed.
- `_work/final-verify.txt` — final verification output.
- `_work/screen-*.png` — UI screenshots taken during verification.
- `_work/uinput_type.py`, `_work/uinput_pointer.py` — temporary test helpers (safe to delete).
