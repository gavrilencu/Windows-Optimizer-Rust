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
| `--page <name>` | Open `dashboard`, `debloat`, `system`, `performance`, `style`, `network`, `lab`, `installer`, `dev`, `storage`, `logs` or `settings` |

Language (English or Romanian), theme and accent colour are on the **Settings** page. They are stored for your
account in `HKCU\Software\WinForge`; everything else is in `%ProgramData%\WinForge`.

## Sign

Windows SmartScreen warns about programs without a known publisher. To sign the program you need a code-signing
certificate from a certificate authority (usually paid), then run this after each release build:

    .\tools\sign.ps1 -Thumbprint <certificate thumbprint>
    .\tools\sign.ps1 -Pfx <file.pfx>

A certificate you make yourself does not help on other PCs. A new publisher can still get warnings until enough
people have run the program.

## Move to another PC

**Save setup** writes your apps and active settings to a `.json` file. **Load setup** reads it, or a file from
`winget export`, and only fills in the selection. The file has no passwords or licences.

## Programs on other drives

After a fresh Windows, **Programs on Disks** looks through the drives you choose and lists the programs, games and
tools on them. Tick the ones you want and press **Add to Windows**:

- **PATH**: their folders go at the end of your own PATH. `JAVA_HOME` and `ANDROID_HOME` are set if missing.
- **Start menu**: a shortcut, and an *App Paths* entry so the program also starts with Win+R. Terminal tools are left out.

Programs that need drivers, services or registry entries must be installed again, into the same folder.
WinForge only reads the programs it finds and never starts them.

## Undo

1. **Logs & Rollback > Restore all**, or **Undo this** for one item.
2. **Windows System Restore**, if you ticked the optional restore point before the run (off by default).
3. By hand: the `.reg` files in `%ProgramData%\WinForge\registry\<run>`.

**Performance & Input** and **Network & Ping Lab** also have their own undo: *Restore original state* (startup),
*Restore session* (gaming session), *Undo* (MSI mode, key repeat), *Back to my original plan*, and *Back to automatic (DHCP)* for DNS.
**Dev Setup** has *Undo all* for PATH, variables and Git. Windows features are undone in **Logs & Rollback**.
**Programs on Disks** has *Undo all*, which takes out only what that page added.
**Windows Style** has *Back to my look*. It cannot bring back a wallpaper slideshow, Spotlight, or a picture that was deleted.

If Windows does not start after an MSI mode change, start in Safe Mode (Windows Recovery > Troubleshoot > Advanced
options > Startup Settings) and open `undo-msi-mode.reg` in the newest folder of `%ProgramData%\WinForge\registry`.
WinForge writes that file before every MSI change and stops if it cannot.

Snapshots are in `%ProgramData%\WinForge\snapshots`. The folder is writable by administrators only, because
snapshots are replayed with admin rights.

A gaming session stays active until you restore it, even if WinForge is closed. Slowed programs return to normal
when they restart; the power plan and stopped services need *Restore session* (services also start again at reboot).

Not undone: permanent deletions, installed or uninstalled packages, SSH keys, stopped programs, Winsock resets, and the data of removed apps.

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
| `src/installer/` | winget install, update, uninstall and PATH check; `catalog.rs` lists the apps, `bundles.rs` the ready-made sets |
| `src/programs.rs`, `src/ui/programs.rs` | Finds programs on other drives; adds them to PATH and the Start menu |
| `src/features.rs` | Optional Windows features through DISM |
| `src/devenv.rs` | PATH, environment variables, Git settings, SSH keys |
| `src/ui/scene.rs`, `src/ui/*.wgsl` | The live 3D motherboard on the dashboard, drawn with the graphics card |
| `src/walls.rs`, `src/ui/walls.rs` | 4K and 8K pictures from wallhaven.cc: search, checks and download |
| `src/style.rs` | Windows themes, accent colour, generated wallpapers, taskbar and File Explorer options |
| `src/ports.rs` | Programs that listen on TCP ports |
| `src/setup_file.rs`, `prefs.rs` | Setup files; language, theme and ignored notices |
| `src/worker.rs` | Background jobs and report export |
| `src/ui/` | egui interface and headless UI tests; `theme.rs` holds the colours and shared controls |
| `assets/lang/ro.txt` | Romanian texts, one `English\|Romanian` per line; `src/ui/lang.rs` explains the placeholders |
| `tools/sign.ps1` | Signs the program |
| `assets/icons/` | Microsoft Fluent UI System Icons (MIT), cut down to the ones used; `build.py` adds more |
