# WWP Recomp

A static recompiler and launcher for **your own copy** of GROOVE COASTER WAI WAI PARTY!!!! (Nintendo Switch, version 1.0.22).
It translates the game's ARM64 code to a native Windows or Linux program on your computer, then becomes the launcher that starts it.

**This repository contains nothing from the game.** You need files dumped from a copy you own. Please do not ask for game files, keys or
dumps here, and never share the `gen` and `cache` folders the program creates: they are made from the game.

This is an unofficial fan project, not affiliated with or endorsed by TAITO, Nintendo or any other rights holder. All trademarks belong to
their owners.

## Features

- **Video**: internal resolution from 720p to 4K, window or full screen (F11 or Alt+Enter), vertical sync, FPS meter.
- **Sound & game**: volume, mute in the background, player name, game language (English or Japanese), DLCs.
- **Controls**: keyboard remapping, gamepads, Joy-Cons over Bluetooth, controller test.
- **Save**: G Coins; unlocking of songs, navigators, skins, sound effects, avatars, titles and messages; backups and restore.
  Every change copies the whole save to `save-backups/<date and time>` first. Nothing is changed while the game is open.
- **System**: game folder, recompile again, clear the cache, log of the last session (`game.log`).

## Requirements

- Windows 10 or 11, 64-bit; or 64-bit Linux (x86-64) with glibc 2.35 or newer and a desktop (X11, or Wayland with XWayland).
- A graphics card with OpenGL 4.5 and an up-to-date driver.
- 4 GB of free RAM (the game uses about 0.9 GB while playing and up to 2.1 GB for a moment while it starts).
- On Linux, libraries that desktops already have: `libX11`, `libGL`, `libasound` (with the PipeWire or PulseAudio plugin for ALSA), `cairo`,
  `pango`, `gdk-pixbuf`, and `zenity` or `kdialog` to choose the game folder.
  Drawing without the graphics card (`llvmpipe`, as in most virtual machines) does not work well. In WSL, keep the game files on the
  Linux disk and set `GALLIUM_DRIVER=d3d12 MESA_GL_VERSION_OVERRIDE=4.5 MESA_GLSL_VERSION_OVERRIDE=450`.
- About 500 MB of free disk space, besides the game files.
- Your dump of the game, version **1.0.22** (base game and update merged), extracted.

## Getting started

