# WinForge

Windows 10/11 post-install debloater, optimizer and app installer. One portable `.exe`, no runtime needed.

## Build

    cargo build --release        # run from this folder, so .cargo/config.toml links the C runtime statically
    cargo test

Needs the Rust MSVC toolchain, the Visual Studio C++ Build Tools and the Windows SDK.

## Run

Start `target\release\winforge.exe`; it asks for administrator rights itself. If you decline, it opens read-only.

| Switch | Effect |
|---|---|
| `--preview` | Read-only, no UAC prompt |
| `--page <name>` | Open `dashboard`, `debloat`, `system`, `performance`, `network`, `lab`, `storage`, `installer` or `logs` |

## Undo

1. **Logs & Rollback > Restore all**, or **Undo this** for one item.
2. **Windows System Restore**, if you ticked the optional restore point before the run (off by default).
3. By hand: the `.reg` files in `%ProgramData%\WinForge\registry\<run>`.

**Performance & Input** and **Network & Ping Lab** also have their own undo: *Restore original state* (startup),
*Restore session* (gaming session), *Undo* (MSI mode, key repeat), *Back to my original plan*, and *Back to automatic (DHCP)* for DNS.

If Windows does not start after an MSI mode change, start in Safe Mode (Windows Recovery > Troubleshoot > Advanced
options > Startup Settings) and open `undo-msi-mode.reg` in the newest folder of `%ProgramData%\WinForge\registry`.
WinForge writes that file before every MSI change and stops if it cannot.

Snapshots are in `%ProgramData%\WinForge\snapshots`. The folder is writable by administrators only, because
snapshots are replayed with admin rights.

A gaming session stays active until you restore it, even if WinForge is closed. Slowed programs return to normal
when they restart; the power plan and stopped services need *Restore session* (services also start again at reboot).

Not undone: permanent deletions, installed packages, Winsock resets, and the data of removed apps.

## Code

| Path | Purpose |
|---|---|
| `src/elevation.rs` | UAC restart, account identity, folder permissions |
| `src/backup.rs` | Restore points, snapshots, `.reg` exports |
| `src/tweaks/catalog.rs`, `appx.rs` | The tweaks, presets and removable apps, as data |
| `src/tweaks/mod.rs` | Preview, detect, apply and undo for each kind of change |
| `src/network.rs` | Adapters and DNS switching |
| `src/net_bench.rs` | Latency and DNS benchmarks, saved baseline |
| `src/performance.rs` | Startup items, GPU and MSI mode, gaming session, input |
| `src/cleaner.rs` | Cache cleanup, large-file scan, checked deletion |
| `src/installer/` | winget install and PATH check; `catalog.rs` lists the apps |
| `src/worker.rs` | Background jobs and report export |
| `src/ui/` | egui interface and headless UI tests; `theme.rs` holds the colours and shared controls |
| `assets/icons/` | Microsoft Fluent UI System Icons (MIT), cut down to the ones used; `build.py` adds more |
