# Scripts: write your own effects

State on 2026-12-01. A **script** is a short program that works out what the lights show. You write it
in the editor in the web page, it runs inside the daemon, and the lights follow it as soon as you press
**Use**. Scripts can draw shapes (circles, rings, lines, gradients), work out a colour for every LED, and
read the sound playing on your computer.

The language is [Rhai](https://rhai.rs): small, safe, and it looks like JavaScript or Rust. You do not need
to know it already. The examples below and the six that ship with the program are the way in.

## Start here

1. In the left column open **Scripts**. Type a name, choose an example in the menu (**Sound bars**, **Bouncing
   ball**, **Plasma** ...) or "Start from an empty script", and press **New script**.
2. The editor opens. It checks the script a moment after you stop typing and says "Works" or shows the mistake
   with its line number. **Save** keeps it.
3. **Use in the picked layer** shows it on the lights. The script becomes the effect of the layer you picked, so
   it stacks, blends and targets devices like any other effect (see [Layers](../README.md#layers)).
4. Keep the editor open and edit while the lights run: every time you save, the lights change. A mistake never
   turns the lights off: **the last version that worked keeps running** and the page shows what is wrong.

## Two ways to write an effect

A script defines `draw`, `pixel` or both.

### `draw(g, f)`: paint on a canvas

`draw` is called once per frame. `g` is a canvas, 320 wide and 200 high, that you paint shapes on. **The canvas
keeps what you painted**, so you decide how a frame ends: `g.clear(...)` starts clean, `g.fade(0.9)` keeps 90 %
of the last frame and gives you trails. The lights then show the part of the canvas under each LED, the same
plot the other effects use.

```rhai
fn draw(g, f) {
    g.clear(rgb(0, 0, 0));
    g.circle(160, 100, 30 + 20 * sin(f.time * 2), hsv(f.time * 40, 1.0, 1.0));
}
```

### `pixel(x, y, f)`: a colour for every LED

`pixel` is called for every LED, with its position on the canvas (`x` 0 to 320, `y` 0 to 200), and returns that
LED's colour. It suits patterns that are a formula, like plasma or a radar sweep.

```rhai
fn pixel(x, y, f) {
    hsv(x * 0.5 + f.time * 60, 1.0, 1.0)
}
```

If a script has both, `pixel` wins. If it has neither, it says so.

## The frame, `f`

| Name | What it is |
| --- | --- |
| `f.time` | seconds since the effect started |
| `f.dt` | seconds since the last frame |
| `f.width`, `f.height` | the canvas size (320 by 200) |
| `f.level` | how loud the sound is, 0 to 1 |
| `f.bass`, `f.mid`, `f.treble` | the sound split in three, 0 to 1 |
| `f.beat` | 1 at a drum hit, falling back to 0 |
| `f.bands` | the sound in 16 bands (an array), low to high |
| `f.band(i)` | one band, `i` from 0 to 15 (0 outside that) |
| `f.param("name")` | the value of a setting you declared (see below) |
| `f.remember("name", value)` | keep a value between frames (up to 64 things) |
| `f.recall("name", default)` | get it back, or `default` if it was never kept |

Without sound playing, the sound values are 0. See [Sound](#sound).

## The canvas, `g` (in `draw`)

Colours are described under [Colours](#colours). Positions and sizes are in canvas units; decimals are fine and
edges are smooth.

| Call | What it does |
| --- | --- |
| `g.clear(colour)` | fill the whole canvas |
| `g.fade(k)` | multiply what is there by `k` (0 to 1): 0.9 leaves trails, 0 wipes it |
| `g.blend(mode)` | how the next shapes mix with what is there: `"normal"`, `"add"`, `"multiply"`, `"screen"` |
| `g.dot(x, y, colour)` | one point |
| `g.rect(x, y, w, h, colour)` | a rectangle from its top left corner |
| `g.circle(x, y, radius, colour)` | a filled circle |
| `g.ring(x, y, radius, thickness, colour)` | a circle's outline |
| `g.line(x1, y1, x2, y2, thickness, colour)` | a line |
| `g.triangle(x1, y1, x2, y2, x3, y3, colour)` | a filled triangle |
| `g.glow(x, y, radius, colour)` | a soft round light that fades to nothing at the edge |
| `g.gradient(x, y, w, h, from, to, angle)` | a blend from one colour to another across a rectangle; `angle` in degrees (0 = left to right, 90 = top to bottom) |
| `g.at(x, y)` | read the colour already painted at a point |
| `g.width`, `g.height` | the canvas size |

A colour with **alpha** below 1 paints see-through, so `rgb(255, 0, 0).alpha(0.3)` is a faint red. After
`g.blend("add")` shapes add light instead of covering, which is what you want for glows. The mode stays until
you change it, and it starts as `"normal"` on every frame.

## Colours

| Call | Result |
| --- | --- |
| `rgb(r, g, b)` | red, green, blue, each 0 to 255 |
| `rgba(r, g, b, a)` | the same with alpha 0 to 1 |
| `hsv(h, s, v)` | hue in degrees (any number: 360 is a full turn), saturation and brightness 0 to 1 |
| `hsva(h, s, v, a)` | the same with alpha |
| `color("#ff8800")` | from hex text |
| `mix(a, b, t)` | a colour between `a` (t = 0) and `b` (t = 1) |
| `c.alpha(a)` | the same colour with a new alpha |
| `c.dim(k)` | the colour scaled darker (`k` 0 to 1) |
| `c.r`, `c.g`, `c.b`, `c.a` | read parts back (r, g, b 0 to 255; a 0 to 1) |

`pixel` returns a colour. Alpha is ignored there: the LED shows the colour as is.

## Maths

`sin cos tan asin acos atan atan2 sqrt abs floor ceil round exp ln fract sign pow min max hypot clamp lerp
smoothstep dist radians degrees int float`, plus `PI()` and `TAU()` (a full turn in radians). They take whole
numbers or decimals, so `max(f.bass, 0.2)` and `min(3, 2.5)` both work.

- `clamp(x, lo, hi)`, `lerp(a, b, t)`, `smoothstep(from, to, x)` (an S-shaped 0 to 1), `dist(x1, y1, x2, y2)`.
- `noise(x, y)`: smooth random-looking values between 0 and 1. The same point always gives the same value; move
  the point over time to make something drift. `random()` is 0 to 1 and `random_range(lo, hi)` between two
  numbers.
- Loops accept decimals: `for i in 0..f.param("count")` works even though a setting is a decimal.

Rhai itself gives you `let`, `if`, `else`, `for`, `while`, `loop`, `fn`, arrays (`[1, 2, 3]`), maps (`#{a: 1}`),
strings and `%`. Its [language book](https://rhai.rs/book/language/) is the reference for those.

## Settings: `// @param`

A comment line starting with `@param` becomes a control in the page, so you can change a number while it runs
without editing the script:

```
// @param name "Label" number 0 10 3        a slider: smallest, largest, starting value
// @param hue "Colour" hue 200              a hue picker, in degrees
// @param flash "Flash on the beat" bool true
// @param tint "Tint" color #ff2d55
// @param shape "Shape" list wave|pulse|rain wave      choices separated by |, then the starting one
```

Read it with `f.param("name")`: a number for `number` and `hue`, true or false for `bool`, a colour for `color`
(use it directly, `g.rect(0, 0, 10, 10, f.param("tint"))`) and text for `list` (`if f.param("shape") == "wave"`).
Names are lowercase letters, digits and `_`, and not `script`. A script can have 16 settings. A mistake in a
`@param` line is shown with its line number and the rest of the script still runs. Changing the lines changes
the controls on the next save and keeps the values you set for settings that still fit.

## Sound

If a script reads `f.level`, `f.bass`, `f.mid`, `f.treble`, `f.beat`, `f.band(...)` or `f.bands`, OpenLumen
listens to the sound while the script is shown, like the built-in sound effects (see the README's
[Sound-reactive effects](../README.md#sound-reactive-effects) for the source choice and what is kept: nothing
is recorded). A script that does not read them does not make anything listen. The decision is made from the
text, outside comments, so a sound value inside a comment does not count.

The numbers are already adjusted to the loudness of the song, so a quiet track and a loud one move the lights
about equally. Without a source, or in silence, they are 0.

## Looking after the lights, and yours

A script is **sealed in**. It cannot read or write a file, reach the network, read the clock, load a module or
run text as code (`eval` is off). Anything it prints is dropped. It is limited so that a mistake cannot freeze
the program:

- a **frame** can run about 500,000 steps, so an endless loop is stopped and the page says the script "ran for too
  long in one go". A `draw` that finishes but takes more than 100 ms is reported ("draw took N ms"). A `pixel` that
  needs more than 100 ms for one frame's LEDs is stopped, the rest of that frame is dark, and the page says so;
- strings up to 4096 characters, arrays up to 2048 items, maps up to 256, function calls 32 deep;
- a script up to 64 KB, 50 scripts in total.

When a script fails, **the lights keep going**: while you are editing, the last good version keeps running; if
there never was one, the effect is dark. The page shows the message with the line number and column. The same
goes for a `@param` mistake. Fix it, save, and it runs again.

## Where scripts live

Each script is a plain text file, `scripts/<name>-<number>.rhai`, in the folder next to the settings file, with
the name on its first line (`//! name: Sound bars`). You can open and back them up like any text file. They are
loaded when the daemon starts. A preset or layer that uses a script remembers it by name: if that script is
deleted, the layer is dark until you add one with that name again, and it picks it up straight away.

## Cookbook

**Trails.** Fade a little each frame and paint on top:

```rhai
fn draw(g, f) {
    g.fade(0.9);
    g.dot(160 + 120 * sin(f.time), 100 + 60 * sin(f.time * 1.7), rgb(255, 255, 255));
}
```

**Colour that follows the bass.**

```rhai
// @param hue "Colour" hue 300
fn draw(g, f) {
    g.clear(hsv(f.param("hue"), 1.0, 0.1 + f.bass * 0.9));
}
```

**A flash on the beat that fades by itself.** `f.beat` already falls back to 0, so it is a smooth envelope:

```rhai
fn draw(g, f) {
    g.clear(rgb(0, 0, 0));
    g.glow(160, 100, 40 + f.beat * 200, rgb(255, 255, 255).alpha(f.beat));
}
```

**A rainbow along the plot, per LED.**

```rhai
fn pixel(x, y, f) {
    hsv(x * 0.6 - f.time * 80, 1.0, 1.0)
}
```

**Soft moving blobs from noise.**

```rhai
fn pixel(x, y, f) {
    let n = noise(x * 0.02 + f.time * 0.3, y * 0.02);
    hsv(200 + n * 120, 1.0, smoothstep(0.35, 0.8, n))
}
```

**Keeping a value between frames.** A ball that drifts to the right and starts again:

```rhai
fn draw(g, f) {
    g.fade(0.8);
    let x = f.recall("x", 0.0) + 120.0 * f.dt;
    if x > 320 { x = 0.0; }
    f.remember("x", x);
    g.circle(x, 100, 12, hsv(x, 1.0, 1.0));
}
```

## The shipped examples

| Name | Style | What it shows |
| --- | --- | --- |
| Sound bars | draw, sound | 16 bars, `f.band(i)`, three settings |
| Beat rings | draw, sound | `f.beat`, `remember`/`recall`, `g.ring`, trails |
| Bouncing ball | draw | a helper function, `g.glow`, `g.fade` |
| Plasma (per LED) | pixel | sums of `sin`, `hsv` from a formula |
| Radar sweep | pixel | `atan2` and `dist` for angle and distance |
| Fireflies | draw | `noise` for drifting lights |

They are in `crates/lumen-core/scripts/`, built into the program, and are the same text the editor offers.

## Good to know

- Positions are on the **canvas plot**, not on a device. A device sits where you put it on the plot (see the
  README), and sees the canvas under its LEDs. Devices with a few LEDs see a few points of your picture; very
  small shapes can fall between them.
- A `pixel` script is called for every LED on every frame. Rhai is fast but not instant: a few hundred LEDs is
  fine, many thousands of LEDs with a long formula may not keep 60 frames per second. `draw` costs the same
  however many LEDs there are. Measure it on your own set-up (the page shows the frame rate).
- This feature is new and has been tested with a made-up OpenRGB device and a demo sound, **not on a real
  Windows PC with real devices yet**.
- Rhai's licences are MIT OR Apache-2.0, but it brings in a small MPL-2.0 crate: see
  [licences.md](licences.md#the-exceptions).