1. Download `WWP-Recomp.zip` (Windows) or `WWP-Recomp-linux.tar.gz` (Linux) from [Releases](../../releases), or [build it](#building), and
   extract it to a folder where you can write, not Program Files. The program is not signed, so Windows may show a SmartScreen warning.
2. Put your extracted game in a folder named `game` beside it, or anywhere else and choose it in the program:

       game/
         exefs/     main, sdk, rtld, subsdk0
         romfs/     boot, sound, ui, ...
         control/   optional: the cover shown in the launcher
         dlc/       optional: <Title ID of the DLC>/romfs

3. Open the program (`WWP Recomp.exe`, or `./wwp-recomp` on Linux) and click **RECOMPILE**. It takes a few seconds, only once.
4. Click **PLAY**. On the title screen, press L + R (Q + E on the keyboard).

The first start takes longer, while the sounds are decoded to `cache`. The program keeps `gen`, `save`, `cache`, `save-backups` and
`settings.txt` in its own folder. When a new version translates differently, it recompiles the game by itself.

**Using your Switch save:** copy its files (`SaveProperty`, `SaveMusic`, `SaveMission`, `SavePlayer`, `SaveChallenge`, `SaveConfig`) to the
`save` folder while the game is closed.

## Controls

The game window must be in front. Keyboard and gamepads work together. These are the defaults; change them in the Controls page.

| Switch | Keyboard | Gamepad (by position) |
|---|---|---|
| A / B | Enter or Space / Esc or Backspace | right / bottom button (Xbox: B / A) |
| X / Y | C / V | top / left button (Xbox: Y / X) |
| L / R | Q / E | LB / RB |
| ZL / ZR | 1 / 3 | LT / RT |
| + / - | Tab / Shift | Start / Back |
| D-pad | arrows | D-pad |
| Left / right stick | W A S D / I J K L | sticks |

Joy-Cons: pair the left and the right one in the Bluetooth settings of the system; the game joins them into one controller, with the same
buttons as on the Switch. They can be connected while the game is open.
On Linux they need the `hid-nintendo` driver (kernel 5.16 or newer).

## Known limits

- Vibration, motion controls, SL/SR and online features are not supported.
- The game always runs at 60 frames per second: the notes depend on it.
- Unlocking songs does not unlock the MASTER difficulty, which the game controls separately.
- Only version 1.0.22 is accepted.
- So far it was tested on a single computer, with an AMD Radeon RX 560. Reports from other cards are welcome.
- Sound goes to the default device of the system. If you change it while the game is open, restart the game.

If something goes wrong, open an issue with your graphics card, your system and its version, and the relevant part of `game.log`. Do not attach
game files, saves, or anything from `gen` and `cache`.

## Building

**Windows:** install [Rust](https://rustup.rs) with the `stable-x86_64-pc-windows-gnu` toolchain and run `build.cmd` (or `./build.sh` in Git Bash):

    rustup toolchain install stable-x86_64-pc-windows-gnu
    rustup default stable-x86_64-pc-windows-gnu
    build.cmd

It creates `WWP Recomp.exe` in the project folder.

**Linux:** install [Rust](https://rustup.rs) and a C compiler (for its linker), and run `./build.sh`. It creates `wwp-recomp`.

There are no external dependencies. On Linux, use `./wwp-recomp` in the commands below.

    cargo test --workspace                       # all the tests; they do not need the game
    ./run.sh 55                                  # builds, translates and runs the game for 55 s; the log goes to run.log
    "WWP Recomp.exe" --play                      # starts the game with your settings, without the launcher
    "WWP Recomp.exe" --recompile <game folder>   # only recompiles
    "WWP Recomp.exe" --controllers               # shows what the controllers send
    "WWP Recomp.exe" <game folder> [seconds]     # starts the game without reading the settings (tests)

## How it works

- `translator/`: ARM64 to x86-64, ahead of time. Every instruction has an entry point; indirect jumps go through a table.
- `a64/`: NSO reader, CPU state, and an interpreter for the rare NEON instructions.
- `shader/`: Switch (Maxwell) shaders to GLSL.
- `runtime/`: the program.
  - The game's side: `kernel.rs` (system calls), `hle.rs` (files, account, controllers, audio), `nvn.rs` (records the video commands),
    `render.rs` (runs them on OpenGL 4.5, converts textures), `gl.rs` (window and OpenGL functions), `input.rs` (keyboard and gamepads),
    `audio.rs` (voices and mixing), `sound.rs` (paces the sound), `pcm.rs` (cache of decoded sounds),
    `perf.rs` (frame times), `lazy.rs` (large files that were already read leave the RAM, and come back from the disk by themselves if used).
  - The launcher: `launcher.rs` (pages), `ui.rs` (drawing), `config.rs` (settings), `setup.rs` (checks and recompiles),
    `savegame.rs` (edits the save).
  - The system's side, one file for Windows and one for Linux with the same functions: `sys_*` (memory, faults, threads, files), `gl_*`
    (WGL; X11 and GLX), `input_*` (XInput, winmm; X11, evdev), `sound_*` (WASAPI; ALSA), `ui_*` (GDI; Pango and Cairo), `launcher_*` (the
    launcher's window). Only for Windows: `joycon.rs`. Only for Linux: `x11.rs`.
- `hooks.txt`: SDK functions (and one of the game, by address) replaced by the runtime.
- `cache/` (created by the program): decoded sounds (about 270 MB, up to 1 GB) and `shaders.bin`, the video programs already seen, which are
  prepared during the start.

## Diagnostics

Environment variables, mostly for development:

- `GC_SCALE`, `GC_WINDOW`, `GC_VSYNC`, `GC_FPS`, `GC_FPS_AT`, `GC_VOLUME`, `GC_MUTE`, `GC_NAME`, `GC_LANG`, `GC_DLC`, `GC_PAD`, `GC_MAP`:
  what the launcher passes to the game (see the table in `config.rs`).
- `GC_SAVE=folder`: uses another save folder. Automated tests should not touch yours.
- `GC_SHOT=300,1900`: saves those frames to `shot-N.png` (the game's image) and `shot-N-window.png` (the window).
- `GC_CAP=1900`: saves the frame to `cap.bin`; `--replay cap.bin out.png [times]` draws it again without the game and measures the time.
  With several frames the files are named `cap-N.bin`. Captures contain game data: do not share them.
- `GC_KEYS=1950:L+R,2100:A`: presses buttons from those frames on. `GC_UNCAP=1900`: no speed limit until that frame.
- `GC_PERF=file.csv`: time of each frame. `GC_PROF=N`: profile of the game's thread N (Windows). `GC_TRACE=name`: logs who calls that SDK function.
- `GC_GLDEBUG=1`: driver messages. `GC_GLSL=folder`: saves the translated shaders. `GC_LIST=1`: lists the commands of a replay.
- `GC_WAV=file.wav`: records everything that is played.
- `GC_CACHE=0`: decodes the sounds without the cache. `GC_LAZY=0`: turns off the memory saving.
- `GC_PAGES=folder`: draws every page of the launcher to PNG files.

What is missing in the video shows up in the log as `render:` or `nvn: command ... ignored`.

## License

[MIT](LICENSE), for the code in this repository only.
