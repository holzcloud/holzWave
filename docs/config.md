<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Configuration files

Everything holzWave remembers is a plain JSON file that can be read and edited by hand. The files do not depend on how
sync moves them between machines (F25). This document is written from the code and the examples in
it are parsed by `core/tests/project_policy.rs` (the widget examples by `core/tests/widgets_schema.rs`), so a format
change that forgets the document fails a test.

- [Where the files live](#where-the-files-live)
- [`settings.json`](#settingsjson)
- [Themes](#themes)
- [Key bindings](#key-bindings)
- [`session.json`](#sessionjson)
- [`local_network.json`](#local_networkjson)
- [`host_shell.json`](#host_shelljson)
- [`window_frame.json`](#window_framejson)
- [`layout.json`](#layoutjson)
- [Accessibility](#accessibility)
- [Android](#android)
- [Privacy](#privacy)
- [`ai.json`](#aijson)
- [`integrations.json` and `integration_local.json`](#integrationsjson-and-integration_localjson)
- [The server configuration](#the-server-configuration)

## Where the files live

All files are in the app data directory of the identifier `ch.holzcloud.holzwave`, as the Tauri path resolver names
it for the platform:

| Platform | Directory |
|---|---|
| macOS | `~/Library/Application Support/ch.holzcloud.holzwave/` |
| Linux | `$XDG_DATA_HOME/ch.holzcloud.holzwave/`, by default `~/.local/share/ch.holzcloud.holzwave/` |
| Windows | `%APPDATA%\ch.holzcloud.holzwave\` |

The macOS path is the one the app is built and tested for; the Linux and Windows paths are what the resolver returns for
the same identifier and have not been confirmed on those platforms yet. The tests run
against scratch directories and never touch the real one.

| File | Holds | Written | Machine-local |
|---|---|---|---|
| `settings.json` | the user settings and key binding overrides | at once, when a setting changes | no |
| `themes/*.json` | one user theme per file | by you, never by the app | no |
| `layout.json` | workspaces, tabs, panes and split ratios | 250 ms after the first change of a burst, and on quit | no |
| `session.json` | the working directory of each pane, the window frame and the last seen release notes | 2 s after the first change of a burst, and on quit | yes |
| `local_network.json` | whether the notice about the Local Network permission of macOS was answered (macOS 15 or later only) | when you answer the notice | yes |
| `host_shell.json` | whether panes start on the host computer instead of inside the sandbox (inside a Flatpak only) | when you switch Host shell | yes |
| `window_frame.json` | which frame the window has and which window buttons are drawn (Windows and Linux only) | when you change them in the Settings | yes |
| `server_link.json` | the holzWave server this device is signed in to: `version`, `url` (an `https` origin), `device_id` and `name`; the token is in the keychain (`server:token`), never here (at most 4 KiB) | when the app signs in to a server; `Sign out` keeps it | yes, never synced ([sync.md](sync.md#the-holzwave-server-as-the-target)) |
| `server_install.json` | a random 256-bit number that names this installation to the servers it signs in to; the app sends a value derived from it for each server, never the number itself. It identifies and authenticates nothing; only you can read the file (at most 512 bytes) | the first time the app signs in to a server; made again when missing or damaged | yes, never synced ([server.md](server.md#device-sign-in-and-devices)) |
| `remote_panes.json` | which pane shows which session of that server: pane ids and session numbers only, no address, title or token (at most 64 KiB and 1024 entries) | when a pane attaches to a session or closes | yes, never synced |
| `connections.json` | the saved SSH, WSL and Docker connections, without secrets; readable by you only, as is `pane_connections.json` | when a connection is saved or deleted | no |
| `secret_targets.json` | what each saved password or passphrase was saved for: the login method, and the id, host, port and user of the connection and of its jump hosts; no secret; readable by you only (at most 1 MiB) | when a password or passphrase is saved, removed or arrives with the sync, and once for those an earlier version saved | yes, never synced |
| `pane_connections.json` | which pane runs which connection (at most 256 KiB; a file that cannot be used, and the file beside a connection list that was reset, is kept as `.bad`) | when it changes | yes (the assignments travel inside the layout, see [sync.md](sync.md)) |
| `known_hosts` | the host keys SSH has learned (OpenSSH format) | when a new host is trusted | yes |
| `pane_blocks.json` | which pane shows a file browser, a preview, the system monitor or a chat, of which source and path (for a chat the path is the id of its conversation and the messages are not in this file) | when it changes | yes (the blocks of a saved connection and the monitor travel inside the layout, see [sync.md](sync.md)) |
| `ai.json` | the AI provider profiles, without keys | when a profile is saved or deleted | yes |
| `chats/<id>.json` | one AI chat per file, readable by you only; terminal context is a marker unless `ai_persist_context` is on | when a message is stored | yes |
| `ai-scrub.pending` | empty; says that taking kept terminal context out of the saved chats and deleting the `.bad` copies of damaged chats has not ended well, so the next start takes it up again | while `ai_persist_context` is switched off and until the chats are rewritten and the copies are gone | yes |
| `history.db` | the command history, with the host each command ran on | when a command is reported | yes |
| `integrations.json` | the integration profiles: names and flags for Kubernetes, Talos, Azure and GAM7, never a credential or a path | when a profile is saved or deleted in the dialog, and by you | no (synced, see [sync.md](sync.md)) |
| `integration_local.json` | where each tool's program is on this computer, and the configuration files you list for it | when you set a path in a block, and by you | yes |
| `pane_integrations.json` | which context, namespace, subscription, section or node each pane of an integration uses | 250 ms after the first change of a burst, and on quit | yes |
| `pane_launches.json` | the label of each pane that was a tool session, so that it is not started again after a restart | when it changes | yes |
| `run/kube/<pane>.json` | the overlay kubeconfig of a Kubernetes shell pane: names only, readable by you only | when the pane starts or its context changes; removed when the pane is gone | yes |
| `integrations/<azure or gam>/<profile>/` | the configuration folder of an isolated Azure or GAM7 profile: the tool's own tokens, readable by you only | by the tool, after you sign in inside it | yes |
| `widgets/<id>.json`, `widget_notes.json` | your widgets, and the texts of the note widgets | by you, and when a note changes | no |
| `<name>.bad` | the bytes of a file that could not be used | when such a file is loaded | |

Rules that hold for every file:

- **Atomic writes.** The bytes go to a temporary file of their own, `<name>.<process id>.<number>.hw-tmp`, are flushed,
  and replace the file with one rename. A crash leaves the old content or the new one, never half of it, and two writers
  of one file do not disturb each other. A temporary file left behind by a crash is removed by a later write of the same
  file once it is 10 minutes old. Only names of that shape are removed, so saving a file in the editor never deletes a
  file of yours beside it (`notes.tmp`, `notes.2026.11.tmp`). The single `<name>.tmp` of versions up to `0.0.1-beta3` is
  removed only when the app deletes a file of its own for good (a chat); one left in this folder by a crash of such a
  version stays until you delete it.
- **Bounded reads.** A file larger than its limit is not read: `settings.json`, `session.json`, `layout.json` and
  `connections.json` 1 MiB, `ai.json` 256 KiB, `integrations.json` and `integration_local.json` 256 KiB, a theme file 64 KiB. An oversized file is moved to `<name>.bad`.
- **Yours alone.** On Linux and macOS the data folder is made for its owner only (mode 0700), and group and other rights
  of an existing one are taken away at each start.
- **The app always starts.** A file that cannot be used is replaced by the defaults, and the original bytes are kept
  as `<name>.bad` before the next save can overwrite them. A settings, session or layout file that cannot be read at all is
  moved there by that save. Keep a `.bad` copy if you want it: the next one replaces it. A `settings.json` that cannot
  be used, or a value of `ai_local_only` that is no `true` or `false`, leaves `ai_local_only` on.
- **Hand edits are welcome.** An unknown key is ignored, so a file written by a newer version still loads. Edit while
  the app runs: when its window gains focus the page calls `reload_settings`, which looks at `settings.json` and
  `themes/` (sizes and modification times only) and applies what changed. A half-saved edit that cannot be parsed leaves the settings in force, and the settings dialog says in one fixed sentence
  that the settings files could not be read (it never shows what a file says; `Reload from file` tries again).

## `settings.json`

One flat JSON object. It is read key by key: a key with a value of the wrong type costs only that key (it keeps its
default), a number outside its range is clamped, and an unknown key is ignored. The file is rewritten only when a
setting is changed from the dialog, the palette or a shortcut, and then in full.

| Key | Type | Range or values | Default | Applied |
|---|---|---|---|---|
| `version` | number | `1` | `1` | the file format version; it cannot be set |
| `theme` | string | a theme name (below); an unknown name resolves to `aubergine` | `"aubergine"` | at once, in every pane |
| `font_size` | number | 8 to 40 | 14 | at once; the terminal font in CSS pixels |
| `ui_scale` | number | 75 to 200 (percent) | 100 | at once; scales the chrome (tabs, status line, dialogs); on Windows and Linux the chrome also follows the OS text size on top of it (see Accessibility) |
| `option_as_alt` | boolean | | `false` | at once, in every pane: Option sends `ESC` plus the key instead of the layout's character |
| `cursor_blink` | string | `"system"`, `"on"`, `"off"` | `"system"` | at once |
| `motion` | string | `"system"`, `"reduce"`, `"full"` | `"system"` | at once |
| `contrast` | string | `"system"`, `"normal"`, `"high"` | `"system"` | at once |
| `scrollback_lines` | number | 100 to 100000 | 10000 | for panes started afterwards; a running pane keeps its own; it counts rows of the grid (a long line that wraps takes several), and the terminal engine drops whole pages of rows, so a pane keeps a few percent more or less than the number; rows that a program packs with combining marks are dropped earlier, at 8 KiB for each line on average (and never under 8 MiB for the pane) |
| `image_memory_mib` | number | 0 to 512 (MiB) | 64 | for panes started afterwards; a running pane keeps its own; the memory that one pane may use for the pictures that programs send it (the Kitty graphics protocol); `0` turns pictures off, so none is stored; when it is full the oldest pictures are dropped; a program whose pictures keep the terminal busy for too long loses all of them, and the text stays; one decoded picture of more than 128 MiB is refused whatever the number is (below); a server caps it with `workers.max_image_mib`, and the smaller number holds |
| `confirm_multiline_paste` | boolean | | `true` | at once |
| `copy_on_select` | boolean | | `true` | at once; copies the selection to the system clipboard when a mouse selection ends (below) |
| `smooth_scroll` | boolean | | `false` | at once; eases a scrollback jump over at most 120 ms (below) |
| `cursor_trail` | boolean | | `false` | at once; fades a short trail behind a cursor that jumps (below) |
| `shell` | string | one program: an absolute path or a bare name, at most 4096 bytes, no control characters; empty means the platform default; a value that cannot be started falls back to the platform default with a warning | `""` | for panes started afterwards; a running pane keeps its shell (below); stays on this computer: the sync never sets it |
| `link_schemes` | list of strings | at most 16 entries; each 2 to 32 characters (a letter, then letters, digits, plus, dot or hyphen; a single letter is not a scheme name), kept in lower case; `javascript`, `data`, `vbscript`, `blob` and `about` are never accepted; an empty list turns links off | `["http", "https", "mailto", "file"]` | at once, at the next click; set in `settings.json` only: the settings dialog has no row for it (below); stays on this computer: the sync never sets it |
| `ai_local_only` | boolean | | `false` | at once; refuses every AI request whose destination leaves this computer (below); stays on this computer: the sync never sets it |
| `ai_local_context` | string | `"ask"`, `"auto"` | `"ask"` | at once; whether a model on this computer asks before shared terminal content goes to it (below); stays on this computer: the sync never sets it |
| `ai_persist_context` | boolean | | `false` | for chats saved afterwards; keeps the terminal text and tool output of a chat in its file (below); switching it off takes them out of the saved chats and deletes the set-aside copies of damaged chats (`chats/<id>.json.bad`), which cannot be read and could still hold them; stays on this computer: the sync never sets it |
| `keybindings` | object | action id to chord text, at most 512 entries, each text at most 128 bytes | `{}` | at once |

`image_memory_mib` is the most memory that one pane keeps for pictures, counted per screen: the normal screen and the
alternate screen of a program keep up to that much each. It is whole MiB: a number above 512 is read as 512, a negative
number as 0, and a value that is not a number is reported and costs only this key. While a program is still sending one
picture the pane also holds the part that has arrived, and the terminal engine refuses a request that would take the
pane past twice the setting plus 64 MiB. A single picture of more than 128 MiB when decoded, or of more than 10000
pixels in width or height, is refused whatever the setting says; so is every request that names a file instead of
carrying the bytes. A server that shares terminals with other people caps the memory of a pane for everyone with
`workers.max_image_mib` (see [the server configuration](#the-server-configuration)); the smaller number then holds, and a server
that sets it to 0 shows no pictures whatever the setting is.

The setting counts the pixels of the pictures, but a picture also costs the pane some bookkeeping, and a picture of one
pixel counts 4 bytes against the setting while its bookkeeping is about 150 bytes (an animation frame about 40, a
placement about 150). That bookkeeping is held inside the same bound, twice the setting plus 64 MiB (192 MiB at the
default). When the pictures, frames and placements of a program fill it, so that the terminal engine has to refuse a
request, the pane drops every picture it keeps, on both screens, and goes on: a program that floods the pane loses its
pictures and is told nothing else, and the pane keeps running. The bookkeeping that is made of small allocations, which
the engine never refuses, has a budget of its own, twice the setting plus 32 MiB (160 MiB at the default); passing it
has the same effect. An ordinary program never gets there: 100 000 pictures of one pixel, 2 000 pictures of 64 by 64
pixels with 300 placements, and a picture of the size of the setting were kept whole in the engine's tests.

All panes of one running app (on a server: of one person's worker) also share one bound: five times the largest
setting any of them was started with, plus 64 MiB, which is 384 MiB at the default. Four panes can each keep a picture of
the size of the setting; a fifth such picture does not fit. A picture that would pass the bound is refused with an error to
the program that sent it, and that pane drops the pictures it keeps, as above. While the bound is reached, a pane that
holds more than its share (the bound divided by the number of panes) also drops its pictures: a pane whose program
writes something at its next output, and a pane that prints nothing when the bound is reached, which wakes it once. A pane
under its share keeps them. While the bound is nearly reached, output is read in small pieces. A picture under 64 KiB
is never refused, so many panes full of small pictures can go past the bound until each is checked. Past the bound plus
the bound of one more pane (576 MiB at the default), every pane that writes drops its pictures, whatever its share.

Apart from that, the page keeps the decoded pictures of one pane within `image_memory_mib` and those of all its panes
together within four times that, so a page that shows fifty panes with pictures does not hold fifty times the setting. A
picture that no placement asks for any more is let go of after five seconds, and a picture that did not fit or whose pull
failed is asked for again when memory is freed or the connection opens again. The count is of decoded bytes; the copy that
WebGL keeps on the GPU is not in it.

`option_as_alt` is off by default so that a Swiss layout types `|`, `[` and `{` with Option.
`confirm_multiline_paste` asks before a multi-line paste into a program that did not turn on bracketed paste.
`copy_on_select` writes the core's selection to the system clipboard the moment the mouse is released after a drag, a
double click (a word) or a triple click (a line), with no key press. Only the mouse does this: a click that never moved
copies nothing, and neither does a selection made in copy mode. `Cmd+C` and the clipboard chords work as before, and
turning the setting off leaves them as the only way to copy. On macOS the shell writes the pasteboard itself, from the
text the core holds (the page can ask for the copy, never choose its text); on Windows and Linux the page writes it
through the web view's clipboard. The text is bounded at 16 MiB.
`smooth_scroll` and `cursor_trail` are two optional effects of the drawing only; both are off by default and
both stay off while reduced motion is in effect, whether the operating system asks for it or the `motion` setting says
`"reduce"` (see [Accessibility](#accessibility)), and the change of either applies without a restart. With
`smooth_scroll` a jump in the scrollback (wheel, page keys, a search hit) slides in over at most 120 ms instead of
cutting; the core still scrolls by whole rows and a frame is drawn the moment it arrives. With `cursor_trail` a cursor
that moves by more than one cell leaves up to six fading ghost cells on the way. Neither effect runs on the alternate
screen of a full-screen program (nothing scrolls there) or while the cursor is hidden or in the off phase of its blink,
and nothing animates, so nothing is drawn, while the screen is idle.

`ai_local_only` refuses an AI request before any connection is made unless the destination is this computer; it also blocks
the local network, so a server on another machine of your own is refused too. `ai_local_context` is `"ask"` or `"auto"`: with
`"ask"` a model that runs on this computer asks before shared terminal content goes to it, the same way a cloud provider does;
with `"auto"` it does not ask again. A model whose name ends in `:cloud` or `-cloud` runs in Ollama's cloud although
the server that answers is on this computer, so it counts as leaving it. A renamed model, or a proxy or tunnel on this
computer that passes text on, cannot be seen from the address. `ai_persist_context` set to `false` keeps a marker instead of the terminal text and the
tool output of a chat in the chat's file; `true` keeps the text there. The three keys are part of `settings.json`, but each
computer keeps its own: the settings sync never sets them ([sync.md](sync.md#what-is-synced)).

`shell` is the program a new pane starts, and only the program: one string that is never split at blanks and never run
through another shell, so arguments cannot be given here. The arguments follow from the program's file name, without a
`.exe` suffix and without case: `-l` (a login shell) for every shell on macOS and Linux and for `bash`, `zsh`, `fish`,
`sh` and `nu` on Windows, none for `cmd` and for any other program, and for `pwsh` and `powershell` `-NoLogo` plus a
prompt wrapper that reports the working directory, so that a split or a new tab opens where the pane is, and that also
marks each command (see [Command marks](#command-marks)). `cmd.exe` has
no such report: a split from a `cmd.exe` pane starts in your home directory. Empty means the default of the platform.
On macOS and Linux that is `$SHELL` (when it is unset or empty, `/bin/zsh` on macOS and `/bin/sh` on Linux). On Windows
it is, in this order, PowerShell 7 (`pwsh.exe` under `%ProgramFiles%\PowerShell\7` or in a directory of `PATH`), then
Windows PowerShell, then `%ComSpec%`, then `cmd.exe`. Only a file that exists is taken, and only a directory that
starts with a drive letter is searched.

A `shell` that cannot be started never leaves you without a terminal. It is used when it is an absolute path (a drive
path on Windows) to an executable file, or a bare name that is found in an absolute directory of `PATH` (on Windows
also in `%SystemRoot%\System32`, with `.exe` added when the name has no extension); a bare name is then started by
its full path. Anything else is unusable: a program that is not found, a directory, a file without the permission to
run, and a relative path such as `./sh` or `~/bin/fish` (it is never looked up, and `~` is not expanded). Then the
platform default above starts instead, the pane's first line says so (`holzWave: the shell setting "..." was not
found; ... is used instead`), and the settings dialog says, in its one fixed sentence about the settings files, that they could not be read for as long as
the value stays unusable (it does not quote the setting). Nothing is rewritten in `settings.json`: put a working program there, or delete the key. The
settings dialog has no row for it; edit the file.

`link_schemes` lists the kinds of link that a click may act on, and the program that opens it checks the list at every
click, whatever the page asked for; a change in the file is in force from the next click after the app has read it (above). A link whose scheme is not in
the list is refused, and with an empty list no link does anything. Entries are lower-cased; a duplicate, an entry that is
not a scheme name, and any of `javascript`, `data`, `vbscript`, `blob` and `about` are dropped when the file is read, each
kind of drop with one warning of the core (the settings dialog shows no warning's text, only its one fixed sentence that the settings files could not be read), so none of these can be turned on from the file or by hand. A
link may be written in any letter case. Every scheme that you add is handed to the operating system's handler for that
scheme, with the link text as written and as the only argument, so add a scheme only when you trust the program that
handles it. Before that the program refuses, for every link, any control, blank or invisible character (a direction mark
or override, a zero-width character, a soft hyphen), and, for every scheme other than `http`, `https` and `mailto`, a link
whose host or first part starts with a hyphen (also written `%2d`), because a handler may read that as an option
(`ssh://-oProxyCommand=...@host/`); a hyphen inside a host or a name, or later in the path, is fine. A one-letter scheme
is never opened, because on Windows it is a drive letter. None of these refusals can be turned off, and a refused link
shows the reason in the status line. `file` is different: a `file:` link shows the file in the file manager and never opens or runs it, and only when it is in a pane
that runs on this computer (a pane of an SSH or other connection never reveals a file), the host is empty or
`localhost`, and the path is absolute, exists, and has no `..`, no control character and no encoded slash. The browser
build never has file links, and opens links of `http`, `https` and `mailto` only. A program that writes its links with
the name of the machine in them (`file://my-mac/...`) is refused, because that is not the empty host or `localhost`. No
real program that writes hyperlinks was run against this version, only the tests.

<!-- example: settings.json -->
```json
{
  "version": 1,
  "theme": "Schiefer",
  "font_size": 15,
  "ui_scale": 110,
  "option_as_alt": false,
  "cursor_blink": "system",
  "motion": "system",
  "contrast": "system",
  "scrollback_lines": 20000,
  "image_memory_mib": 64,
  "confirm_multiline_paste": true,
  "copy_on_select": true,
  "smooth_scroll": false,
  "cursor_trail": false,
  "keybindings": {
    "pane.split_right": "Cmd+Shift+R",
    "pane.close": ""
  }
}
```

## Themes

A theme is one JSON file in `themes/` (the directory is created by you). The three built-in themes are `aubergine`
(the default, dark), `Schiefer` (neutral dark grey with the rose accent) and `Papier` (light, cream with aubergine
ink). The settings dialog and the palette show them as `aubergine`, `Slate` and `Paper`; the ids stay `aubergine`,
`Schiefer` and `Papier`, so `settings.json` and a theme file keep writing and reading `Schiefer` and `Papier`, and a file
written by an earlier version names the same theme. A user theme has the same shape and is listed after them in the
settings dialog and the palette, in file name order; one whose `name` is `Slate` or `Paper` is shown as `Slate (yours)`
or `Paper (yours)`, so that two entries never read the same.

| Key | Meaning |
|---|---|
| `version` | `1`; may be left out |
| `name` | 1 to 64 letters, digits, spaces, dashes or underscores, without a space at either end. This is what `settings.json` refers to; the file name is never used |
| `kind` | `"dark"` or `"light"` |
| `terminal.foreground`, `terminal.background`, `terminal.cursor` | the grid's default colours and the cursor |
| `terminal.selection`, `terminal.selection_alpha` | the selection colour, drawn over the cell background at this opacity, 0.05 to 0.9 |
| `terminal.ansi` | exactly 16 colours: black, red, green, yellow, blue, magenta, cyan, white, then the bright row |
| `chrome.ground`, `ground_2`, `pane`, `edge` | the window ground, a second ground (bars), the pane ground and the 1 px hairlines |
| `chrome.ink`, `ink_2`, `ink_3` | primary, secondary and dim text |
| `chrome.rose`, `rose_deep` | the accent and its fill colour (the text on the fill is chosen by the page: white or black, whichever is more readable) |
| `chrome.ok`, `warn`, `danger`, `info` | state colours |

Every colour is `#rrggbb`, six hex digits, either case. Short forms, colour names and functions are refused; nothing
else can reach the page as a CSS value. A theme file is skipped, with one warning in the settings view, when it is not
valid JSON of this shape, has the wrong number of ANSI colours, is a symbolic link or not a regular file, is larger than
64 KiB, or has a name that a built-in or an earlier file already uses (letter case is ignored). At most 64 files are
read. Unknown keys, such as a `"comment"`, are ignored.

<!-- example: themes/moos.json -->
```json
{
  "version": 1,
  "name": "Moos",
  "kind": "dark",
  "terminal": {
    "foreground": "#E7EBDD",
    "background": "#10150F",
    "cursor": "#E3C25A",
    "selection": "#E3C25A",
    "selection_alpha": 0.3,
    "ansi": [
      "#1A2118", "#E07A6A", "#8FCB6B", "#E3C25A", "#7AA2D8", "#D88FC0", "#6FCFC0", "#CFD6C4",
      "#6F7B66", "#F09A8A", "#A9E08A", "#F2D87C", "#9BBDEB", "#EBABD6", "#95E3D6", "#EEF1E6"
    ]
  },
  "chrome": {
    "ground": "#10150F",
    "ground_2": "#182016",
    "pane": "#141B12",
    "edge": "#2A3526",
    "ink": "#E7EBDD",
    "ink_2": "#A6AB9F",
    "ink_3": "#8E9A84",
    "rose": "#E3C25A",
    "rose_deep": "#8A6A12",
    "ok": "#8FCB6B",
    "warn": "#E3C25A",
    "danger": "#E07A6A",
    "info": "#7AA2D8"
  }
}
```

**Contrast guidance.** A user theme is validated for its shape, not for how it looks, so readability is yours to
keep. The built-in themes are held by tests to these WCAG 2 ratios, and the example above meets all of them:

| Pair | Ratio |
|---|---|
| `terminal.foreground` on `terminal.background` | at least 7:1 |
| ANSI 1 to 7 and 9 to 15 on `terminal.background` | at least 4.5:1 |
| ANSI 8 (bright black, used for suggestions and comments) and `terminal.cursor` on `terminal.background` | at least 3:1 |
| the foreground and ANSI 1 to 7 and 9 to 15 on the selection (`selection` blended at `selection_alpha` over the background) | at least 3:1 |
| `chrome.ink` on `chrome.ground` | at least 7:1 |
| `chrome.ink_3` on `chrome.ground` | at least 4.5:1 |

`chrome.ground` is the terminal background in all three built-ins, and `ink_2` is `ink` at 70 % over the ground as a
solid colour. Bright black is the one place where the built-in `aubergine` departs from the design table (`#7C6A86`
instead of `#4A3652`, which measured 1.79:1 and is used by programs for text).

## Key bindings

Overrides live in `settings.json` under `keybindings`: action id to chord text. The settings dialog has an editor that
records a chord, unbinds an action and resets it, and shows the core's refusals beside the row.

**Chord grammar.** Parts separated by `+`: the modifiers `Cmd` (also `Command`, `Meta`, `Super`; the Windows or Super key
on other platforms), `Ctrl` (`Control`), `Alt` (`Option`, `Opt`) and `Shift`, each at most once and in any case, then
one key. The key is a single printable character (`D`, `]`, `1`, `,`) or a name: `Space`, `Enter` (`Return`), `Tab`,
`Escape` (`Esc`), `Backspace`, `Delete`, `Insert`, `Up`, `Down`, `Left`, `Right`, `Home`, `End`, `PageUp`, `PageDown`,
`F1` to `F24`. `+` is not a key of the grammar (write `Shift+=`). The canonical spelling, which the editor writes, is
`Cmd+Ctrl+Alt+Shift+Key` in that modifier order with letters in upper case: `Cmd+Shift+D`.

**Bindability.** The terminal owns the plain keys, so a chord must hold `Cmd`, or at least two modifiers one of which is
`Ctrl` or `Alt`, or be a function key (`F1` to `F24`) alone or with `Shift`; the navigation keys and `Ctrl+Tab` also take a
single modifier (see below). `D`, `Shift+D`, `Ctrl+D`, `Alt+D` and `Escape` are refused; `Cmd+D`, `Ctrl+Alt+D`,
`Ctrl+Shift+PageDown` and `F6` are fine. `Ctrl+Tab` is the default of `tab.next`: while it is bound, a program never receives
it, as in other terminals with tabs; unbind `tab.next` to give it back to programs. `Alt+Tab` is refused. A function key types no character, but a program on the
alternate screen (htop, mc) reads function keys itself: while one is running, the page sends a function-key chord to it and does not
run the action, so a binding on a function key never takes a key from such a program (the palette is the way then).

**A chord is text with a platform meaning.** `Cmd` is the Command key on macOS and the Super (Windows) key elsewhere,
which the operating system usually keeps for itself, so no default on Windows or Linux uses it. A `settings.json`
written on one platform therefore carries that platform's chords: a copy of `keybindings` from a Mac would bind Super
chords on Windows. Copy the file between machines only after translating `Cmd` (the settings sync does the same: it does not copy
the `keybindings` overrides across platforms as they are).

**Resolution**, in this order:

1. An action id the build does not know is ignored, with a warning.
2. The empty string `""` unbinds a known action (no warning).
3. A chord that does not parse, or is not bindable, is ignored and the default stays (a warning names the reason).
4. Two overrides on one chord: the alphabetically earlier action id keeps it, the other keeps its default.
5. An override beats a default: the action that had the chord by default is unbound, with a warning.

Afterwards no chord belongs to two actions.

**AltGr.** On a layout with a third level (Swiss, German and others) AltGr types `@ \ | { } [ ] ~ €`. Windows reports it
as `Ctrl` and `Alt` held together, so while AltGr is held the page ignores both for key presses and for chords: the
characters are typed and a chord such as `Ctrl+Alt+7` can never be recorded from AltGr+7. A real `Ctrl+Alt` press
without AltGr is still a chord and reaches the program with both modifiers. On Windows the core backs the page up: with
`Ctrl` and `Alt` held and a typed character that is not the US-layout character of that physical key, both modifiers are
dropped. No Windows default uses `Ctrl+Alt` with a printable key.

**Copy and paste** are fixed shortcuts outside the table, like `Cmd+C` always was; no action can be bound to them, and
a chord that another action takes is that action's. Plain `Ctrl+C` is never a copy on any platform: it always reaches the
program (SIGINT).

| | macOS | Windows | Linux |
|---|---|---|---|
| copy the selection | `Cmd+C` | `Ctrl+Shift+C`, `Ctrl+Insert` | `Ctrl+Shift+C`, `Ctrl+Insert` |
| paste | `Cmd+V` (page chord and Edit menu) | `Ctrl+Shift+V`, `Shift+Insert`, `Ctrl+V` | `Ctrl+Shift+V`, `Shift+Insert` |

A paste chord is not swallowed by the page, on any platform: the web view pastes into the terminal input (on macOS the
Edit menu item Paste is a second route to the same event), and when no `paste` event comes within 100 ms, the page reads
the clipboard itself once and pastes that. The page reads it through the shell (`clipboard_text`: on macOS the system
pasteboard in process, bounded at 16 MiB; elsewhere the shell answers an error and the page uses the web view's own
clipboard), because the app's web view on macOS has no `navigator.clipboard`. A macOS version that asks before an app
reads the pasteboard may ask the first time that fallback runs; the web view's own `paste` event, which is the usual
route, never asks. Several lines still ask first, and a program that asked for bracketed paste gets it. In a text field
of the page (search, a name, the palette) none of these shortcuts is the page's: copy and paste are the field's own. While a dialog, a question, the palette or the phone's sheet is open, a paste does not reach the terminal behind it (a text field of that layer still takes it). This was tested in WebKit and Chromium and never in the built app.

**Images.** The terminal never writes an image. When the clipboard holds an image and no text, `Cmd+V` makes the core send
an empty bracketed paste (the start and the end of a bracketed paste with nothing between) to a program that asked for
bracketed paste, the cue that iTerm2 sends too, and that Claude Code on macOS answers by reading the image from the
clipboard itself (it shows an `[Image #1]` chip). A program that did not ask for bracketed paste, and a shell, see nothing.
Plain `Ctrl+V` is not a paste anywhere on macOS: it reaches the program as a key, and it is Claude Code's own image key
on macOS and Linux (`Alt+V` on Windows), so image paste works there without any help from the terminal. Windows and
Linux are not changed for the same reason: an empty clipboard read sends nothing there.

The defaults. Windows and Linux use `Ctrl+Shift` as the terminal convention that leaves plain `Ctrl+letter` to the
shell. Tab numbers are `Alt+Shift+digit` because `Ctrl+Alt` is AltGr on Windows; nothing uses `Ctrl+Shift+E`, which
GNOME's input method takes for emoji.

| Action id | macOS | Windows | Linux |
|---|---|---|---|
| `pane.split_right` | `Cmd+D` | `Ctrl+Shift+D` | `Ctrl+Shift+D` |
| `pane.split_down` | `Cmd+Shift+D` | `Ctrl+Shift+O` | `Ctrl+Shift+O` |
| `pane.close` | `Cmd+W` | `Ctrl+Shift+W` | `Ctrl+Shift+W` |
| `pane.focus_next` | `Cmd+]` | `Ctrl+Shift+]` | `Ctrl+Shift+]` |
| `pane.focus_prev` | `Cmd+[` | `Ctrl+Shift+[` | `Ctrl+Shift+[` |
| `tab.new` | `Cmd+T` | `Ctrl+Shift+T` | `Ctrl+Shift+T` |
| `tab.select_1` to `_9` | `Cmd+1` to `Cmd+9` | `Alt+Shift+1` to `Alt+Shift+9` | `Alt+Shift+1` to `Alt+Shift+9` |
| `workspace.new` | `Cmd+Shift+N` | `Ctrl+Shift+N` | `Ctrl+Shift+N` |
| `workspace.select_1` to `_9` | `Cmd+Alt+1` to `Cmd+Alt+9` | `Ctrl+Shift+1` to `Ctrl+Shift+9` | `Ctrl+Shift+1` to `Ctrl+Shift+9` |
| `palette.open` | `Cmd+K` | `Ctrl+Shift+P` | `Ctrl+Shift+P` |
| `search.open` | `Cmd+F` | `Ctrl+Shift+F` | `Ctrl+Shift+F` |
| `copy_mode.enter` | `Cmd+Shift+X` | `Ctrl+Shift+X` | `Ctrl+Shift+X` |
| `hints.open` | `Cmd+Shift+Space` | `Ctrl+Shift+Space` | `Ctrl+Shift+Space` |
| `history.open` | `Cmd+Shift+H` | `Ctrl+Shift+H` | `Ctrl+Shift+H` |
| `sidebar.toggle` | `Cmd+B` | `Ctrl+Shift+B` | `Ctrl+Shift+B` |
| `ai.open` | `Cmd+Shift+A` | `Ctrl+Shift+A` | `Ctrl+Shift+A` |
| `ai.explain_error` | `Cmd+Shift+Y` | `Ctrl+Shift+Y` | `Ctrl+Shift+Y` |
| `ai.command_from_description` | `Cmd+Shift+G` | `Ctrl+Shift+G` | `Ctrl+Shift+G` |
| `font.increase` | `Cmd+=` | `Ctrl+Shift+=` | `Ctrl+Shift+=` |
| `font.decrease` | `Cmd+-` | `Ctrl+Shift+-` | `Ctrl+Shift+-` |
| `font.reset` | `Cmd+0` | `Ctrl+Shift+0` | `Ctrl+Shift+0` |
| `settings.open` | `Cmd+,` | `Ctrl+Shift+,` | `Ctrl+Shift+,` |
| `tab.rename`, `pane.rename`, `workspace.rename` | none | none | none |
| `pane.swap_next`, `pane.move_next_tab`, `pane.move_prev_tab` | none | none | none |
| `pane.move_to_new_window`, `tab.move_to_new_window` | none | none | none |
| `tab.close`, `workspace.close` | none | none | none |
| `ai.new_chat` | none | none | none |
| `integration.context`, `integration.profiles` | none | none | none |
| `region.focus_next` | `F6` | `F6` | `F6` |
| `region.focus_prev` | `Shift+F6` | `Shift+F6` | `Shift+F6` |
| `bar.focus` | none | none | none |
| `tab.next` | `Ctrl+Tab` | `Ctrl+Tab` | `Ctrl+Tab` |
| `tab.prev` | `Ctrl+Shift+Tab` | `Ctrl+Shift+Tab` | `Ctrl+Shift+Tab` |

**The Settings button.** The `Settings…` button at the end of the status line runs the same action as `settings.open`, so the
dialog opens on a platform with no menu too, and its tooltip shows the chord bound to the action (or only `Settings` when none
is). It was tested in WebKit and Chromium against a mock core and was not run in the built app on Windows or Linux.

**The browser build.** A browser keeps some chords for itself and never hands them to a page: `Ctrl+W`, `Ctrl+T`, `Ctrl+N`,
`Ctrl+Tab`, `Ctrl+PageUp` and `Ctrl+PageDown`, and the same with `Shift` for `W`, `T`, `N` (close window, reopen tab,
private window) and `Tab`. The browser build therefore has its own column, which is the Linux column except for five rows.
Three take `Alt+Shift` and the same letter next to the tab numbers, and the two tab steps take `Alt+Shift` and the bracket
keys:

| Action id | Browser | Linux |
|---|---|---|
| `pane.close` | `Alt+Shift+W` | `Ctrl+Shift+W` |
| `tab.new` | `Alt+Shift+T` | `Ctrl+Shift+T` |
| `workspace.new` | `Alt+Shift+N` | `Ctrl+Shift+N` |
| `tab.next` | `Alt+Shift+]` | `Ctrl+Tab` |
| `tab.prev` | `Alt+Shift+[` | `Ctrl+Shift+Tab` |

**The bracket chords.** They are matched by the position of the key, not by what it types, so they are the same two keys on
every keyboard: the one right of `P` (previous) and the one right of that (next). On a Swiss German keyboard these are the
`ü` key and the `¨` key, on a German keyboard `ü` and `+`. `AltGr` is not `Alt`: on Windows and Linux with a Swiss German
keyboard, `AltGr` on these two keys still types `[` and `]`. What the chords cost:

- A shell or Emacs reads these two as `M-{` and `M-}` (in Emacs: backward and forward paragraph). In the browser build the
  page takes them, so a program in a pane does not receive them.
- On a Mac, `Option+Shift` on these keys types a character (`”` and `’` on a US keyboard, `ÿ` and `’` on a Swiss German
  one). Those cannot be typed that way while the actions hold the chords.

To get the keys back, move or unbind the two actions in the key binding editor (palette entry `Edit key bindings`), or in
`settings.json`, where the empty string unbinds:

```json
{
  "keybindings": {
    "tab.next": "Alt+Shift+PageDown",
    "tab.prev": ""
  }
}
```

Every chord of the browser column can be changed in the settings like any other, and a chord that a browser keeps is not
refused if you choose it yourself (the page may not receive it). The `keybindings` of a person who uses the browser belong to
the server's settings for that person and do not travel to a desktop, as they do not travel between the desktop platforms.

`region.focus_next` (`F6`) and `region.focus_prev` (`Shift+F6`) move the keyboard between the terminal and the window bar: from the
terminal to the first (or last) control of the bar, from the bar back to the terminal. `bar.focus` (the palette entry `Focus the bar`)
goes to the bar from anywhere and has no default chord. On a Mac laptop `F6` is `fn+F6` unless the system's function keys are
standard, and in a browser `F6` is also the browser's key for its address bar. See [design.md](design.md) section 6.1.

`integration.context` shows the sidebar and brings its Context section into view; `integration.profiles` opens the dialog of the
integration profiles. Neither has a default chord, so no chord of another action is taken; give one in the key binding editor if
you want it. The views of Kubernetes, Talos, Azure and GAM and their terminals that need no argument are in the command palette
(for example `Kubernetes: Pods`), one entry for each, and they open in a new tab.

`ai.open` shows the AI chat: it focuses the chat pane of the shown tab when there is one, and otherwise opens a new chat as
a pane to the right of the focused pane. `ai.new_chat` always starts a new conversation in a new pane. Both are also in the
command palette (`AI chat`, `New AI chat`), and the title bar's `✦ AI` button does what `ai.open` does.

`ai.explain_error` opens the AI chat where you are (the chat pane of the tab, the sidebar column when it is shown, else a new
pane), writes a fixed message into the composer and opens the context card for the pane you were working in with one item
chosen: your selection when the pane shows one, else the last command and its output where the shell hook marks command output
(see [Command marks](#command-marks)), else the visible screen. It shares nothing and sends nothing: you still see the item and
press Send, and it needs a terminal pane. `ai.command_from_description` opens the chat and writes the start of a message that
asks for one command; you finish the sentence and press Send, and no terminal content goes with it. A code block of one clean
line in a reply has the button `Insert at prompt`, which puts the line at the prompt of the pane the chat acts for the way the
history does and never runs it. `Y` stands for why and `G` for generate; `Ctrl+Shift+E` stays unused.

The line-editing actions send fixed bytes to the shell's line editor (`edit.word_back` and `edit.word_forward` send
`ESC b` and `ESC f`, `edit.line_start` and `edit.line_end` send `Ctrl+A` and `Ctrl+E`, `edit.delete_word_back` sends
`ESC DEL`, `edit.delete_to_line_start` sends `Ctrl+U`). Each platform has its own standard as the default, and every
chord can be changed or unbound like any other. They apply only while the shell's line editor reads the keys: a program
on the alternate screen (vim, less, htop) gets the key itself, and so does a program that asked for the Kitty keyboard
protocol on the normal screen (fish 4, for example), which gets the key encoded by that protocol. When the program turns
the protocol off again, the chords send their bytes again. The Kitty case is covered by tests of the engine and of the
page; it was not tried with a real fish 4 on screen. `edit.line_start` and `edit.line_end` are the exception to "they apply
only while the shell's line editor reads the keys": when the program reads its keys they send `Home` and `End` as keys
through the key encoder, with no modifier, so `Cmd+Left` and `Cmd+Right` still go to the start and the end of the line in a
program that understands those keys. A chord you bind to the two actions does the same, and so does their entry in the
command palette. No other `Cmd` chord is sent to a program. The alternate screen and the Kitty flags are covered by page tests
in WebKit and Chromium; this was not tried with a real vim, a real Claude Code or a real fish 4. Windows has no default for any of the six: PowerShell (PSReadLine)
and `cmd` bind `Ctrl+Left`, `Ctrl+Right`, `Ctrl+Backspace`, `Home` and `End` themselves.

| Action id | macOS | Windows | Linux |
|---|---|---|---|
| `edit.word_back` | `Alt+Left` | none | `Ctrl+Left` |
| `edit.word_forward` | `Alt+Right` | none | `Ctrl+Right` |
| `edit.line_start` | `Cmd+Left` | none | none: `Home` already reaches the shell |
| `edit.line_end` | `Cmd+Right` | none | none: `End` already reaches the shell |
| `edit.delete_word_back` | `Alt+Backspace` | none | `Ctrl+Backspace` |
| `edit.delete_to_line_start` | `Cmd+Backspace` | none | none |

A single `Alt` or `Ctrl` is bindable on the navigation keys (`Left`, `Right`, `Up`, `Down`, `Home`, `End`,
`Backspace`, `Delete`) and nowhere else, so `Option+7` on a Swiss layout still types its character. The one other chord
with a single modifier is `Ctrl+Tab`, which types no character.

The three rename actions start the in-place editor on the shown tab, the focused pane and the shown workspace; a double
click on a tab, a pane header or a workspace chip does the same. A name is cut to 128 characters, loses control
characters and blanks at both ends, and the empty name gives the automatic one back (`shell`, the program's title,
`ws N`). Names of panes are kept in `layout.json` (`pane_names`); tabs and workspaces keep theirs in their own entry.

`tab.next` and `tab.prev` (palette entries `Next tab` and `Previous tab`) show the next and the previous tab of the shown
workspace in the order of the tab strip, from the last to the first and back. Other workspaces stay as they are, with one
tab nothing happens, and a held chord keeps stepping. Tried: the tests of the core and the host, Playwright in WebKit and
Chromium against a stand-in core, and the browser build against a real server with a US keyboard. Not tried: the built
app, so it is not known whether its web views (macOS, WebView2 on Windows, WebKitGTK on Linux) hand `Ctrl+Tab` to the
page; and no physical Swiss German, German or French keyboard.

A pane is dragged by its header onto another pane: on the outer quarter of a side it splits that pane there, on the
middle the two swap places; onto a tab it moves into that tab; onto a workspace chip it moves into that workspace, next
to the focus pane of that workspace's shown tab (the shown workspace's own chip is no target). A tab is dragged to
another place in the strip, or onto a workspace chip to move into that workspace. Escape, or a drop on nothing, cancels. The pane keeps its shell, its
scrollback and its name; the core refuses a move that would pass the pane or depth limits and changes nothing. Without
the mouse: `pane.swap_next` swaps the focused pane with the next one of the tab, `pane.move_next_tab` and
`pane.move_prev_tab` move it into the next or previous tab (all three are unbound by default).

Several windows: a pane or a tab dragged out of the window, and released at least 24 px beyond its edge, becomes a
window of its own (the pointer decides where it opens); a release only just over the edge cancels. Released over
another window of holzWave it moves into that window instead: onto the side or the middle of a pane (split or swap), onto
a tab (next to that tab's pane), onto the free part of the tab strip (as a tab of its own), or onto a workspace chip (into
that workspace; a tab goes into the workspace of the chip it is over, and into the shown one anywhere else in the
window). While you drag outside the window the other window shows the outline of the zone the pointer is over, live
(a tab is outlined as the tab strip, or the chip it is over); it goes when the pointer leaves that window or comes back,
on Escape and on the release, and nothing moves before the release. A release over no drop zone changes nothing. Without the mouse: `pane.move_to_new_window` gives the focused
pane, and `tab.move_to_new_window` the shown tab, a window beside this one (both unbound by default). The pane or tab
keeps its shell, its scrollback and its name; a pane or tab that is alone in its window cannot be torn off, and moving
the last pane out of a window closes that window. A tear-off that is refused (a lone pane or tab, no window to be had)
leaves everything where it is and says why in the status line for a few seconds.

A pane header also has `⋯` (named Pane actions) before its ×. It opens a menu of the pane's actions with their keys: split right and down, rename, move to the next or the previous tab (dim when the workspace has one tab), move to a new window, and close (a pane of a server session says detach instead). The arrow keys, `Home` and `End` move in it, `Enter` chooses and `Escape` closes it. The browser build does not list the move to a new window. It was tested in WebKit and Chromium and never in the built app on Windows or Linux.

Every tab, workspace chip and pane header has a × at its right end, always visible, that closes it after a question: the
name of what closes, how many shells end with it, and, when it is everything in the window, that the window closes (or
holzWave quits, when it is the only window). Enter or `Close` confirms, Escape or `Cancel` keeps everything, and no key
of the question reaches the terminal. Closing a tab or workspace ends the shells of all its panes and nothing else. The
actions that close a tab or a workspace ask the same question: `tab.close` and `workspace.close` (both unbound by
default, also in the palette) close the shown tab or workspace after it, and a key bound to them asks too, because they
end every shell of the group. Only `pane.close` (`Cmd+W`) closes at once, because it ends one shell. In every case the last pane of the last window cannot be removed: closing it ends the app and the layout on disk
stays as it was, so the next start has it all back.

Actions without a chord in the table (`keybindings.open`, the theme entries of the palette) are reached from the
palette and the dialogs and can be bound by adding them to the table in a later version.

## `connections.json`

The saved connections, one object per connection. **No password or passphrase is in this file**: those are in the
operating system's keychain under the service `ch.holzcloud.holzwave` and the account `ssh:<id>`. A saved secret is
used only for the host, port, user, jump hosts and login method it was saved for, which `secret_targets.json` holds;
after a change of one of them the connection asks you to save it again. The keychain entry `targets:recorded` holds no
secret and says that the record was made, so removing the file does not make it again from a changed list.

```json
{
  "version": 1,
  "items": [
    { "id": "talos", "name": "Talos", "kind": "ssh", "host": "10.0.4.12", "port": 22, "user": "holz",
      "auth": "key", "key_path": "~/.ssh/id_ed25519", "jump": "bastion", "startup": "tmux attach -t main",
      "reconnect_attempts": 5, "reconnect_delay_secs": 3, "wsh": true }
  ]
}
```

| Field | Meaning |
|---|---|
| `id` | 1 to 64 characters of `a-z`, `0-9`, `-`, `_`; the key of the keychain entry |
| `kind` | `ssh`, `wsl` (a distribution, Windows) or `docker` (a running container) |
| `host` | SSH host or address; WSL distribution; Docker container. No blanks, no leading dash. Like `user`, no character that hides text or changes its direction; `startup`, `shell` and `key_path` take no direction override, embedding or isolate |
| `auth` | `key` (file at `key_path`, `~/` is the home directory; the passphrase, if any, is in the keychain), `password`, `agent` or `interactive`. `agent`: the person's ssh-agent signs the login (`SSH_AUTH_SOCK` on Linux and macOS, the OpenSSH agent pipe on Windows). The private key never enters holzWave, nothing is stored in the keychain, and agent forwarding is never offered to the host. `key_path` may then name a public key file that picks one of the agent's keys; with it empty the agent's keys are offered in the order the agent lists them, at most five, certificates skipped. It is never a fallback: a connection uses the login it names. `interactive`: the server asks the questions (a one-time code, a password prompt of PAM, a token's challenge) and the person answers them in a dialog each time a pane or a file browser connects; nothing is stored, not in the keychain and not in a file, and a connection of this kind cannot carry a saved password. At most three rounds of questions, five questions in a round and 120 s for each answer; a monitor or a command never asks (it says that the connection asks for a login code and that a pane must be opened on it first), only a pane or a file browser does. On Windows a key file (also the public one of an agent login) on a network share is not read unless it lies under the home directory |
| `jump` | the `id` of another SSH connection to go through first (at most 3 deep, no loops) |
| `startup` | a line typed into the shell once it runs |
| `reconnect_attempts`, `reconnect_delay_secs` | how often and how fast a lost connection is made again; 0 attempts does not reconnect |
| `shell` | Docker only: the shell to start, one program name without arguments, no leading dash; empty is `sh` |
| `wsh` | SSH only. `true` allows the `wsh` tunnel on this connection: a program on the host can open files and rename the pane through it, and never use the AI or approve anything. Default `false`, and then it is left out of the file; WSL and Docker connections with it are dropped on load |

A connection that does not validate is dropped when the file is loaded, with a note in the log, and the original is kept
as `connections.json.bad`. A file holds at most 256 connections; of a longer one the first 256 are loaded.

A host key is checked against holzWave's `known_hosts` and then against your own `~/.ssh/known_hosts` (and
`known_hosts2`), which holzWave reads and never writes, so a key you verified with `ssh` needs no question. Hashed names,
patterns and `[host]:port` entries count. A key in neither is shown to the person, with its type and SHA-256 fingerprint,
when a pane or a file browser connects, and is written to holzWave's file only after a yes; a no, or 120 s without an
answer, ends the connection. A monitor or a command never asks and never learns a key. A key that **differs** from a
known one of the same kind, in either file, is always refused without a question, also when the other file has it (an
older version learned first keys without asking); the pane names the file and the line of the known key and the
fingerprint of the new one, and when the host's owner confirms that fingerprint you delete that line yourself. A key your
file marks `@revoked` is always refused too. A known hosts
file that exists and cannot be read (yours too, and one larger than 4 MiB), or a file of holzWave's the new key cannot be
written to, refuses the connection. `/etc/ssh/ssh_known_hosts` and a `UserKnownHostsFile` set in `~/.ssh/config` are not
read.

A WSL connection is kept in the file and in the sync on every OS, so one made on Windows is still there on a Mac, but it
opens on Windows only: elsewhere opening it is refused with "WSL connections open on Windows only." and the palette does
not list it.

## `session.json`

What is restored on the next start, kept apart from `layout.json` because a window position and a directory name do
not belong on another machine. Everything in it is a hint: a damaged file costs the hint and never the start.

```json
{
  "version": 3,
  "window": { "x": 120, "y": 80, "width": 1000, "height": 640, "maximized": false },
  "cwds": { "3": "/Users/me/src/holzWave" },
  "seen_version": "0.0.2"
}
```

- `window` is in physical pixels. The position is restored only when at least 100 by 50 pixels of the window lie on a
  monitor that is connected now; otherwise the window system places it. A maximised window keeps the geometry it had
  before. Size 200 to 16384, position -32768 to 32768 (clamped).
- `cwds` maps a pane id to its working directory, from the shell's own report (OSC 7). A directory is used only while
  it is still an absolute path to an existing directory; it is only ever the working directory argument of a spawn.
  Stored paths are absolute, at most 4096 bytes and free of control characters; at most 256 are kept, and the
  directories of panes that no longer exist are dropped on save.
- A pane made by a split or a new tab inherits the directory of the pane it came from, unless that pane runs a saved
  connection: its directory is one of the other computer.
- `seen_version` is the newest version whose release notes this device has seen. It is written when the What's new window
  closes, or at the first start of a new install, which has nothing to show; it is never lowered. It lives here and not
  in `settings.json` because it is machine-local and never synced: a second computer has seen nothing, so it shows its
  own notes once. A value that is not a version (text such as `0.0.2` or `0.0.2-beta1`, at most 32 bytes) is dropped
  with a note and the rest of the file is kept. The file is version 3 while a seen version is stored; a file without
  one is version 1, or version 2 with the frames of more than one window, and is what an earlier build wrote. An
  earlier build reads a version 3 file as repaired and drops the key, so after such a downgrade the next start of this
  version stores the app version and shows nothing. The browser build has no session file: it keeps the value in the
  local storage of the browser under `holzwave.whatsNewSeen`, one per browser profile and device, with the same rules (it
  is never lowered, and a value that is not a version, or longer than 32 characters, is ignored). Clearing the site's data
  counts as nothing stored: the next start stores the app version and shows nothing.

<!-- example: session.json -->
```json
{
  "version": 3,
  "window": { "x": 120, "y": 80, "width": 1000, "height": 640, "maximized": false },
  "cwds": { "3": "/Users/me/src/holzWave" },
  "seen_version": "0.0.2"
}
```

## `local_network.json`

Written on macOS 15 or later only, and only when you answer the notice about the local network. macOS lets you switch,
per app, the access to computers on your local network (SSH hosts, AI servers such as Ollama or LM Studio on other
computers, a Nextcloud for sync), and it shows its own question the first time an app tries. holzWave shows its own notice
first, once per computer, and the file keeps what you chose. Windows and Linux never write it.

```json
{
  "version": 1,
  "choice": "requested"
}
```

- `choice` is one of three words. `unasked` is the state of a computer where the notice was not answered yet (it is also
  what a missing file means). `requested` means you chose **Allow**: from then on holzWave may touch the local network, which
  is what makes macOS show its question, and the Settings row reads the answer. `declined` means you chose **Not now**,
  pressed Escape or clicked outside the notice.
- **Shown once per computer.** Nothing asks again by itself, not at a later start and not after an update. The way back is
  the **Allow** button of the row `Local network` in the Settings, which is offered while the state reads `not asked yet`.
  To see the notice itself again, quit holzWave and delete `local_network.json`. A `declined` never replaces a `requested`.
- **Machine-local, and not a setting.** The file is not part of `settings.json` and is never synced. `settings.json` travels
  to every computer, and a second Mac must not inherit "already asked": its first status read would then raise the macOS
  question with no notice.
- A damaged file costs the choice (it reads `unasked`) and never the start: text that is not JSON, a choice that is not one of
  the three words, or a file over 4 KiB is replaced by the default and the original bytes are kept as
  `local_network.json.bad`. An unknown key is ignored.
- macOS holds the real permission. This file records only that holzWave has asked you; to change the permission itself use
  **System Settings > Privacy & Security > Local Network**, which the row opens for you.

<!-- example: local_network.json -->
```json
{
  "version": 1,
  "choice": "requested"
}
```

## `host_shell.json`

Read and written inside a Flatpak only. A Flatpak runs holzWave in a sandbox, and a terminal in a sandbox sees none of your
own tools. With **Host shell** switched on in the Settings, a new local pane starts on this computer through
`flatpak-spawn --host`, with your rights and outside the sandbox. It is off until you turn it on, and the file keeps what you
chose. macOS, Windows, a Linux session that is not a Flatpak and the browser build never read or write it.

```json
{
  "version": 1,
  "host_shell": true
}
```

- `host_shell` is a JSON boolean. Only the exact value `true` turns the host shell on; `false`, a missing key, a string such
  as `"true"`, a number and `null` all mean off. A missing file means off.
- **Panes that are already open keep running where they started.** A change reaches the panes started afterwards. A saved
  SSH connection starts no local shell and is not affected.
- **Machine-local, and not a setting.** The file is not part of `settings.json` and is never synced, and the sync refuses it
  by name. `settings.json` travels to every computer, and a second computer must not inherit a way out of the sandbox.
- **The file cannot grant the permission.** Running commands on the host needs the Flatpak's permission to talk to
  `org.freedesktop.Flatpak`, which is fixed in the manifest when the Flatpak is built. holzWave reads it from the sandbox's own
  `/.flatpak-info`. When it is missing (a Flatpak tool revoked it, or the build never had it) the Settings say `not available`,
  every pane starts in the sandbox whatever this file says, and the setting cannot be changed.
- A damaged file costs the choice (it reads off) and never the start: text that is not JSON, a value that is not a boolean, a
  version this build does not know, or a file over 4 KiB is replaced by the default and the original bytes are kept as
  `host_shell.json.bad`. An unknown key is ignored.
- Not run: no Flatpak has been started on a desktop for this file, so the permission check is tested with sample text only.

<!-- example: host_shell.json -->
```json
{
  "version": 1,
  "host_shell": true
}
```

## `window_frame.json`

Read and written on Windows and Linux only. On those two systems holzWave can draw its own bar as the window bar, with the
three window buttons in it, or leave the system's title bar above the page. The file keeps two choices you make in the
Settings, in the group **Window frame**. macOS, Android and the browser build never read or write it.

```json
{
  "version": 1,
  "window_frame": "auto",
  "window_buttons": "auto"
}
```

- `window_frame` is one of three words. `auto` follows the system and draws holzWave's own bar as the window bar, and on Linux
  that includes a Wayland session. `own` draws the own bar whatever the system says. `system` keeps the system's title bar
  above holzWave's bar and draws no window buttons of its own.
- `window_buttons` is one of three words and matters on Linux only (Windows buttons are always flat). `auto` follows the
  desktop: round on GNOME, flat on every other desktop. `flat` and `round` choose the style whatever the desktop is.
- Only an exact lowercase word counts. A different case, a number, `null`, a missing key or any other text reads as `auto`
  for that key alone, so a bad `window_frame` does not cost a good `window_buttons`. A missing file means `auto` for both.
- **A change applies after the next start.** A window cannot change its frame while it is open, so holzWave builds its windows
  from the file when it starts, and the Settings say `Applies after the next start.` while the file and the open windows
  differ.
- **Machine-local, and not a setting.** The file is not part of `settings.json` and is never synced, and the sync refuses it
  by name. `settings.json` travels to every computer; the round buttons of a GNOME computer must not reach another desktop,
  and a choice made to get a movable window must not reach a computer where the window works.
- A damaged file costs the choice and never the start: text that is not JSON, a version this build does not know, a word
  outside its table or a file over 4 KiB reads as `auto`, and the original bytes are kept as `window_frame.json.bad`. An
  unknown key is ignored.
- **If the window cannot be moved or resized**, you can get the system's own title bar back by hand: close the window with the
  keyboard (`Alt+F4` on Windows and most Linux desktops, or your desktop's own shortcut), set `"window_frame": "system"` in
  this file with any editor, and start holzWave again. Deleting the file has the same effect as `auto`, which is the own
  frame, so edit it to `system` instead of deleting it.
- Not run: the own frame has never been seen on a real Windows or Linux window. Whether a Wayland session can move and resize
  such a window is unknown, and this file is tested with scratch directories and sample text only.

<!-- example: window_frame.json -->
```json
{
  "version": 1,
  "window_frame": "system",
  "window_buttons": "round"
}
```

## `layout.json`

Workspaces, tabs and the split tree of each tab, with ratios in 0.1 to 0.9. The app owns it; it is not meant for hand
editing, but it is plain JSON and a damaged one is repaired rather than trusted:

- an unusable text (not JSON, not a layout, nothing left after repair) gives a fresh one-pane layout and a `.bad` copy
  of the original;
- a usable text with defects is repaired and the original is kept as `.bad`: a repeated workspace, tab, pane or split id
  drops the later one, a workspace without tabs goes, an active index or a focus that points nowhere is moved to a
  pane or tab that exists, a ratio outside 0.1 to 0.9 is clamped, the id counter is raised above every id in use, and
  names and titles lose control characters and are cut to 128 characters;
- limits: 64 panes per tab, 256 panes in all, a split nesting of 32, ids below 2^53 (the page receives them as JSON
  numbers);
- a file of another version (a `version` other than the `2` of a list of windows) is read as far as this build can, and the
  original is kept as `.bad`;
- a file over 1 MiB is moved to `layout.json.bad` unread.

The file itself holds the layout only. In the sync it travels as a *layout unit*, together with the part of
`pane_connections.json` and `pane_blocks.json` that makes sense on another computer; adopting a unit replaces both pane
files here and keeps the old ones in `sync-conflicts/` (see [sync.md](sync.md)).

<!-- example: layout.json -->
```json
{
  "workspaces": [
    {
      "id": 1,
      "name": "main",
      "tabs": [
        {
          "id": 2,
          "title": "shell",
          "root": {
            "Split": {
              "id": 5,
              "axis": "Row",
              "ratio": 0.5,
              "a": { "Pane": 3 },
              "b": { "Pane": 4 }
            }
          },
          "focus": 3
        }
      ],
      "active": 0
    }
  ],
  "active": 0,
  "next_id": 6
}
```

`axis` is `"Row"` for two panes side by side and `"Column"` for two panes on top of each other.

## Accessibility

What follows the operating system, and what is yours to set. The rules of the look are in
[design.md](design.md) section 5.

| Preference | Follows the OS through | Setting | Notes |
|---|---|---|---|
| Reduced motion | the `prefers-reduced-motion` media query | `motion`: `system`, `reduce`, `full` | removes every chrome transition and switches the two grid effects below off, whatever their own settings say |
| Increased contrast | `prefers-contrast: more` and `forced-colors` | `contrast`: `system`, `normal`, `high` | 2 px focus line, hairlines and dim text use the stronger tokens (`ink_3`, `ink_2`); under forced colours the chrome uses system colours |
| Cursor blink | the reduced-motion preference; there is no OS signal of its own | `cursor_blink`: `system`, `on`, `off` | only a cursor the program asked to blink does; with `system` it stops under reduced motion |
| Smooth scrolling and cursor trail | the reduced-motion preference; there is no OS signal of their own | `smooth_scroll`, `cursor_trail`: `false`, `true` | off by default; each is drawn only while reduced motion is not in effect, and `motion: "full"` allows them although the OS asks to reduce |
| UI font size | Windows: the `TextScaleFactor` registry value of the Text size setting, read through `reg.exe`; Linux: the GNOME `text-scaling-factor` key, read through `gsettings`; macOS: **nothing**, it has no such signal | `ui_scale` (75 to 200 %) and `font_size` (8 to 40) | the chrome's size is `ui_scale` times the OS factor (100 to 300 %), held to 75 to 300 %; only the chrome follows, the terminal text stays at `font_size`; read at start and when the window gains focus, so a change arrives without a restart; a source that cannot be read counts as 100 % |

An explicit setting beats the OS in both directions: `motion: "full"` keeps transitions although the OS asks to reduce
them, `contrast: "normal"` ignores the OS preference, `cursor_blink: "on"` blinks under reduced motion. The OS
preferences are followed while the app runs, without a restart. Whether macOS's Reduce motion and Increase contrast
reach the web view has not been checked.

## Android

What Android adds, as built. It was run on arm64 emulators only and never on a phone or a tablet, so the places below are what the
emulator images showed ([build-android.md](build-android.md)); what only a phone shows is untested. The files of the table above
are written to the data directory of the app as on the other platforms; on the emulator images that directory was
`/data/user/0/ch.holzcloud.holzwave/` (`ch.holzcloud.holzwave.debug` for a debug build). Android adds:

| Path in the data directory | Holds | Notes |
|---|---|---|
| `vault.bin` | the secret store: saved SSH passwords and key passphrases, the sync password and passphrase, the AI provider keys | one file of ciphertext (XChaCha20-Poly1305 under a data key that the Android Keystore wraps); machine-local; no secret is in any other file. The shell runs as the same user and can read it, and it holds ciphertext only |
| `home/` | the start folder of every local shell and its `HOME`, mode 0700 | `~/` in a saved path means this folder on Android; the app's own files are beside it and not inside it |
| `home/handover/` | the files copied in through the system's document dialog, mode 0600 | a clean name that is never an existing file's; a copy out reads a regular file inside `home/` only |

The cache folder of the app is the shell's `TMPDIR`. A backup of the data directory is switched off (the cloud backup and the transfer
to another phone take none of it).

Three values are Android's own and are **not** keys of `settings.json`:

- **Protect secrets with the screen lock** (the switch in the `Security` group of the Settings dialog, Android only, after
  Accessibility). It is on by default when the device has a screen lock. It is stored in the vault file itself, as the protection
  of the file (`auth` or `plain`, one byte in its header), together with the requirement of the Keystore key that wraps the data key. It is
  not a setting and no settings command can change it: the page calls the vault's own command, and turning it off asks first. It does
  not travel with the sync and is not part of any file of the table above. A device with no screen lock keeps the store in `plain`
  mode and the page says so in a notice.
- **The UI scale of this device.** A pinch with two fingers on a phone or a tablet layout changes the size of the interface in steps of 5
  percent from 75 to 200. The value is the plain decimal text (`125`) under the key `hw.deviceScale` in the page's own storage
  (`localStorage` of the web view), never in `settings.json` and never synced, so a pinch on a phone cannot resize a desktop. While it
  exists it replaces the shared `ui_scale` on this device and only on the phone and tablet layouts (a desktop ignores it), and the
  terminal's font becomes `font_size` times that scale divided by 100, rounded and held to the range of `font_size` (8 to 40). Changing the
  UI scale in the Settings dialog on this device removes the stored value, so the shared setting applies again. A value that is not a
  multiple of 5 from 75 to 200 as plain digits is ignored. Clearing the app's data removes it.
- **The key row and a hardware keyboard.** The row `esc tab ctrl alt up down` has no setting. It is drawn on a phone or a tablet layout
  while the terminal has the focus and the keys come from the on-screen keyboard. A key that an on-screen keyboard does not have (`Esc`,
  `Tab`, an arrow, `Home`, `End`, `Page Up`, `Page Down`, `Insert`, `Delete`, `F1` to `F24`) or a key that types one character with a
  key code counts as a hardware keyboard and hides the row; a key of the on-screen keyboard (key code 229, or a composition) brings it
  back. It starts as no hardware keyboard. The rule is held by unit tests; no emulator could trigger it, so it is untried with a real
  keyboard.

## Privacy

holzWave has no telemetry, and it has no account with its publisher. A holzWave server that you run or choose has
accounts of its own, which are kept on that server. holzWave opens a network connection only when you ask for one:

- an SSH connection you start;
- the sync you set up, to your Nextcloud or WebDAV folder or to the holzWave server you signed in to;
- a link you click (handed to the platform's opener, `open`, `xdg-open` or `explorer`, for `http`, `https` and `mailto`
  links, and the file manager reveal of a path);
- if you set up a provider, the message you send to it;
- a holzWave server you sign in to, for sync and remote sessions. What a sign-in as a device sends is listed in the
  [privacy statement](../PRIVACY.md#when-holzwave-connects).

There is no update check, no crash report and no usage counter. Opening the app, a chat, the providers dialog or a pane
makes no request as long as you have saved no connection, set up no sync and signed in to no server. After that, some
connections are opened without a separate command to connect:

- a pane of a saved SSH connection, also a file browser or the system monitor on one, connects when it starts, so it does
  so again when the app restores it;
- a sync you set up runs shortly after the app starts and then every five minutes;
- a server you signed in to is asked when you open the Connections view, or the sync popover with that server as the
  target, and by a pane that shows one of its sessions, a restored one too.

A name lookup of a provider that is given by a host name happens only when you press a control that needs its
destination.

That claim is a test, not a promise: `core/tests/project_policy.rs` fails when

- a workspace crate or the app package gains a dependency that the test does not list;
- the dependency closure of the app contains a telemetry or HTTP client crate that is not a named exception;
- first-party Rust or page sources use a network API or an absolute URL;
- the page policy allows a remote origin, or an updater or a CI workflow appears.

The AI chat has tests of its own for the same claim: a send that nobody approved leaves nothing.
`core/tests/ai_egress.rs` counts the connections of an idle service (zero) and searches everything a provider receives
for planted secrets.

Two honest exceptions are named in the test, both for the crate `reqwest`. The Tauri 3 alpha links it for a dev-server
proxy that a desktop build never starts (the app sets no `devUrl`). `holzwave-core` links it for the AI chat client in
`core/src/ai/http.rs`, the only first-party file allowed to name it, which uses rustls with the platform's certificate
verifier; building that client opens no connection.

**The AI chat.** What leaves your computer is the text you type, the context you ticked (a pane has to be shared
first) and the results of the tool calls you allowed on their own cards, and nothing else. Terminal content leaves
only after you share that pane: every send shows chips with exactly what goes out, the page never holds the text of a
chip, and secrets of known shapes are replaced by a marker before the preview. That is best effort and no guarantee: a
secret in another form can still be sent. A pane is shared once, and the sharing ends when you change the provider,
the model, the interface or the address, and when the pane or the chat closes. The output of a tool goes only to the provider, model and address
that got it when it ran; a later request to another one holds a fixed phrase in its place. `ai_local_context` decides whether a provider on this
computer, or the Apple model, asks the same way (`ask`, the default) or not (`auto`), and `ai_local_only` refuses
every destination that leaves the computer. Provider keys are in the operating system keychain only, are never shown
again, are bound to the address they were saved for and are never synced. `ai.json` holds the providers without keys.
`chats/` holds one file per chat, readable by you only, with terminal context stored as a marker unless
`ai_persist_context` is on (then the cleaned text is stored; turning it off while the app runs removes it from existing
chats and deletes the set-aside copies, `<id>.json.bad`, of damaged chats, which cannot be read and could still hold
it; nothing else deletes such a copy except deleting its chat). Neither
is synced. The answer of a model is untrusted text and never runs, and every tool action needs your approval on its
own card. holzWave asks OpenAI not to store a request (`store: false`) and OpenRouter not to collect it
(`data_collection: deny`) and cannot promise more: what a provider keeps is that provider's own policy.

**The integrations.** The integrations start your own `kubectl`, `talosctl`, `az` and GAM7 on this computer, with an argument
list, never through a shell, and only when you open a block, run a palette entry or have the Context section or a status
segment shown; a hidden window starts none. They make no connection of their own: the tools do, and what a tool sends is that
tool's own business, except that the runs holzWave starts set `AZURE_CORE_COLLECT_TELEMETRY=false` for Azure CLI (your own use of
`az` in a terminal is not touched). Secret variables of a profile are kept in the operating system keychain and are given only to
the tool that is started for it; the environment of a running tool can be read by another process of your account (for example
with `ps eww`) while it runs. holzWave never imports a kubeconfig, a talosconfig or a tool's token file, and a credential plugin
of a tool may refresh a token in your kubeconfig by itself. A shell start file that exports `KUBECONFIG` replaces the overlay of
a Kubernetes shell pane. Nothing that a tool prints is sent anywhere, and the AI chat has no integration tool. The Flatpak build
does not run the integrations, and the mobile apps do not have them. They are built and tested against fake tools and recorded
fixtures and have not been run against a real cluster, a real Talos, Azure or GAM account, or on Windows and Linux hardware.

## `sync.json` and `sync_state.json`

`sync.json` is `{"endpoint": "...", "user": "...", "transport": "webdav"}`: the folder address and the account of the
encrypted sync. `transport` is `webdav` (also what a file without the member means) or `server`, the holzWave server this device
is signed in to; then `endpoint` is the address of that server and `user` is empty. The app password and the passphrase are in
the keychain (`sync:password`, `sync:passphrase`), never here; the server transport needs only the passphrase. `sync_state.json` is
the device's random id, the target (the SHA-256 of the target's identity and of the salt of its folder's `meta.json`, so a
record of another folder, such as another account on the same server, is dropped before a run) and, per synced file, what the
last run left behind (the counter, the ETag, the SHA-256 of the content and the SHA-256 of the encrypted blob). A theme or widget file name (without `.json`) may be 112 characters for a theme and 111 for a widget at most, letters, digits, `-` and `_`; a longer one is not synced and the sync says so (see [sync.md](sync.md)). `sync-incoming/`
holds the downloads of the files the running app owns (`layout.json`, `settings.json`, `connections.json`) until the next
start; themes, widgets and notes are moved into place right after the run, and `sync-conflicts/` holds the local versions
that lost a conflict, were replaced by a download (among them the two pane files a downloaded layout replaced) or were
removed because another computer deleted the theme or widget. See [sync.md](sync.md).

## `history.db`

The command history (SQLite, in the app data folder, readable by the user only, deleted rows are overwritten and the
journal beside the file is emptied after a removal). Commands
arrive from the shell through `wsh`: add `eval "$(wsh init bash)"` to `~/.bashrc`, `eval "$(wsh init zsh)"` to `~/.zshrc`
or `wsh init fish | source` to `~/.config/fish/config.fish`. The hook does nothing outside a holzWave pane and never makes
the prompt wait. The `bash` hook starts counting at its first prompt: what the history file held when the shell started is
not reported again. A command is **not** written down when it starts with a space (the shells' own "do not remember"
convention), is typed in a `fish` in private mode, holds control characters other than a tab or is over 4096 bytes, or contains `password`, `passwd`, `secret`,
`token`, `api_key`, `api-key`, `apikey`, `authorization`, `bearer ` or `sshpass` (in any case). That filter is best effort
and no guarantee: a secret typed in another form is kept, so use a leading space for such a line, and `Clear all` or
`Shift+Delete` in the history dialog forgets. When more than 100,000 uses are kept, the oldest are dropped (a tenth at
least); this is checked when holzWave starts and from time to time as commands come in.

**`^R`.** Plain `Ctrl+R` stays with the shell: nothing binds it unless you ask. `wsh init <shell> --ctrl-r` is an opt-in
addition that also binds `Ctrl+R` to open the history dialog of holzWave, the same one as `Cmd+Shift+H`. Put
`eval "$(wsh init bash --ctrl-r)"` in `~/.bashrc`, `eval "$(wsh init zsh --ctrl-r)"` in `~/.zshrc`,
`wsh init fish --ctrl-r | source` in `~/.config/fish/config.fish`, or, in PowerShell,
`wsh init powershell --ctrl-r | Out-String | Invoke-Expression` in `$PROFILE`, instead of the line without the flag (the
text with the flag holds the history hook first, so one line is enough; PowerShell needs no hook text, because holzWave
starts its own). It takes a new shell, or loading the line again.

The binding binds only `Ctrl+R` (in the emacs and the vi insert mode of the shell). When you press it, the shell asks
holzWave in the background, so the prompt never waits, and the dialog opens for the pane you are typing in: it opens only
for the pane that has the focus in its window, and a request from another pane is refused. A pick goes onto the prompt of
that pane and is never run. The half-typed line, the prompt and the exit status of the last command are kept, nothing
else is bound, and outside a holzWave pane nothing happens: the shell's own reverse search answers `Ctrl+R` and the rest
of your rc file keeps running.

The binding covers `bash` 4.0 or newer (the `bash` 3.2 that macOS ships gets no binding and keeps its own search), `zsh`,
`fish` and PowerShell with PSReadLine. Another tool that binds `Ctrl+R` (the key bindings of a fuzzy finder, a history tool)
wins or loses by the order of the lines in your rc file: the line that is loaded later wins.

**PowerShell.** The prompt wrapper that holzWave starts in its own PowerShell panes reports each command to the history,
without a line in your profile. The status is `0` when the command succeeded and `1` when it did not (PowerShell knows
success, not an exit code). A command is not reported when it starts with a space, spans several lines, is longer than 3000
characters, or is typed while the location is not a file system drive (a registry or certificate drive, for example); the
filter of the store above applies on top. The command and the directory reach the short-lived `wsh` process as base64
arguments, so that quotes and a trailing backslash survive in Windows PowerShell 5.1 and in PowerShell 7; for a moment
they are visible in the process list to your own user and to administrators. The hooks of `bash`, `zsh` and `fish` hand
the command and the directory to `wsh` on its standard input instead, because macOS and Linux show the arguments of a
process to every user of the computer.

**Hosts.** Every use is stored with the host of the pane that reported it: `ssh:{id}`, `wsl:{id}` or `docker:{id}` for a
pane that runs a saved connection (`{id}` is the connection's id in `connections.json`), `local` for every other pane. The
history dialog and the sidebar list show the commands of the host the focused pane runs on. `Shift+Delete` and `Clear all`
forget on every host. A Files or Preview pane counts as local.

**Other hosts.** Commands typed on other hosts are not recorded. The shell on the far side of an SSH, WSL or Docker pane is
not given the app's socket, so the hooks above do nothing there, and the list of a pane that runs a connection has no
commands from that host. The `wsh` tunnel of a saved SSH connection, which is off until `Use wsh on this host` is ticked
for it, does reach holzWave from the host, but it takes no history: `wsh hist` is refused over it, so a command cannot be
reported through it and the history dialog cannot be opened from there. An `ssh` typed in a local pane is a local pane:
what you type after it is not recorded either. Nothing is recorded in a session on a holzWave server or in the browser
build, whose shells get no socket, nor in a terminal that an integration opened (such as `Shell` in the Context section).

**Sync.** History is not synced. It is a database, not a file per item, so it cannot be carried entry by entry, and a
command forgotten with `Shift+Delete` must not come back on another computer (deletions of themes and widgets do travel,
see [sync.md](sync.md), but not those of single entries). If history sync is built it will be opt-in and needs deletions
of single entries in sync first.

## Command marks

holzWave can tell where a command's output starts and ends only when the shell says so. The shell hooks write the
standard prompt marks of the terminal protocol OSC 133 for that: `A` when a prompt is shown, `B` and `C` when a command
starts (its output follows), and `D` with the exit status when it ended. A mark carries nothing else: no command text, no
directory, no host. With the marks the terminal knows which rows are the output of the last command, which is what a
feature such as sharing the last command and its output reads.

The marks come from the same hooks as the history, so the lines of [`history.db`](#historydb) install them:
`eval "$(wsh init bash)"`, `eval "$(wsh init zsh)"` or `wsh init fish | source`. In a PowerShell pane of holzWave nothing
needs to be installed, because the prompt wrapper of the `shell` setting writes them. A hook that you installed earlier
writes no marks: open a new shell. Loading the hook text again in a running shell is safe, it is only loaded once.

These shells write marks: `bash` 4.4 or newer (the `bash` 3.2 that macOS ships reports the history and writes no marks),
`zsh`, `fish` (a `fish` that marks prompts by itself, version 4 and newer, is left alone and the hook adds none), and
PowerShell 5.1 and 7 on Windows, where the marks of a command need PSReadLine to be loaded; without it a PowerShell
pane writes `A` at each prompt and nothing else.

The hooks never read or change the text of your prompt: `A` is written when the prompt hook runs, `B` and `C` when a
command starts and `D` when it ended. A prompt framework (starship, powerlevel10k, oh-my-posh and the like) that rebuilds
the prompt on every prompt therefore cannot remove a mark. A framework that writes OSC 133 marks itself should keep only
one of the two sources, or each command is marked twice. Outside a holzWave pane nothing happens: the hook text does
nothing, and the rest of your `~/.bashrc`, `~/.zshrc` or `config.fish` keeps running.

Limits: `tmux` and other multiplexers may swallow the marks, and then there is no output to find. Output that does not end
with a newline shares its last line with the next prompt. In `zsh` a prompt function that runs before the hook's one and
changes the exit status shows that status in the mark `D`. The marks are text that a program can print itself, so a
program or a file shown with `cat` can fake or hide the boundary of an output: text taken from between marks is untrusted
wherever it is used.

## `wsh ai`

`wsh ai [--] prompt...` asks the model of the running holzWave a question from a shell. The words are joined with single
spaces. A word that starts with a dash before the first ordinary word is reserved for options that do not exist yet and
is refused; `--` ends them, so `wsh ai -- --model x` asks `--model x`. Text piped into the command is sent along with
the prompt, but only when standard input is not a terminal, at most 1 MiB, as UTF-8 without a NUL byte, and never cut:
more than that is refused with exit status 2. `wsh` works only in a holzWave pane and does nothing elsewhere. The exit
status is 0 for an answer, 1 for a refusal or an app that does not answer, and 2 for a mistake in the command line or
in the input (the exit status of a mistake never means that something was sent). The answer is printed after the
characters a terminal could act on are removed, and standard error says how many were.

Nothing leaves this computer until you answer in the window. A card appears in the window of the pane that asked: it
shows the prompt in full, the piped text by counts and by what the secret filter hid (never the text itself), and where
the request goes, with the words `leaves this computer` when it does. Only `Send once`, pressed by a person after half a
second, sends this one request; `Don't send` and `Esc` refuse. A process in a pane can send a request but cannot answer
it: the local socket has no command for that. The card is skipped only when the destination is on this computer or on
the device and the setting `ai_local_context` is `auto`. `ai_local_only` refuses a destination that leaves the device
before any card is shown.

The provider is the one of the last chat turn in this run, else the only provider that is set up, else `wsh ai` says
what is missing: no flag chooses one yet. The piped text gets the same cleaning and secret filter as chat context,
which is best effort and no guarantee. An unanswered request ends after 120 seconds and nothing is sent; a request that
was refused or ended unanswered makes the same pane wait 10 seconds before it may ask again. At most two requests run
and four wait for an answer at the same time. The model gets no tool, so nothing can be read, written or run because of
a `wsh ai` request. Nothing is kept: the request is not saved as a chat and holzWave keeps no copy of it. While a card
waits, the command palette has the entry `Answer the wsh ai request`, which moves the keyboard to the card.

## `ai.json`

The AI providers you set up: for each one a name, the kind of provider, the wire it speaks, a base address and a model. The
file is read when the app starts and written when a profile is saved or deleted. It holds **no secret of any kind**: a key is
never in this file (see below).

The document is `{"version": 1, "profiles": [...], "acknowledged": [...]}`. A file with another version number, a file that is
not a JSON object and a file over 256 KiB are not read: the bytes are kept as `ai.json.bad` (an oversized file is moved there
unread) and the app starts without profiles; the reason names the limit or the version number and never quotes the file. A profile that breaks a
rule below is left out with a note and costs only itself; the rest are kept.

| Field | Type | Values |
|---|---|---|
| `id` | string | 1 to 40 characters of `a` to `z`, `0` to `9`, `-` and `_`; `apple` is reserved |
| `name` | string | 1 to 80 characters, no control character |
| `preset` | string | the kind of provider, one of the tags below |
| `wire` | string | `openai_chat`, `openai_responses`, `anthropic`, `gemini` or `ollama`; one the kind of provider speaks |
| `base_url` | string | the base address, see the rules below |
| `model` | string | at most 200 characters, no control character; empty until you choose one |
| `allow_lan_http` | boolean | allow plain http to a literal address on the local network for this profile; default `false` |
| `key_set` | boolean | only a marker that a key was saved in the keychain; a profile without a key never touches the keychain |
| `gateway_key_set` | boolean | the same marker for the gateway token of a Cloudflare AI Gateway profile |

At most 32 profiles are kept. Fields this version does not know are ignored.

**The base address** is checked when you save a profile, again when the file is read and again before every request, by the same
rule each time. It must be `https`, or plain `http` to this computer (a loopback address, `localhost` or a name below it) or, with
`allow_lan_http`, to a literal local-network address. It must not hold a user name or password, a query or a fragment, a
backslash or an encoded slash or dot, and it is at most 2048 characters. Link-local, cloud metadata, multicast, unspecified and
reserved addresses are refused. An address that still has a part in braces to fill in, such as the account of a gateway, is
refused as not yet complete. Nothing is looked up when the address is checked.

**Kinds of provider.** An empty address takes the default of the chosen wire. The first wire of a kind is its default.

| Tag | Name | Wires | Default address | Key |
|---|---|---|---|---|
| `anthropic` | Anthropic | `anthropic` | `https://api.anthropic.com` | required |
| `openai` | OpenAI | `openai_responses` | `https://api.openai.com/v1` | required |
| `gemini` | Google Gemini | `gemini` | `https://generativelanguage.googleapis.com/v1beta` | required |
| `ollama` | Ollama | `ollama` | `http://127.0.0.1:11434` | optional |
| `lm_studio` | LM Studio | `openai_chat` | `http://127.0.0.1:1234/v1` | optional |
| `llama_cpp` | llama.cpp | `openai_chat` | `http://127.0.0.1:9931/v1` | optional |
| `openrouter` | OpenRouter | `openai_chat` | `https://openrouter.ai/api/v1` | required |
| `vercel_gateway` | Vercel AI Gateway | `openai_chat`, `anthropic` | `https://ai-gateway.vercel.sh/v1`, for `anthropic` without `/v1` | required |
| `cloudflare_gateway` | Cloudflare AI Gateway | `anthropic`, `openai_responses`, `openai_chat`, `gemini` | none: `https://gateway.ai.cloudflare.com/v1/{account_id}/{gateway_id}/` plus `anthropic`, `openai` or `google-ai-studio/v1beta`, with your account and gateway names | optional, plus a gateway token |
| `litellm` | LiteLLM | `openai_chat` | `http://127.0.0.1:4000/v1` | optional |
| `custom` | Custom | all five | none | optional |

The header that carries a key follows the wire: `x-api-key` for `anthropic`, `x-goog-api-key` for `gemini`, and
`authorization` with `Bearer ` for the others. A Cloudflare AI Gateway profile has a second key, the gateway token, which is sent
as `cf-aig-authorization`; both are optional, because a gateway can be open or can hold the provider key itself. There is no field
for other headers: a profile cannot send a header of its own, and nothing that identifies you is added.

**Where a key lives.** Only in the operating system keychain, one entry per key: `ai:<id>` for the provider key and
`ai:<id>:gateway` for the gateway token. The entry holds the key together with the address it was saved for (scheme, host and
port). A key is never shown, never returned to the page, never written to a file or a log, and never synced. `key_set` is only a
marker. When the address of a profile changes, whether in the dialog, by editing this file or by importing one, a key saved for
the old address is not used for the new one; no request is sent until you enter the key again. A Cloudflare AI Gateway sends
the provider key on to the service that the wire and the address path name, so changing either in the dialog asks for the
provider key again too; the gateway token stays. Without a system keychain (for
example a system without a running secret service) a key cannot be saved, a profile that needs one is unavailable, and
nothing is kept in a file or in memory instead. A local server that needs no key works without touching the keychain. A key is
at most 2048 bytes of printable ASCII without spaces; spaces around it are removed when it is saved. No key is read from an
environment variable.

**Gateways and third parties.** OpenRouter, the Vercel and Cloudflare gateways, LiteLLM and a Custom address are servers that
see the whole request, and a gateway may log it. No request goes to such an address until it has been accepted once, because your
messages and the context you share go through it. The accepted address (scheme, host and port) is added to
`acknowledged`; a request to another host asks again, a change of path does not, and deleting the profile keeps the entry. An
address on this computer needs no acknowledgement. At most 64 addresses are kept, the oldest first to go. OpenRouter is also asked
not to let its providers collect your data (`provider.data_collection` set to `deny` in every request); a gateway can still log
what it receives, and that setting is not a promise about what it does.

The file and the keychain entries `ai:*` stay out of the sync. Copy the file to another machine and the keys do not come with it:
enter them again there.

<!-- example: ai.json -->
```json
{
  "version": 1,
  "profiles": [
    {
      "id": "claude",
      "name": "Claude",
      "preset": "anthropic",
      "wire": "anthropic",
      "base_url": "https://api.anthropic.com",
      "model": "",
      "allow_lan_http": false,
      "key_set": true,
      "gateway_key_set": false
    },
    {
      "id": "ollama",
      "name": "Ollama on this computer",
      "preset": "ollama",
      "wire": "ollama",
      "base_url": "http://127.0.0.1:11434",
      "model": "",
      "allow_lan_http": false,
      "key_set": false,
      "gateway_key_set": false
    },
    {
      "id": "openrouter",
      "name": "OpenRouter",
      "preset": "openrouter",
      "wire": "openai_chat",
      "base_url": "https://openrouter.ai/api/v1",
      "model": "",
      "allow_lan_http": false,
      "key_set": false,
      "gateway_key_set": false
    }
  ],
  "acknowledged": ["https://openrouter.ai:443"]
}
```

## `integrations.json` and `integration_local.json`

The integrations start your own `kubectl`, `talosctl`, `az` and GAM7 on this computer. A **profile** is what holzWave
remembers about one connection of one tool: which context, namespace, subscription, section or node a block uses, whether
that context is production, and a few environment variables. A profile never holds a credential and never holds a path.
The tools keep their own credentials (a kubeconfig, a talosconfig, `~/.azure`, `~/.gam`); holzWave refers to them and never
imports or copies them. You edit profiles in the dialog `Integration profiles…` (the action `integration.profiles`) or by
hand in `integrations.json`; the dialog and the file are the same data.

`integrations.json` is synced ([sync.md](sync.md)). `integration_local.json` is not: it holds paths of this computer.
[integrations.schema.json](integrations.schema.json) describes `integrations.json` for an editor, and
[integration-view.schema.json](integration-view.schema.json) describes the other published document, the view model that the
core hands to a block (tables, key-value lists and text, with their caps). A test gives each schema and its loader the same
documents and fails when they differ.

```
{ "version": 1, "profiles": [ { ... }, ... ] }
```

| Field | Meaning |
|---|---|
| `version` | must be `1`; a file of another version is set aside |
| `id` | `a-z`, `0-9`, `_` and `-`, at most 32 characters, not starting with a dash; unique in the file |
| `tool` | `kube`, `talos`, `azure` or `gam` |
| `name` | what you call it, 1 to 64 characters, no control or invisible character |
| `context`, `namespace` | the context a `kube` or `talos` profile pins and the namespace a `kube` profile pins (a DNS label); a context does not start with a dash |
| `node` | the node a `talos` profile pins: an address or a DNS name |
| `subscription` | the subscription an `azure` profile pins, by its GUID |
| `section` | the section a `gam` profile pins; a word that GAM7 reads as a command (`save`, `select`, `config` and the like) is refused |
| `production` | whether the pinned context is production: the card names it and the button needs a second press |
| `isolated` | an `azure` or `gam` profile runs with a configuration folder of its own below `integrations/`; you sign in again inside it and it stays on this computer |
| `env` | plain environment variables for the tool: a name and a value |
| `secret_env` | the names, never the values, of variables whose values are in the keychain |

A tool takes only its own selection fields, so a `kube` profile with a `subscription` is refused. The rules, which the loader
applies to the whole file before anything is used:

- at most 64 profiles, at most 32 plain variables and 8 secret names for each, a value at most 1024 bytes, the file at most
  256 KiB; an object with a member that is not in the table is refused, and so is the same key twice;
- a variable name is not one the runner strips (`HOLZWAVE_*`, `LD_*`, `DYLD_*`, `PYTHON*`, `NODE_*`, `GIT_*`, `BASH_ENV`,
  `ENV`, `IFS`, `PATH`), not one the app sets itself (`KUBECONFIG`, `TALOSCONFIG`, `AZURE_CONFIG_DIR`, `GAMCFGDIR`,
  `GAMCFGSECTION`) and not one that makes a tool start another program or read another start file (`BROWSER`, `EDITOR`,
  `VISUAL`, `PAGER`, `SHELL`, `SHELLOPTS`, `BASHOPTS`, `PROMPT_COMMAND`, `ZDOTDIR`, `HOME`, `XDG_CONFIG_HOME`,
  `KUBE_EDITOR`, `KUBECTL_EXTERNAL_DIFF`, `AZURE_EXTENSION_DIR`, `SSLKEYLOGFILE`, `COMSPEC`, `SYSTEMROOT`, `WINDIR`,
  `PATHEXT`, `AZ_PYTHON`, `CLOUDSDK_PYTHON`, `AZURE_EXTENSION_INDEX_URL`, `AZURE_EXTENSION_USE_DYNAMIC_INSTALL`,
  `AWS_CONFIG_FILE`, `AWS_SHARED_CREDENTIALS_FILE`, `KUBERC`, `TALOS_EDITOR`, `PERL5OPT`, `PERL5LIB`, `RUBYOPT`,
  `RUBYLIB`, `JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS`, `_JAVA_OPTIONS`), not one that a shell expands or runs by itself
  (`PS0`, `PS1`, `PS2`, `PS3`, `PS4`, `PROMPT`, `PROMPT2`, `PROMPT3`, `PROMPT4`, `RPROMPT`, `RPS1`, `RPROMPT2`, `RPS2`,
  `SPROMPT`, `PROMPT_EOL_MARK`, `MAIL`, `MAILPATH`, `FCEDIT`, `NULLCMD`, `READNULLCMD`, `INPUTRC`,
  `BASH_LOADABLES_PATH`, `FPATH`: a prompt or a mail text can hold a command, also in an octal spelling that a check of
  the value would miss), not `PSMODULEPATH`, from whose folders PowerShell loads modules, not one that a pager, an editor, `sudo` or `ssh` runs
  as a command or reads commands from (`LESSOPEN`, `LESSCLOSE`, `MANPAGER`, `AWS_PAGER`, `VIMINIT`, `EXINIT`,
  `SUDO_ASKPASS`, `SSH_ASKPASS`), and not one that switches the
  check of a TLS certificate off (`AZURE_CLI_DISABLE_CONNECTION_VERIFICATION`, `ADAL_PYTHON_SSL_NO_VERIFY`); names are
  compared without regard to case, because Windows does, so the file is valid on every platform or on none. Set in your
  own environment, these variables still reach a tool;
- a plain value is not a path: it does not start with `/`, `~/`, two backslashes or a drive letter and a separator. Paths of
  one computer belong in `integration_local.json`;
- a plain value holds no shell substitution: no `$(`, no backtick and no `${`. A `$` on its own, as in `100$`, is
  accepted. The values of secret variables are not looked at;
- a value holds no control, direction, zero-width or other invisible character;
- a secret name is listed once and is not also a plain variable. The value of a secret variable is typed in the dialog, kept in
  the operating system keychain under `int:<profile id>:<NAME>`, at most 1 KiB, read for one run and wiped, and never written
  to a file. It travels between your computers only inside the encrypted sync payload. Removing a profile removes its keychain
  entries on this computer; a removal on one computer does not remove the entries of another.

A file that breaks any rule is not half applied. It is kept whole as `integrations.json.bad` (the next one replaces it), holzWave
starts without profiles, and the dialog shows one note that names the profile and the field and never a value. The same holds
for a file that arrives by sync (it is read at the next start, like the other files the running app owns). It also holds
for an existing file that an earlier version accepted and that sets a variable or a value that is refused now: the whole
file is kept as `integrations.json.bad`.

<!-- example: integrations/profile.json -->
```json
{
  "version": 1,
  "profiles": [
    {
      "id": "staging",
      "tool": "kube",
      "name": "Staging cluster",
      "context": "staging-eu",
      "namespace": "payments",
      "env": { "AWS_PROFILE": "staging" },
      "secret_env": ["AWS_SECRET_ACCESS_KEY"]
    }
  ]
}
```

A production context and an isolated Azure profile in one file. The Kubernetes profile marks the context it pins as
production; the Azure profile pins a subscription by its GUID (a made-up one here) and signs in inside its own folder.

<!-- example: integrations/production.json -->
```json
{
  "version": 1,
  "profiles": [
    {
      "id": "prod-eu",
      "tool": "kube",
      "name": "Production, EU",
      "context": "prod-eu",
      "namespace": "payments",
      "production": true
    },
    {
      "id": "azure-lab",
      "tool": "azure",
      "name": "Azure lab",
      "subscription": "00000000-0000-4000-8000-000000000000",
      "isolated": true
    }
  ]
}
```

A file that is refused. The second profile sets `LD_PRELOAD`, which would load code into every tool that profile starts, so
the whole file is set aside, including the first profile, which is fine on its own.

<!-- example: integrations/refused.json -->
```json
{
  "version": 1,
  "profiles": [
    { "id": "fine", "tool": "kube", "name": "A fine profile", "context": "staging-eu" },
    { "id": "loads-code", "tool": "kube", "name": "Loads code", "env": { "LD_PRELOAD": "libhook.so" } }
  ]
}
```

`integration_local.json` holds `{ "version": 1, "binaries": { "<tool>": "<absolute path>" }, "config_paths": { "<tool>":
["<absolute path>", ...] } }`. `binaries` is set with `Set path` in a block when holzWave cannot find a tool; the file name must
be one of the tool's own. `config_paths` is written by you: the configuration files of a tool on this computer (for Kubernetes
the list that follows the overlay in `KUBECONFIG`), at most 8 for each tool. Every path is absolute on this computer and none is
a network or device path. A file that breaks a rule is set aside as `integration_local.json.bad` with one note, without the
path.

The overlay of a Kubernetes shell pane (`run/kube/<pane>.json`) names the selected context, its cluster, its user and the
namespace, and nothing that is secret; it is listed first in `KUBECONFIG` for that pane only. A start file of your shell that
exports `KUBECONFIG` again replaces it. The two actions `integration.context` and `integration.profiles` are in the key binding
table above; they have no default chord.

## `widgets/*.json` and `widget_notes.json`

Widgets of the sidebar. `notes` and `pomodoro` exist without a file; a file with the same id replaces them. Fields (no others
are accepted): `version` (1), `id` (default: the file name; lowercase letters, digits, `-`, `_`, at most 32), `title`
(1 to 40 characters), `kind`, and by kind:

<!-- example: widgets/focus.json -->
```json
{ "title": "Focus", "kind": "timer", "work_min": 50, "break_min": 10 }
```

<!-- example: widgets/deploy.json -->
```json
{ "title": "Deploy", "kind": "list", "items": [
  { "label": "Pods", "command": "kubectl get pods" },
  { "label": "Docs", "url": "https://example.org/docs" } ] }
```

<!-- example: widgets/scratch.json -->
```json
{ "title": "Scratch", "kind": "note" }
```

An item has either a one-line `command` (put on the prompt, never run) or an `http`/`https` `url`. A list has 1 to 50 items,
at most 24 widgets are shown, at most 64 files are read (in name order), a file is at most 64 KiB. A file that is not valid is left out and the sidebar shows why.
`widget_notes.json` holds the texts of the note widgets (at most 64 KiB each). A notes file that is damaged, cannot be
read or holds an entry that is not a note is moved to `widget_notes.json.bad` before a note is saved over it. Both are synced; a downloaded one is
applied right after the run that downloaded it, and the sidebar shows it right after that run. A file that was edited by
hand shows when the window comes to the front, when the sidebar is opened, or after a pane had output (at most once in
30 seconds).

The files are described by [widget.schema.json](widget.schema.json), a JSON Schema (draft 2020-12) that an editor with a JSON
Schema setting can map to `widgets/*.json` for completion and checks (in Visual Studio Code, add an entry with the file
match `widgets/*.json` to `json.schemas`). The schema describes version 1: a later version of the file format gets a new
schema file next to this one, and `widget.schema.json` keeps describing version 1. Do not add a `$schema` member to a widget
file: it is refused like any other member the schema does not list, so the schema is set in the editor and not in the file.
Write whole numbers without a fraction or an exponent (`25`, not `25.0`). A test (`core/tests/widgets_schema.rs`) gives the
schema and the loader the same documents and fails when they differ, so the schema says what the app accepts.

What a schema cannot say, and the loader still checks:

- a file that names the same key twice is refused;
- a link of more than 2048 bytes is refused, and the schema counts characters, so it accepts some of them;
- an id taken from the file name (a file without an `id`) must follow the id rule too;
- a command or a link with a character that hides or reorders text (a direction override, a zero-width space) is refused,
  so what you read is what is pasted; emoji sequences and right-to-left scripts are not affected;
- the limits that lie outside one document: at most 24 widgets are shown (the two built-in ones count), at most 64 files are
  read and a file is at most 64 KiB.

## The server configuration

The server of the web build ([server.md](server.md)) reads one JSON file, by default `/etc/holzwave/server.json`; the
variable `HOLZWAVE_SERVER_CONFIG` names another. The file is not synced and not written by the server: you write it, and
`holzwave-server check-config` reads it the way `serve` does and prints `configuration ok` or the one sentence that says why the
server would not start. The examples below are read from this document by a test of the server crate
(`server/tests/docs.rs`) and run through the same validator, with a stand-in for the file system so that no certificate is
needed, and the same test fails when a key the server reads is missing from the tables or a key named here is refused.
Built and tested against a test identity provider, virtual authenticators, the container tests and a Pebble
certificate authority on the author's machines; not yet run against a real cluster, a real identity provider, hardware
authenticators or real networks.

Rules for the whole file:

- The file is JSON, at most 1 MiB, and an unknown key is refused with the keys the section does accept. Nothing has a default
  that opens the server: there is no key that switches the sign-in or the TLS off, and `public_url`, the `tls` section and at
  least one sign-in method must be given.
- A time is a string with one unit: `90s`, `30m`, `24h` or `7d` (no sign, no fraction, at most ten years). A size is a whole
  number of bytes. A value outside its bound is refused with the key and both bounds.
- A secret never stands in this file: a client secret is a file that the file names, and the server key is a file that
  `HOLZWAVE_SERVER_KEY_FILE` names.
- The environment: `HOLZWAVE_SERVER_KEY_FILE` (required: the path of the key made by `holzwave-server keygen`, a regular file with
  mode 0600, 0400, 0440 or 0640 that is not a link), `HOLZWAVE_SERVER_CONFIG` (the path of this file) and `HOLZWAVE_DATA_DIR`
  (replaces `data_dir`). Nothing else in the environment is read, and a worker does not inherit these.

### The keys

| Key | Default | Bound | Effect |
|---|---|---|---|
| `public_url` | none, required | an `https://` address with a host and an optional port, no path, query, fragment or user information | The address people type. Host, Origin, the cookies and the passkey relying party come from it. An IP address as the host is refused while `auth.passkey` is on. |
| `listen` | `0.0.0.0:8443` | an address and a port | Where the server listens. In the `proxy` mode the address is the one the proxy connects to. |
| `data_dir` | `/data` | an absolute path | The volume: the store, the audit files and the homes. |
| `runtime_dir` | `/run/holzwave` | an absolute path, private to the server user | The health socket and other files that live as long as the process. The server refuses a directory that others can write. |
| `tls.mode` | none, required | `files`, `acme` or `proxy` | How the connection is secured. There is no plain-HTTP mode. |
| `tls.cert_file` | none, required in `files` | a readable file | The certificate chain in PEM. |
| `tls.key_file` | none, required in `files` | a readable file | The private key in PEM. |
| `tls.directory_url` | Let's Encrypt production | an `https://` address | The ACME directory in the `acme` mode. |
| `tls.contact` | none, required in `acme` | an address such as `mailto:admin@example.net` | The contact of the ACME account. |
| `tls.domains` | none, required in `acme` | 1 to 10 lower-case host names, no wildcard, no IP address, including the host of `public_url` | The names of the certificate. The server answers the TLS-ALPN-01 challenge on its own TLS port. |
| `tls.ca_file` | none | a readable file | An extra trusted root for a private ACME directory. |
| `tls.terms_agreed` | none, required `true` in `acme` | `true` | Your agreement to the terms of service of the certificate authority. The server never agrees for you. |
| `tls.trusted_proxies` | none, required in `proxy` | 1 to 256 addresses or networks, not `0.0.0.0/0` or `::/0` | The only addresses that may connect in the `proxy` mode; their `X-Forwarded-For` and `X-Forwarded-Proto` are believed. |
| `auth.passkey` | `false` | `true` or `false` | Sign in with a passkey. |
| `auth.password_totp` | `false` | `true` or `false` | Sign in with a password and a code of an authenticator app. |
| `auth.oidc` | none | up to 32 provider entries | Sign in through an OpenID Connect provider. See the entry keys below. |
| `sessions.idle` | 30m | 1m to 30d | A session that is not used for this long ends. |
| `sessions.absolute` | 1d | 5m to 90d | A session ends this long after it began, however busy; `idle` may not be longer. |
| `sessions.step_up` | 5m | 30s to 1h | How long a fresh sign-in counts for a change of a credential. |
| `workers.uid_min` | 20000 | 1000 or more, below `uid_max` | The first user id of the range a person's worker runs as. The range may not contain the user id of the server. The image has a name (`u<id>`) for every id of the default range; for another range build it again with `--build-arg PERSON_UID_MIN=` and `--build-arg PERSON_UID_MAX=` set to the same two numbers as `uid_min` and `uid_max`, or a shell of an id outside the names shows a placeholder name (see [Limits of this build](server.md#limits-of-this-build)). |
| `workers.uid_max` | 29999 | below the largest user id | The last user id of the range. The range is the most people the server can hold. The image names the ids 20000 to 29999; a range outside it needs the image built again with `--build-arg PERSON_UID_MIN=` and `--build-arg PERSON_UID_MAX=` set to the same two numbers as `uid_min` and `uid_max`, and the build accepts at most 100000 ids (see [Limits of this build](server.md#limits-of-this-build)). |
| `workers.idle_timeout` | 1d | 1m to 90d | A worker, and with it every pane of the person, ends this long after the person's last socket closed. |
| `workers.max_panes` | 64 | 1 to 1024 | The most panes one person holds. |
| `workers.max_scrollback_lines` | 10000 | 100 to 1000000 | The scrollback lines of a pane. |
| `workers.max_image_mib` | 64 | 0 to 4096 | The most MiB of pictures one pane of a person may keep, on each of its two screens, whatever the person's own `image_memory_mib` setting says: the setting is cut to it, and a smaller setting keeps its value. The key accepts up to 4096, but a pane never keeps more than 512 MiB (the top of the range of `image_memory_mib`), so a value above 512 has no further effect. `0` turns pictures off on this server (unlike the pane and scrollback limits, where 0 is not an option). What the cap bounds and what it does not is in [Memory for pictures](server.md#memory-for-pictures). |
| `workers.nproc` | 1024 | 8 to 4194304 | The process limit of a person's user id. |
| `workers.nofile` | 4096 | 16 to 1048576 | The open-file limit of a worker. |
| `workers.helper_path` | `/usr/local/bin/holzwave-spawn-helper` | an absolute path | The spawn helper. |
| `workers.worker_path` | `/usr/local/bin/holzwave-server` | an absolute path | The program a worker runs (the server binary with the `worker` subcommand). |
| `upload.dir` | `uploads` | a relative path inside the home, without `..` | The folder of a person's home that receives uploads. |
| `upload.max_bytes` | 268435456 | 1024 to 17179869184 | The largest upload. |
| `transport.compression` | `off` | `off` | Compression of the WebSocket. This build accepts only `off`: it never offers `permessage-deflate`, and the value `deflate` is refused. |
| `devices.idle` | 90d | 1d to 365d | A device token (the sign-in of the app on a phone or a desktop) ends when its device has not been seen for this long. Every request renews it, written at most once a minute. A person or an administrator can end one at once. |
| `device_access.sync` | none, open | `true` or `false` | The operator's ceiling over the sync target. Not written, or `true`: an administrator may turn the switch on in the People dialog. `false`: the sync target cannot be turned on, and its paths answer as paths that do not exist. The key never turns the feature on: the switch is off until an administrator turns it on. |
| `device_access.remote` | none, open | `true` or `false` | The same ceiling for sessions that live on the server and that the app attaches to. |
| `remote.attach_tail_lines` | 1000 | 0 to 1000000 | The rows of scrollback that come with the screen when an app attaches to a session on the server and does not say how many it wants. `0` sends the screen alone. May not be larger than `remote.history_max_lines`. |
| `remote.history_max_lines` | 10000 | 0 to 1000000 | The most rows of scrollback any attach brings, however many the app asks for. The scrollback of the session itself (`workers.max_scrollback_lines`, or the person's own smaller `scrollback_lines`) is the other limit, and the smaller of the two holds. An app that scrolls up to older lines attaches again with a larger tail; it can never get more than this. |
| `remote.snapshot_max_bytes` | 4194304 | 65536 to 16777216 | The most bytes of one snapshot, the screen with its tail as an app is sent them. A snapshot over it is refused whole, never cut; the session runs on, and the app may ask again for a shorter tail. |
| `remote.writer_timeout` | 30s | 5s to 10m | A session has one writer and any number of watchers. A writer that gave no sign of life for this long loses the right to write: everyone attached sees `free`, and nobody gets the right by itself, a watcher takes it with an explicit action. An attached app sends a sign of life every 10 seconds. |
| `sync.quota_mib` | 64 | 1 to 65536 | The space one person may use on the server as a sync target, in MiB: every encrypted file and every backup counts. A write that would take the person over it is refused with `507` and the code `quota`, and stores nothing; a write that replaces a file counts only the difference, so a person who is over a limit that was lowered can still make their data smaller. |
| `sync.max_files` | 512 | 8 to 4096 | The most files one person keeps on the server as a sync target, the small metadata file and the backups included. A write that would make a new file past it is refused like one past the space. The sync engine's own client reads a listing of at most 4096 files, which is why the key stops there. |
| `sync.backups_keep` | 20 | 1 to 1000 | How many of the newest backups of a person stay. A backup is the version that lost a conflict; after each write of one, the oldest beyond this number are deleted. There is no value that keeps them all. |
| `sync.max_blob_bytes` | 8388608 | 65536 to 8388608 | The largest encrypted file the server takes, in bytes. A larger body is refused with `413` and the code `too_large` before it is read past the limit. The format itself has no file larger than 8 MiB, so the key can only narrow it; a file of the person's settings that is larger than this cannot be synced. |

The two device features, the server as a sync target and sessions that live on the server for the app, are off. An administrator
turns each on in the People dialog (it asks for a recent sign-in, and every change writes one line `device_access.change` to the
audit log that names the switch and the new value). While a feature is off, every path that belongs to it answers exactly as a
path that was never there, before any credential is read, so a probe learns nothing. `device_access` is the ceiling that the
operator keeps over the switches; it can only forbid.

The server as a sync target stores what the sync engine of each device already produces: encrypted files it has no key for, and one
small metadata file with the salt and the key check. It checks only the structure of a file (the header of the format) and the
four `sync` bounds above, per person; it never opens a file, learns no name of a setting, and writes no path, name or byte of a
file to its log or its audit log. A person's files are rows in the server's database and are deleted with the account. The
bounds apply to the next write; the server reads them when it starts.

A session that lives on the server is a shell in the person's own worker, outside every window. It keeps running while no app is
attached, and the output made meanwhile is in the screen and the scrollback of the next attach. It ends when its program ends, when
a person ends it, and when its worker ends: after `workers.idle_timeout` with no tab and no app of the person attached, when the
account is disabled or deleted, and when the server stops or restarts. A session counts against `workers.max_panes` together
with the panes of the person's browser window, and the socket of an app against `limits.sockets_per_person` together with the
page's sockets. A pane of the browser window that shows a session sends no sign of life of its own: it counts as alive while a
browser tab of the person is open, so a tab left open keeps the right to write until somebody takes it over, and after the last
tab closed the right is free after `remote.writer_timeout`. The four `remote` keys bound what an app may ask of a session; they
apply to the next attach and the next session, and the server reads them when it starts. The guide says more:
[server.md](server.md#remote-sessions), [server.md](server.md#the-sync-target).

The `limits` section overrides any of these; every key is optional and has a default and a bound, and a pair that
contradicts itself is refused (`max_connections_per_address` above `max_connections`, `ws_small_command_bytes` above
`ws_command_bytes` above `ws_message_bytes`, `commands_per_second` above `command_burst`):

| Key | Default | Bound | Effect |
|---|---|---|---|
| `limits.handshake_timeout` | 10s | 1s to 1m | How long a connection may take to finish its TLS handshake. |
| `limits.header_timeout` | 10s | 1s to 1m | How long a client may take to send the header of a request. |
| `limits.max_connections` | 1024 | 1 to 65536 | The most connections open at once, from everywhere. |
| `limits.max_connections_per_address` | 64 | 1 to 65536 | The most connections open at once from one address. |
| `limits.api_body_bytes` | 65536 | 1024 to 1048576 | The largest JSON body of an API route, in bytes. |
| `limits.ws_message_bytes` | 8388608 | 65536 to 67108864 | The largest message the socket accepts from the page, in bytes: the largest command cap. The page learns it when it connects and refuses a larger message itself, so the socket stays open. |
| `limits.ws_command_bytes` | 65536 | 4096 to 8388608 | The largest message of every command except the paste family, in bytes. |
| `limits.ws_small_command_bytes` | 4096 | 256 to 65536 | The largest message of the small commands (key, mouse, wheel, resize), in bytes. |
| `limits.ws_queue_bytes` | 4194304 | 65536 to 268435456 | The bytes waiting to be sent to one socket before the socket is closed. |
| `limits.sockets_per_person` | 8 | 1 to 64 | The most sockets one person may have open at once. |
| `limits.commands_per_second` | 400 | 1 to 100000 | The commands per second one socket may send over a longer time. |
| `limits.command_burst` | 800 | 1 to 1000000 | The commands one socket may send in a burst before the rate applies. |
| `limits.ping_interval` | 25s | 1s to 10m | How often the server pings an open socket. A device socket (`/ws/device`) is pinged at least every 25 seconds whatever this says, because the apps count on it: an app that hears nothing for 60 seconds treats its connection as broken. |
| `limits.session_recheck` | 30s | 1s to 10m | How often the server checks that the session behind an open socket is still valid. |
| `limits.ws_violations` | 8 | 1 to 10000 | The violations (a malformed message, an unknown command, a message over the cap of its command) one socket may commit within the violation window; the next one closes the socket. |
| `limits.ws_violation_window` | 1m | 1s to 1h | The span the violations of one socket are counted in. |
| `limits.ws_refusals_in_a_row` | 200 | 1 to 1000000 | The commands refused for the rate in a row before the socket is closed. |
| `limits.ws_write_stall` | 10s | 1s to 10m | How long a write to a socket may make no progress before the socket is closed. |
| `limits.ws_silence` | 50s | 2s to 30m | How long a socket may be silent (no message of any kind, a pong included) before it is closed. |
| `limits.session_expiring` | 1m | 1s to 1h | The idle time left at which the socket tells the page that the session is about to expire. |
| `limits.gate_wait` | 8s | 1s to 2m | The longest the supervisor side of the secret store waits for a worker to answer one control. |
| `limits.argon2_concurrency` | 2 | 1 to 64 | The most Argon2 verifications that run at once, which bounds the memory a flood of sign-ins can take. |
| `limits.password_attempts_per_account` | 5 | 1 to 1000 | The wrong passwords for one name within the window before that name is locked for the address they came from; counted over all addresses, the number after which the name is spaced. |
| `limits.password_account_spacing` | 10s | 1s to 10m | The time between two attempts for a name that has had that many wrong passwords within the window, from any address. |
| `limits.password_attempts_per_address` | 20 | 1 to 10000 | The wrong passwords per address within the window before the address is locked. |
| `limits.attempt_window` | 15m | 1m to 1d | The window in which wrong passwords are counted. |
| `limits.lock_duration` | 15m | 1m to 1d | How long an address, or a name for one address, stays locked. |
| `limits.pending_signin` | 5m | 30s to 1h | How long a half-finished sign-in (the password was right, the second step is still to come) stays valid. |
| `limits.downloads_per_person` | 8 | 1 to 64 | The most files one person downloads at once; the next request is answered busy. |
| `limits.downloads_total` | 64 | 1 to 4096 | The most files all people download at once. |
| `limits.uploads_per_person` | 2 | 1 to 16 | The most uploads one person makes at once; the next request is answered busy. |
| `limits.uploads_total` | 16 | 1 to 1024 | The most uploads all people make at once. |
| `limits.upload_stall` | 30s | 1s to 10m | How long an upload may go without a piece of its body before it is stopped and removed. |

Each entry of `auth.oidc` has these keys:

| Key | Default | Bound | Effect |
|---|---|---|---|
| `auth.oidc[].id` | none, required | 1 to 32 lower-case letters, digits, `-` and `_`, unique | The short name in the sign-in route. |
| `auth.oidc[].name` | none, required | 1 to 64 characters | The name on the sign-in button. |
| `auth.oidc[].issuer` | none, required | an `https://` address | The issuer. The server fetches the provider's discovery document from it. |
| `auth.oidc[].client_id` | none, required | not empty | The client id the provider gave the server. |
| `auth.oidc[].client_secret_file` | none, required | a readable file | The file that holds the client secret. The secret is never a value in this file. |
| `auth.oidc[].allowed_domains` | none | a list of domains | Admits a new identity by its domain: a verified e-mail address in one of these domains is enough. Either list is enough, so the two are joined by OR. At least one of the two lists is required: with both empty the server refuses to start. To admit nobody new, list a domain that ends in `.invalid`; people already linked keep signing in. |
| `auth.oidc[].allowed_groups` | none | a list of groups | Admits a new identity by its group: being a member of one of these groups is enough. Joined with `allowed_domains` by OR, so one list is enough, and with both empty the server refuses to start; see there. |
| `auth.oidc[].groups_claim` | `groups` | a claim name | The claim of the ID token that holds the groups. |

A person who signs in through a provider gets a member account the first time, and is matched by the issuer and the
subject of the ID token, never by the e-mail address.
The two lists decide only who gets a new account. A person who is already linked (the issuer and the subject of the ID token
were seen before) keeps signing in after a list changes. Both lists empty is a configuration mistake and the server refuses to
start, naming the provider; to stop new accounts while the linked people keep signing in, list a domain that ends in `.invalid`
(a name RFC 2606 reserves, which no verified address has).

### Examples

A server with its own certificate. This is the file of the Compose quick start with the optional sections written out;
every value shown for `sessions`, `limits`, `workers`, `upload` and `transport` is the default, so you can delete the lines
you do not want to change. The key is not here: it is the file that `HOLZWAVE_SERVER_KEY_FILE` names.

<!-- example: server/files.json -->
```json
{
  "public_url": "https://holzwave.example.net",
  "listen": "0.0.0.0:8443",
  "data_dir": "/data",
  "runtime_dir": "/run/holzwave",
  "tls": {
    "mode": "files",
    "cert_file": "/etc/holzwave/tls/tls.crt",
    "key_file": "/etc/holzwave/tls/tls.key"
  },
  "auth": {
    "passkey": true,
    "password_totp": true
  },
  "sessions": {
    "idle": "30m",
    "absolute": "1d",
    "step_up": "5m"
  },
  "limits": {
    "sockets_per_person": 8,
    "password_attempts_per_account": 5,
    "password_account_spacing": "10s",
    "lock_duration": "15m"
  },
  "workers": {
    "uid_min": 20000,
    "uid_max": 29999,
    "idle_timeout": "1d",
    "max_panes": 64,
    "max_scrollback_lines": 10000,
    "max_image_mib": 64
  },
  "upload": {
    "dir": "uploads",
    "max_bytes": 268435456
  },
  "transport": {
    "compression": "off"
  },
  "devices": {
    "idle": "90d"
  }
}
```

A server whose operator keeps the device features out of reach: the sync target and the remote sessions cannot be turned on in
the People dialog, whatever an administrator says, and a device token that is unused for 30 days ends.

<!-- example: server/ceiling.json -->
```json
{
  "public_url": "https://holzwave.example.net",
  "tls": {
    "mode": "files",
    "cert_file": "/etc/holzwave/tls/tls.crt",
    "key_file": "/etc/holzwave/tls/tls.key"
  },
  "auth": {
    "passkey": true,
    "password_totp": true
  },
  "device_access": {
    "sync": false,
    "remote": false
  },
  "devices": {
    "idle": "30d"
  }
}
```

A server that lets an app attach with a shorter default tail, caps one snapshot at 2 MiB and gives the writer a minute before the
right to write is free:

<!-- example: server/remote.json -->
```json
{
  "public_url": "https://holzwave.example.net",
  "tls": {
    "mode": "files",
    "cert_file": "/etc/holzwave/tls/tls.crt",
    "key_file": "/etc/holzwave/tls/tls.key"
  },
  "auth": {
    "passkey": true,
    "password_totp": true
  },
  "remote": {
    "attach_tail_lines": 500,
    "history_max_lines": 5000,
    "snapshot_max_bytes": 2097152,
    "writer_timeout": "1m"
  }
}
```

A server that keeps at most 5 MiB and 40 files per person for the sync, with 3 backups, and takes no file larger than 1 MiB:

<!-- example: server/sync.json -->
```json
{
  "public_url": "https://holzwave.example.net",
  "tls": {
    "mode": "files",
    "cert_file": "/etc/holzwave/tls/tls.crt",
    "key_file": "/etc/holzwave/tls/tls.key"
  },
  "auth": {
    "passkey": true,
    "password_totp": true
  },
  "sync": {
    "quota_mib": 5,
    "max_files": 40,
    "backups_keep": 3,
    "max_blob_bytes": 1048576
  }
}
```

A server that gets its certificate itself. `terms_agreed` is `false` here on purpose: the server refuses to start until you
read the terms of the certificate authority and set it to `true` yourself. The port of the server must be reachable from
the Internet as port 443, because the authority checks the name on the server's own TLS port.

<!-- example: server/acme.json -->
```json
{
  "public_url": "https://holzwave.example.net",
  "tls": {
    "mode": "acme",
    "contact": "mailto:admin@example.net",
    "domains": ["holzwave.example.net"],
    "terms_agreed": false
  },
  "auth": {
    "passkey": true,
    "password_totp": true
  }
}
```

A server behind a reverse proxy or an ingress controller that ends TLS. Only the listed addresses may connect, and the
server believes their forwarded address and scheme.

<!-- example: server/proxy.json -->
```json
{
  "public_url": "https://holzwave.example.net",
  "listen": "0.0.0.0:8080",
  "tls": {
    "mode": "proxy",
    "trusted_proxies": ["10.0.0.0/8", "fd00::/8"]
  },
  "auth": {
    "passkey": true
  }
}
```

One provider entry for the `auth.oidc` list of any of the files above. The client secret is in a file, and a new person is
admitted at the listed domain or in the listed group.

<!-- example: server/oidc.json -->
```json
{
  "id": "corp",
  "name": "Example Corp",
  "issuer": "https://login.example.net/realms/main",
  "client_id": "holzwave",
  "client_secret_file": "/etc/holzwave/oidc/corp/secret",
  "allowed_domains": ["example.net"],
  "allowed_groups": ["terminal-users"],
  "groups_claim": "groups"
}
```

The redirect address to register with the provider is `<public_url>/auth/oidc/callback`.
