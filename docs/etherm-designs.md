# Etherm designs

A **design** is a folder with a `design.json` and its files (images, shaders). It can draw the cover of
new tabs, put shaders over the whole terminal (a pet, rain, a CRT), or both. Making or changing one never
needs a new version of Etherm: shaders are compiled when they are used, and edits show by themselves.

This is also the guide for an agent asked to "make me a cover / a pet / an effect": write the folder, run
`--check-design`, look at the pictures, and give the user the two lines of config.

```
%USERPROFILE%\.config\etherm\designs\<name>\
  design.json
  anything.hlsl, *.png, *.six, ...
```

```toml
# etherm.toml (or Settings → Cover)
[cover]
preset = "design"
design = "ethereon"      # a cover: a folder of designs, or the path of one
render = ""              # the design's default mode; see "Render modes"

[live]
overlay = "gloamwater"   # an effect, always alive over the whole terminal, on top of the cover's; see "Live overlays"
```

[`apps/etherm/designs/ethereon`](../apps/etherm/designs/ethereon) is a complete example: engravings that
turn to dust, the clock and the machine's data, and a cat.
[`apps/etherm/designs/mascot`](../apps/etherm/designs/mascot) is only an overlay, meant as a live one: any sheet of
sprites, living in the terminal ([below](#a-mascot-without-writing-a-shader)).
[`apps/etherm/designs/music`](../apps/etherm/designs/music) shows what the PC is playing ([Sound](#sound)).

## Checking one without opening a window

```powershell
etherm --check-design <name or folder> --size 164x46 --at 0,14.5,15.5,40 --out C:\some\folder [--render hd]
  [--live <name>] [--output <lines>] [--people <n>] [--mouse <x,y>]
```

`--render` checks and draws one mode ([Render modes](#render-modes)); the pictures take its name. Without it, the
default mode is drawn and the others are read too: their problems end in `(render <mode>)`.

`--live <name>` puts another design on top as the live overlay ([Live overlays](#live-overlays)), as a tab with
`[live] overlay = "<name>"` would; its problems start with `live:` and the pictures are named
`<design>+<live>-<t>s.png`. `--output <lines>` writes that many lines of a listing after the prompt, as a command
would, followed by a new prompt: with more lines than the cover leaves free, the cover scrolls away and the
picture shows what stays (the live overlay, or the cover's overlay over plain output).

`--people <n>` (1 to 24) makes up a group for overlays with [people](#people): the last one arrives at second 2
and, with more than three, another leaves at second 9. `--mouse <x,y>` leaves the mouse there, in pixels.

It prints every problem of the JSON and the shaders with its place (`cover.layers[3].color`,
`cat.hlsl(41,12)`), draws the terminal at each second of `--at` with the real renderer (cover, a prompt
and the overlay, all with a simulated clock) into PNG files, and says how long each frame takes. Exit code
0 means it will show. **Always run it before using a design**: a shader that hangs the graphics card takes
this process down instead of the open tabs.

Use times inside a transition (`hold` to `hold + move`) to see it, and several for an overlay. Times go up to two
days (172800): to reach one more than an hour after the previous, the clock jumps to a minute before it and runs
from there, so a tab that has been open for hours (and the daily restart of `Time`) can be looked at.

Compiled shaders are kept in `%LOCALAPPDATA%\Etherm\shader-cache` (up to 64 MB, least recently used first out,
never the chosen design's), so `--check-design` also leaves the design ready: its tab opens with the drawing at
once. A shader that was never compiled takes from one to twenty-five seconds the first time it is shown, and the
tab shows the cover without its drawing meanwhile; the drawing fades in when it is ready. To keep that from
happening, Etherm compiles every design in every render mode in the background, one shader at a time on an
efficiency core: a few seconds after it starts, when Settings opens, and two seconds after a file in `designs`
changes (so a design you are editing is ready in the other tabs too). It waits while the PC is busy, while a
game is full screen and in battery saver. See [etherm-perf.md](etherm-perf.md#shader-warm-up).

Etherm (and Ethereon's tabs, when Etherm starts with Ethereon) prepares the chosen design's overlay as soon as
it starts: shaders from that cache, images opened and on the graphics card. Every tab after that takes the same
copy, so a new tab is shown with its drawing in its first frame. A new tab waits up to 0.2 s for the drawing and
the cover before it shows. Big images cost time once per start (a 4000x3500 PNG takes ~0.4 s to open) and video
memory per design: make them only as big as they are drawn.

## `design.json`

```json
{
  "name": "Example",
  "about": "One line",
  "colors": { "ink": ["athanor:barfg", "#BAA67F"], "hot": "accent" },
  "cover": { "min": [120, 43], "cursor": 42, "layers": [] },
  "overlay": { "shader": "cat.hlsl" },
  "live": false
}
```

`"live": true` says the design is an effect even if it has a cover ([A cover or an
effect](#a-cover-or-an-effect)): Settings lists it in Live overlay and not in Design. It changes nothing else. Unknown keys are warnings (keys that start with `$` or `_` are notes). Errors are shown in the tab
instead of the cover.

**Colors**: `#rrggbb`, `fg`, `bg`, `accent`, `dim`, `cursor`, `ansi:3`, `green`, `bright-blue`, a name from
`colors`, or `athanor:<key>` from athanor's active palette. A list means the first one that exists.

### A cover or an effect

Settings → Cover lists a design in one place, by what its `design.json` has:

| Kind | What it has | Listed in |
|---|---|---|
| **Cover** | a `cover` (or `"splash"`) with at least one layer, in the design or in one of its `modes`; with or without an overlay of its own | Design |
| **Effect** | an `overlay` and no cover layers, or `"live": true` (which wins over cover layers) | Live overlay |

A design with both a cover and an overlay (gargantua, ronin, sailboat: the overlay draws the cover's art) is a
cover. A `design.json` that is not valid JSON, or that has neither layers nor an overlay, is in neither list;
`--check-design` says what is wrong with it. A value the config already has that is not of a row's list (an
effect as Design, a cover or a broken one as Live overlay) still shows in that row, with "not a cover", "not an
effect" or "can't be read" next to it. Nothing else changes: an effect named in `[cover] design` still loads as
before, with an empty cover. Settings reads each `design.json` once and again only when a file in its folder
changes (`design::role`).

### `cover`

Designs made before the rename call it `"splash"`; that is still read the same way (with both, `"cover"`
wins and `--check-design` warns about the other).

`min` is the smallest window (columns, rows) that shows it. `cursor` is the row where the shell starts
(by default, two below the last thing drawn). In a window wider than what the layers take, the whole
cover moves right to sit in the center (`"center": false` keeps it at the left); something that already
reaches the right edge (an `at` of -1 or 0, a full-width image) keeps it where it is. A clear (`cls`,
Ctrl+L) draws the cover again with the same rows, columns and marker cells (`[cover] keep_on_clear`, on
by default), so an overlay that finds its art through them keeps finding it. The marker cells count only
while the rows of the cover are as they were drawn: once a program writes or erases over one of them
(it moves the cursor up into the cover), Etherm stops drawing the marker
cells' color and `CoverOn` goes to 0 ([Where the cover is](#where-the-cover-is)), so the art does not land
on top of the program's text. They count again if the rows come back as they were.

When the window or the pane changes size, the cover on screen is built again for the new one and replaced in
its own rows, while the border is dragged: it stays centered, and the layers' `from` / `upto` pick the layout
for the new width. Give every layout the same `cursor` (the same height): the shell's rows can't move, so a
layout that needs more rows than the cover on screen has does not replace it. In a window smaller than
`min`, the cover for `min` is cut at the edge. A new tab in such a window has no cover.

`layers` are drawn in order; every layer takes:

| Key | |
|---|---|
| `type` | `text` (default), `big`, `sigil`, `bar`, `line`, `box`, `info`, `image` |
| `at` | `[column, row]`: 1 is the first, -1 the last, 0 the center |
| `color`, `bold`, `italic`, `align` | `align`: `left`, `center`, `right` |
| `from`, `upto` | Only in windows of at least / at most that size |

| Type | Keys |
|---|---|
| `text` | `text` (a line or a list) or `file`; `width` (cuts), `wrap`, `lines` (at most) |
| `big` | `text`: digits and `:`, 9 rows tall (7 of ink, all digits the same width) |
| `sigil` | The host's sigil, 14x7 |
| `bar` | `value`: `memory`, `disk`, `battery`, `sun`, `moon`, `day`; `width`, `chars` (`"█░"`), `rest` (color) |
| `line` | `dir`: `down` / `across`; `length` (0: to the edge), `char` |
| `box` | `size`, `title`, `style`: `round`, `single`, `double`, `heavy`, `dashed`, `ascii` |
| `info` | fastfetch-like lines: `modules` (names or `{ "type", "key", "format" }`), `style` (the keys of `[cover.info]`) |
| `image` | See below |

**Data in texts**: `{cpu.name}`, `{time.hour}:{time.minute}`, `{memory.percent}`... the modules and fields
of `[[cover.module]]` (README, "The info"), plus `{athanor.*}` (`room`, `folder`, `exits`, `moon`, `sun`,
`light`, `course`, `sigil`, `memory`, `load`, `disk`, `awake`). `{#color}` changes the color, `{#bold}` and
`{#italic}` the style, `{#}` goes back to the layer's. A line whose data does not exist on this PC (no
battery, no git branch) is left out and the rest moves up. Texts are written once, when the tab opens.

### Images

`size` is in cells; each cell is 10x20 pixels of the image.

| Key | |
|---|---|
| `image`, `images` | Files, folders or patterns (`art/*.png`), relative to the design, with `~` and `%VARS%`. PNG, JPG, GIF, WebP, Sixel, video |
| `tint` | Paints it with one color (uses its transparency, or its brightness if it is opaque) |
| `hold`, `move`, `order` | With several: seconds of each, seconds of the transition, `shuffle` or `sequence` |
| `transition` | `dust`, `fade`, `burn`, `cut`, or a `.hlsl` |
| `shader` | Instead of `transition`: a `.hlsl` that draws it all the time (images are optional) |
| `params` | Constants for the shader, see below |
| `fps`, `passes`, `state` | Shader only |
| `style`, `effects` | The keys of `[cover.media]` (render, dither, colors...) and the names of `[[cover.effect]]` |
| `still`, `speed` | |

While an image holds, nothing runs. A transition costs a few milliseconds per frame, only while it is seen.

`dust` and `burn` take the param `HOT` (the color in flight); `dust` also takes `REACH` (how far it flies).

## Shaders

HLSL, Direct3D 11. Etherm puts [`common.hlsl`](../apps/etherm/src/shaders/design/common.hlsl) and the
`params` before the file. Colors are straight (not premultiplied) unless it says otherwise.

`params` become `#define`s: numbers, `true`/`false`, lists of 2 to 4 numbers (`float2`..`float4`) and colors
(`float3`). Give each one a default with `#ifndef`.

Always there: `Size`, `Time`, `Delta`, `Frame`, `Seed`, `Clock` (hour, minute, second, moon light), `Fg`,
`Bg`, `Accent`, `Ansi[16]`, `Images` (`image_at(i, px)`, `ImageSize[i]`), `sprite(i, cols, rows, frame, px,
zoom, flip)`, and `hash1`, `hash2`, `noise`, `fbm`, `curl`, `bayer`, `ease`, `ease_out`, `hsv`.

In an overlay `Time` counts from when it was put on (a new tab, another design, an edit of its files). After a
day it goes back to 0 and the overlay starts again, as if just put on (`Frame` 0, `State` all 0): a `float` no
longer holds milliseconds past that. Something saved as "at this second" (the next drop, when it went off) keeps
working.

### An image or a transition

Define one function that gives the color of a pixel:

```hlsl
float4 image(float2 px) {
    // Transition: image 0 leaves, image 1 arrives. It must start as 0 and end as 1.
    return image_at(noise(px / 40) < Progress * 1.1 ? 1 : 0, px);
}
```

Or, for particles, compute functions listed in `passes`, which write to `Out` and can share `Marks` (a grid
of integers that starts at 0 every frame) and `Next` (`state` float4s that last). See
[`dust.hlsl`](../apps/etherm/src/shaders/design/dust.hlsl). `Last` is the previous frame.

### An overlay

```json
"overlay": { "shader": "cat.hlsl", "images": "cat.png", "fps": 30, "state": 4, "params": { "DOT": 2 } }
```

A list of them is applied in order, each over the previous one. `"unfocused": "pause"` freezes it without the
focus; `"on": false` turns one off; `"audio": true` lets it hear the PC ([Sound](#sound)); `"people": true` lets it
see who is online ([People](#people)); `"active": 30` is its frame rate while the mouse moves over the window or
someone arrives or leaves.

```hlsl
float4 overlay(float2 px) {          // every pixel of the window, premultiplied
    float4 mine = float4(Accent.rgb, px.y > Grid.w - 4 ? 1 : 0);
    return behind(mine, px);         // or over(mine, term(px))
}
```

| | |
|---|---|
| `term(px)` | The terminal at that pixel. Reading it elsewhere bends the picture (CRT, waves) |
| `behind(c, px)` | `c` behind the text, with a clear edge around the letters. **Use it for anything that moves**: the text has to stay readable |
| `over(c, under)`, `ink(px)` | `c` on top; how much is written there |
| `Grid`, `Cell`, `Scale` | The text area (left, top, right, bottom), a cell's size, 1 = 96 dpi: multiply sizes by it. With its own design's cover centered, `Grid.x` is where the cover's column 1 went |
| `CoverOn`, `CoverRect`... | Where the tab's cover is, already found: [Where the cover is](#where-the-cover-is) |
| `Cursor`, `CursorPrev`, `CursorTime` | x, y, width, height; where it was; seconds since it moved |
| `KeyTime`, `Focus` | Seconds since the last key (a day before the first one); 1 with the focus |
| `Mouse` | x, y, seconds since it moved, 1 while pressed. Before it ever moves, and when it leaves the window: -1, -1 and a day |
| `Shell` | 1 while a command runs, seconds since it started or ended, last exit code, how many have ended (needs a prompt that tells the terminal, like oh-my-posh with `"shell_integration": true` in its theme; without it, all 0) |

To remember things (where the pet is, what it is doing), add a function that runs once per frame before the
pixels. It writes `Next[i]`; `overlay` reads the same as `State[i]`:

```hlsl
[numthreads(1, 1, 1)] void update() {
    float4 a = Next[0];
    a.x = a.x == 0 ? Grid.x : a.x + 40 * Scale * Delta;   // everything starts at 0
    Next[0] = a;
}
```

### Live overlays

`[live] overlay` (Settings → Cover → Live overlay) runs an effect **alongside** the cover design's own overlay,
over the whole terminal, all the time, with any cover or none.

`[cover] overlay`, from before Live overlay, decides which design draws **in place of** the cover design's own
overlay: `auto` (the default) is the design's own, `off` none. It still works, but an effect put there takes the
place of the cover's art, so Settings shows that row only when it is not `auto`, with a notice and **Move to
Live overlay** (`[live] overlay` = that design, `[cover] overlay` = `auto`, undoable). Etherm notes it in
`events.log` and never changes the file by itself.

| | Cover's overlay | Live overlay |
|---|---|---|
| Which design | `[cover] overlay` (`auto`: the cover design's) | `[live] overlay` (empty: none) |
| Order | First, over the terminal | Second, over what the first left |
| `Grid` | Shifted with the centered cover (see `Grid` above) | The whole text area |
| Render modes | `[cover] render`, `[cover.render_by_design]` | Never: always its default mode |
| `State`, images, params, `fps`, `Time` | Its own | Its own |
| `Mouse`, `Cursor`, `KeyTime`, `Shell`, `Focus`, sound | The same for both | The same for both |

**Draw order.** The cover's overlay draws first and the live one reads its result as `term(px)`. So `behind(c,
px)` in a live overlay keeps the cover's art in front, as it keeps the letters (`ink` is anything that is not the
background), and `over(c, term(px))` paints over both. When the cover scrolls away the cover's overlay finds no
marker cells and draws nothing, and the live one goes on over plain output.

**Frames.** The tab draws at the rate of the faster of the two, not at the sum: when it is one's turn, the other also
draws if less than 40% of its own period is left. A frame that is not the cover overlay's turn reuses what it drew
last (it is kept in a texture), and a frame that is not the live overlay's turn redraws it over the new picture
below with the same `Time`, `Delta` 0 and no `update`, so it does not move. With `"unfocused": "pause"`, each
pauses on its own; a window that is covered or minimized pauses both. Terminal output redraws both, as it always did.

The second overlay costs one more pass over the window: measured with `--check-design gargantua --live <name>`
at 164x46 on an RTX 5070 (median of 5 runs, per frame), gargantua alone 1.19 ms, with a live overlay that only
returns `term(px)` 1.26 ms, with `afterlight` 1.20 ms and with `gloamwater` 1.31 ms (1.23 ms alone).

The same design in both is drawn once. A design meant as a live overlay should draw behind text with `behind`,
keep `fps` as low as it looks right, and have no cover layers (or say `"live": true`).

### Where the cover is

An overlay that draws on its design's cover (a ship next to the log, a knight in the frame) needs to know where
that cover is: it moves up as the shell writes below it, it is centered in wide windows, it is redrawn by a
clear and by a resize, and it stops counting when a program writes over it. Etherm works
all of that out on the CPU from the cover's **marker cells** and gives it to every overlay:

| | |
|---|---|
| `CoverOn` | 1 while the tab's cover is on screen with its marker cells intact. 0 with no cover, with it scrolled away, or after a program wrote over its rows; then every other `Cover*` is 0 too |
| `CoverRect` | In pixels: left (the column of the markers), top (the row of marker 1), right (after the last thing written in the marker rows, cut parts included), bottom (after the last marker row). The top is above `Grid.y` when the cover scrolled up, and the right can pass `Grid.z` in a window narrower than the cover |
| `CoverLayout` | Which set of markers shows: 0 for `{##1a17NN}` (the wide cover, `ART_1A`), 1 for `{##1b17NN}` (the narrow one, `ART_1B`) |
| `CoverRow` | `int`: the grid row of marker 1, 0 at the top of the grid, negative once it scrolled above it |
| `CoverRows` | How many marker rows the cover has (its highest `NN`) |
| `CoverCol` | The grid column of the markers: how far the cover moved right to sit in the center |
| `CoverMine` | 1 when this overlay is the cover's own design (and so `Grid.x` is shifted with it); 0 for an overlay used with another design's cover, and always 0 in the live overlay |

`CoverRect` and `CoverRow` are the same thing in two units: `CoverRect.y = Grid.y + CoverRow * Cell.y`. The
cell is `Cell`, exact (also in the small preview of Settings): there is no need to measure it from the markers.

**Marker cells.** Put one in the first column of each row of the cover's art, colored `{##1a17NN}█` where `NN`
(hex, 01 to 28) is the row, counted from 1. A design with a second layout (a narrower window) uses `{##1b17NN}`
in that layout's layer (`from` / `upto`). Rows can be left without one; `NN` still says which row it is. The
overlay paints over them (they are never seen). See `sailboat`'s `design.json`.

**When the values change.** Etherm computes them once per change of the grid, together with the check that
the markers are intact: new output from the shell, scrolling the view, a resize, a new cover (a new tab, the
spare's refresh, a clear with `keep_on_clear`), a change of the centering. A frame of the overlay alone (no
output) reads the same values, and costs nothing to find them.

**Before 0.19** each overlay found the markers itself every frame: `update` read the column at `Grid.x`
pixel by pixel (`scan_marks`, 256 or 1024 threads with `Interlocked*` on `groupshared`) and `locate()` turned
the result into the art's place and the cell size. That still works: the marker cells are still in the grid,
invisible, with the same colors. Migrating removes the scan from every frame:

```hlsl
// Before (each frame): a scan of the marker column, then
//   locate(found, size);   // found: x, y, width, height of the art; size: the cell, measured
// After:
void locate(out float4 h, out float2 cell) {
    cell = Cell;                       // exact, no need to measure
    h = 0;
    if (CoverOn == 0) return;          // no cover, or a program wrote over it
    h = float4(CoverRect.x, CoverRect.y, (CoverLayout == 0 ? 104 : 64) * cell.x, CoverRows * cell.y);
}
```

- Delete `scan_marks` (or leave it empty) and its `groupshared` counters.
- An `update` that used many threads only for the scan (`[numthreads(256, 1, 1)]` followed by
  `if (id != 0) return;`) can run with `[numthreads(1, 1, 1)]`.
- `Grid.x` and `CoverRect.x` are the same for the cover's own overlay; `CoverRect.x` is also right for an
  overlay used with another design's cover.
- A design that should also work on an older Etherm keeps both under `#ifdef ETHERM_COVER` (defined from 0.19):
  the new `locate()` in the `#ifdef`, the scan in the `#else`.

`apps/etherm/scripts/migrate-cover-api.py <designs folder> <output folder>` does that to every design that has
the standard scan, writing copies (it never changes the input folder).

### Render modes

One drawing can be shown in several ways: a realistic render of a ship and the same ship in dots, a knight in
letters and rendered. Instead of two designs, one design with `modes`; Settings → Cover → Render picks one, and
each design remembers its own (`[cover.render_by_design] sailboat = "hd"`, which wins over `[cover] render`). `[cover]
render` is for the cover's design only: another design put in `[cover] overlay` takes only its own entry in
`render_by_design` (or its default mode), and a live overlay always its default mode.

```json
{
  "name": "Sailboat",
  "overlay": { "shader": "sailboat.hlsl", "params": { "DOT": 2 } },
  "cover": { "layers": [] },
  "mode": "dots",
  "generic": "hd",
  "modes": {
    "dots": { "label": "Dots" },
    "hd": {
      "label": "HD",
      "about": "The same ship, rendered.",
      "colors": { "sea": "#5E97A3" },
      "overlay": { "shader": "sailboat-hd.hlsl", "images": ["boat.png"], "params": { "DOT": null } }
    },
    "ink": { "label": "Ink", "from": "hd", "render": { "type": "ascii", "tint": "sea" } }
  }
}
```

- Each mode is a patch over the rest of the file ([JSON merge patch](https://www.rfc-editor.org/rfc/rfc7396)):
  objects are merged key by key, `null` removes a key, anything else (lists included) replaces it. A mode can
  change anything: `overlay`, its images and params, `colors`, the `cover` and its layers, `about`. A mode with
  only a `label` is the file as it is.
- Its own keys: `label` (its name in Settings), `from` (another mode applied first, one level) and `render`
  (one of the generic passes below, with options).
- `mode` is the default (without it, the first of `modes`). Asking for a mode the design does not have shows the
  default, with a warning.
- Files of every mode live in the same folder; give them different names (`knight.png`, `knight-hd.png`).

Every design also gets the **generic modes**, which redraw what its overlay draws over the terminal (the
terminal's own letters, and the clear edge `behind` leaves around them, stay as they are):

| Mode | |
|---|---|
| `original` | As the design draws it |
| `ascii` | Letters of 5x7 by brightness (`. : + - = * o % 8 @ #`), in the colors of the drawing |
| `dither` | Big pixels in 5 levels per channel (125 colors) with an 8x8 Bayer pattern: pixel art |
| `dots` | Round dots, bigger where it is lighter, in rows shifted by half |

They go over the mode named by `generic` (by default, the default mode): a realistic render is a better source
than one already made of letters. A mode of the design with the same name (`ascii`) replaces the generic one.
`render` in a mode tunes them: `{ "type": "ascii", "tint": "gold", "size": 2, "levels": 0 }`, where `tint` paints
it in one color (with `dither`, two: the background and that one), `size` makes cells bigger (0.5 to 8) and
`levels` is the dither's levels per channel (2 to 8; 0 uses the 16 colors of the scheme). It is one more pass
over the window: about 0.07 ms (`ascii`) and 0.03 ms (`dither`, `dots`) at 164x46 on a current graphics card.
Only the drawing is redrawn, not the panel beside it: what the overlay writes there (a clock, an altitude, a
heading tape, the rule that frames the panel) stays sharp. The drawing ends 2 columns before the first layer to
the right of the marker cells (`{##1a17NN}` and `{##1b17NN}`, one area for each set), or 2 rows before the first
one below them. With no markers on screen it ends 2 columns before the leftmost layer that is not in column 1;
with no layers beside the drawing, the whole window is redrawn. Blank layers (a space that marks the width) and
layers that start in the first 8 columns of the drawing (a hidden strip the overlay reads) do not count as the panel. Inside the drawing everything is redrawn,
lettering too: a design that wants a word sharp over its picture makes its own mode. Without an overlay there is nothing to redraw; images of the cover take the
closest `style` instead (characters, braille, or dithered pixels).

To merge two designs that already exist (`sailboat` and `sailboat-hd`) into one with two modes:
[`apps/etherm/scripts/merge-designs.py`](../apps/etherm/scripts/merge-designs.py) (it keeps a copy of both and
updates `etherm.toml`; `--dry-run` says what it would do).

### Sound

With `"audio": true` an overlay hears what the PC is playing (the default output, never the microphone; nothing is
stored or sent). Without it, or with nothing playing, all of this is 0:

| | |
|---|---|
| `Audio` | Volume, bass, mids, treble (0..1) |
| `Beat` | 1 on a beat and fading to 0 (~0.3 s), seconds since the last one, how many, 1 while something plays |
| `spectrum_at(t)` | How loud (0..1) from the lowest (`t` = 0, 40 Hz) to the highest (`t` = 1, 16 kHz). 64 bands: `Spectrum` |
| `wave_at(t)` | The wave (-1..1) along ~20 ms, steady on screen. 256 points: `Wave` |

Everything is relative to how loud it has been playing, so quiet music moves as much as loud music. Values rise at
once and fall slowly: use them as they come.

Below about −50 dBFS counts as nothing playing: hiss, a paused video's room tone or a quiet fan in a recording
leave everything at 0, `Beat.w` included. From there to −44 dBFS the values fade in. A beat is a jump in the bass
that stands at least 12 dB above what that bass played over the last second, so steady noise never beats, at
any volume.

```hlsl
float4 overlay(float2 px) {          // the border breathes with the bass
    float edge = min(min(px.x, px.y), min(Size.x - px.x, Size.y - px.y));
    return over(float4(Accent.rgb, Audio.y * smoothstep(40 * Scale, 0, edge)), term(px));
}
```

`--check-design` plays a pretend song (120 beats per minute) to these overlays, without making a sound. The images
of the cover do not hear: their frames are made ahead of time. A shader that should also work before Etherm 0.12
can ask `#ifdef ETHERM_AUDIO`.

### People

With `"people": true` the shader sees who is [online](etherm-online.md), up to 24 people. Without friends connected
there is one person, the user.

| | |
|---|---|
| `Online` | How many there are, the user's slot, the connection (0 off, 1 no answer, 2 connected) |
| `People[i]` | Slot `i`: look (0 to 5, which figure each one is is up to the design; -1 for an empty slot), state (0 here, 1 busy, 2 away), seconds since they arrived, seconds since they left (-1 while they are there; the slot empties at 8) |
| `person_letter(i, n)` | Letter `n` (0 to 15) of their nickname in ASCII, 0 after the last one |

An overlay with people rests (no frames of its own) in battery saver and over remote desktop. `#ifdef
ETHERM_PEOPLE` tells an Etherm that has this from an older one. The example is
[campfire](https://github.com/MartinSchubert04/dotfiles/tree/main/etherm/designs/campfire).

### A mascot without writing a shader

Copy the `mascot` design, put your sheet of sprites in it (a PNG with every frame the same size, read left to
right and top to bottom) and say in `params` which frames are what. With `[live] overlay = "mascot"` it lives
over any cover, which keeps its own art.

| Animation | Plays |
|---|---|
| `IDLE` | Doing nothing (the only one it needs) |
| `WALK`, `RUN` | Going somewhere, and in a hurry |
| `TYPE`, `BUSY` | While you type; while a command runs |
| `SLEEP` | Nobody there for `SLEEP_AFTER` seconds (90) |
| `DANCE` | While the PC plays something, one frame per beat (`"audio": true`; without `DANCE` it ignores the music) |
| `POKE`, `FAIL`, `DONE` | Once: a click on it, a command that failed, one that went well |

Each is `[first frame, how many, frames per second]`, frames counted from 0; a reaction takes a 4th number, how
many times it repeats. One that is missing uses the closest one (`RUN` → `WALK` → `IDLE`), and a missing reaction
does not happen.

| Param | |
|---|---|
| `SHEET` | `[columns, rows]`. `[1, 1]`: each image is a frame (`"images": "frames/*.png"`, up to 16) |
| `MOVE` | 0 stays at `HOME`, 1 walks along the bottom, 2 flies anywhere |
| `HOME` | `[0..1, 0..1]`: across and down |
| `DOT` | Screen pixels per pixel of the drawing |
| `SPEED`, `REST`, `BOB`, `HOP` | Pixels of the drawing per second; `[from, to]` seconds between walks; how much it floats; how high it jumps on a beat |
| `CURIOUS`, `FRONT`, `LOOKS_LEFT` | 0 / 1: goes to the cursor and the mouse; over the text; the drawings look left |
| `TINT` | One color for all of it |

Any other behavior (two that chase each other, one that follows the cursor, rain that falls when a command
fails): edit `mascot.hlsl` or write another shader; it is a file of the design like the rest. Several mascots:
make `overlay` a list.

Good manners:

- Return `term(px)` early far from what you draw: it runs for every pixel.
- 30 `fps` is enough for a pet; ambient effects work at 15 to 20.
- `update` runs as a single group on one corner of the graphics card, and the pixels wait for it. A loop
  of hundreds of steps in one thread (`[numthreads(1, 1, 1)]`) costs more than the whole drawing: give it
  256 threads and split the loop (`for (i = id; i < n; i += 256)`, results with `Interlocked*` on
  `groupshared`), then let thread 0 do the rest. Don't look for the cover in `update`: Etherm already
  did ([Where the cover is](#where-the-cover-is)).
- Only the overlay is drawn again between one output and the next; hidden, minimized and background tabs
  stop, and so does a window covered by a full-screen program (a game). It does not run on PCs without a
  graphics card.
- An overlay changes nothing of the terminal: copying, links and the mouse work the same.
