# OpenLumen

An open-source RGB lighting engine for your own PC, with a web control panel.

Pick an effect, place your devices on one shared canvas, and every light follows it:
fans, strips, keyboard, mouse, RAM, all moving as one picture. It is a personal,
clean-room project in the spirit of SignalRGB (see [Clean-room statement](#clean-room-statement)).

```
                 effect (colour of any point on a 320x200 canvas)
                              |
        each LED samples the canvas where you placed its device
                              |
                 brightness  ->  gamma  ->  latest frame per device
                              |
              +---------------+----------------+
              |                                |
        OpenRGB server(s)                 virtual devices
   (your actual hardware, over TCP)       (to try things out)
```

The daemon (Rust) does the work. The web UI (React) only draws the plot and sends
your changes. Close the browser tab and the lights keep going.

## Status

Version 0.1. What is solid, and what is not:

| | |
|---|---|
| Built in | Rust daemon, OpenRGB client, Govee lights over the LAN, 10 effects (one shows your own pictures, two follow sound, one runs your own scripts), layers, a script editor, web UI, REST + WebSocket API |
| Tested | 396 Rust tests, 81 web unit tests, browser walk-throughs against the real daemon with a pretend OpenRGB and a pretend Govee light |
| **Not tested** | A real Govee light (only a pretend one). A real OpenRGB server and real hardware. The OpenRGB client was written from OpenRGB's published protocol and checked against a mock server written for this project. |
| **Not tested** | Windows and macOS. Everything was built and run on Linux. The code has no Linux-only parts, but nobody has tried yet. |
| Not built yet | Running SignalRGB-style HTML "lightscript" effects (your own scripts use Rhai instead), talking to USB devices directly, login (see [Roadmap](#roadmap)) |

So: expect it to work with the built-in virtual devices today, and treat the first
run against your real hardware as the real test. Please read
[Good to know](#good-to-know) before you do.

## Quick start

You need [Rust](https://rustup.rs) (1.80 or newer; built with 1.97) and
[Node.js](https://nodejs.org) (22 or newer) once, to build.

```sh
# 1. Build the web UI (once, and again after changing web/).
#    Skip this if the folder web/dist already exists, as it does in the zip.
cd web
npm install
npm run build
cd ..

# 2. Run the daemon with virtual demo devices
cargo run -p lumen-daemon --release -- --sim
```

Open <http://127.0.0.1:7878>. You should see five virtual devices (two fans, a
keyboard, a mouse, a LED strip) lit by an effect. Click an effect on the left, drag
a device on the plot, change a slider on the right.

The Devices list also shows an OpenRGB connection that is "not answering". That is
expected until OpenRGB runs (see below); remove it with **Remove** if it bothers you.

The release binary is `target/release/openlumen` (`openlumen.exe` on Windows). It
finds the built UI in `web/dist` on its own when it sits inside the repository; to
keep it elsewhere, copy the `web/dist` folder next to it as `web`, or pass `--web-dir`.

### With your real hardware

OpenLumen does not talk to USB devices itself yet. It talks to
[OpenRGB](https://openrgb.org), which already supports a very large range of hardware.

1. Install OpenRGB and make sure it sees your devices (follow its own instructions
   for your hardware and operating system).
2. In OpenRGB open the **SDK Server** tab and press **Start Server**. The default
   port is 6742.
3. Start OpenLumen **without** `--sim`:

   ```sh
   cargo run -p lumen-daemon --release
   ```

The default settings already contain one connection to OpenRGB on this computer
(`127.0.0.1:6742`). If OpenRGB is not running, the Devices list says so and the
connection keeps retrying: start OpenRGB whenever you like and the devices appear.

OpenRGB can also run on another computer. In the UI press **Add connection**, choose
**OpenRGB server**, and enter that computer's address. You can have several
connections at once; each one is independent.

### Checking what OpenRGB sees

If a device is missing, or drawn in the wrong place, run the probe first:

```sh
openlumen --probe                    # OpenRGB on this computer
openlumen --probe 192.168.1.20:6742  # OpenRGB on another computer
```

It asks OpenRGB for its device list and says what OpenLumen would do with each device: which
ones it can light, how it would draw their LEDs, and what looks wrong. It only reads. It never
switches a mode or sends a colour. A short report is printed and a full one is saved to
`openlumen-probe.json` (serial numbers are left out). If a device is missing from this report
too, the cause is on OpenRGB's side: check its own Devices tab.

**Windows: USB devices show up, RAM and motherboard do not.** USB devices are the easy part.
RAM and motherboard lighting are reached over SMBus, which needs OpenRGB to run as
administrator and its low-level driver to load. Start there. Read OpenRGB's Log Console for
driver errors, and check whether Windows Security quarantined the driver. Some RAM kits only
appear after the maker's own software (for example MSI Center) has been run once. OpenRGB's
[FAQ](https://openrgb-wiki.readthedocs.io/en/latest/Frequently-Asked-Questions/) covers the
basics, but its driver advice may be out of date. The probe says "None of the N listed devices
is RAM, and none is on I2C/SMBus" when this is what is happening.

**A motherboard is listed but has 0 LEDs.** Addressable headers (for example `JARGB 1`) start at
0 LEDs until OpenRGB is told how many are plugged in. Set each zone's size in OpenRGB first, using
its [resize guide](https://openrgb.org/resize.html). OpenLumen skips a device until it has LEDs,
and the probe says which zones can be resized.

### Fans, coolers and strips on one lighting header

A lighting header on a motherboard drives a whole chain as one long list of LEDs. In the UI,
select the device and use **Parts** (right side, under the device settings) to split it: one line
per fan or strip, written as `name, first LED, last LED, ring or strip`, for example

```
Fan 1, 1, 16, ring
Fan 2, 17, 32, ring
Strip, 33, 62, strip
```

LEDs are numbered from 1 in the order the device lists them, and both ends count, so `Fan 1, 1, 16`
is the first sixteen LEDs. The editor shows which LEDs each header of the device covers. Each part
then shows up as its own device that you can place on the plot. To find out which part is which,
switch the other parts off with their **Lit** switch. Parts are saved in the settings file (as
`first`, counted from 0, and `count`) and can be changed any time.

**Setup tools** (they light your real LEDs, but only while you use them, and let go by themselves
after about 20 seconds if you close the page):

- **Find where each part starts and ends** (button above the list). Pick a header, then move
  along its LEDs with the slider or the +1 / +10 buttons. The LEDs you point at stay lit, the rest
  of that device goes dark, so you can see where one fan finishes and the next one begins. By
  default it lights everything from the next free LED up to the one you are on ("the part so far").
  Give the part a name and shape, press **Add**, and it is appended to the list; then go on to the
  next one. Press **Apply** when the list is complete.
- **Rings: top and direction** (appears under the list for every ring). A ring's LEDs are a
  chain that starts somewhere and runs one way round. **Show direction** lights the first LED red,
  the second green and the third blue, so you can see which way it goes: choose clockwise if red,
  green, blue runs the way a clock's hands go, otherwise counter-clockwise. Then step **Top LED**
  until the single LED that lights is at 12 o'clock as you look at the fan. The picture on the plot
  then matches the real fan, and effects such as a spinning gradient turn the right way.

In the text list these are written after `ring`: `Fan 1, 1, 12, ring, top 4, counter-clockwise`
(`top 4` is the fourth LED of that part). Both are saved with the part.

### Govee lights

OpenLumen can drive Govee lights over your Wi-Fi, with no account and no internet, through Govee's own
LAN control. Each light shows up as **one device with one LED** that you place on the plot like any
other, and it takes the colour the effect has where it sits.

1. In the **Govee Home** app, open each light's **Device Settings** and switch on the **LAN switch**.
   Only some models have it. If a model on Govee's supported list shows no switch, unplug the light,
   plug it in again and wait about half an hour.
2. In OpenLumen press **Add connection** and choose **Govee lights**. The lights are found by
   themselves within a few seconds and appear under the connection. Name the addresses of the lights
   only if they are not found (some networks do not carry the search message); your router's device
   list shows them.
3. Move each light to where it should sit on the plot. Use layers to give a light its own effect.

What to know: the light is told its colour **at most ten times a second** (Govee does not say how
fast a light can take it), so fast effects look steppier than on a strip. Before OpenLumen changes a
light it asks the light how it is, and **puts it back that way when OpenLumen stops**. OpenLumen
listens on UDP port 4002 while a Govee connection exists, so Windows may ask whether to allow it
through the firewall. A single colour is all a light is given: the parts of a strip cannot be lit
one by one. It has been tested against a pretend Govee light, **not against a real one yet**. The
protocol facts and their source are in [docs/govee-notes.md](docs/govee-notes.md).

### Presets and layouts

In the left column, **Presets** saves the current look (the effect with all its settings, plus the
master brightness and gamma) under a name, and **Layouts** saves where every device sits on the
plot, which are lit, and how devices are split into parts. Click a saved name to apply it; Delete
asks twice. Saving under a name that exists replaces it.

### Layers

A **layer** is one effect laid over the layers below it. In the left column, **Layers** lists them
top first (like layers in a design tool); **Add layer** puts a new one on top. Pick a layer and the
effect list and settings below it change that layer. Each layer has:

- an **on/off switch**, so you can try a look with and without it;
- a **blend mode**: *Normal* covers what is below it (as much as its opacity says), *Add* adds light
  (good for a glow over a background), *Multiply* darkens and lets black cut holes (good as a mask),
  *Screen* lightens and lets black change nothing;
- an **opacity**, 0 to 100 %. On the bottom layer it simply dims;
- **Shows on**: every device, or only the devices you tick. Ticking a device that is split into parts
  has a "(all parts)" entry for the whole thing, and each part can be ticked on its own. A device
  that no layer shows on stays dark.

For example: a slow rainbow on the bottom layer for everything, and on top a solid colour with *Add*
at 40 % that shows only on the fans. **Move up** and **Move down** change the order; **Remove**
asks twice and the last layer cannot be removed. There can be 16 layers.

**Presets** save the whole stack (all layers, with their blend, opacity and targets), and applying
one restores it. A preset or settings file from before layers existed has one effect: it loads as one
layer. In the settings file the layers are `layers`, bottom first, and `effect` keeps naming the
bottom layer's effect; if `layers` is there it wins.

### Sound-reactive effects

Two effects follow the sound playing on your computer (they are marked ♪ in the effect list):

- **Spectrum**: bars that dance to the music, low sounds on the left and high on the right, with
  **Sensitivity**, **Smoothing**, a **Start Hue** and **Colour Spread** across the bars, and
  **Mirror from the middle** (bass in the middle, treble at both edges). The bars rise from the bottom
  of the plot, so a device near the top only lights when the bars get tall: move it down on the plot, or
  raise the sensitivity.
- **Sound Pulse**: one colour that breathes with the music. **React to** picks what drives it: volume,
  bass, mid, treble or the beat (a flash on each drum hit). **Minimum Brightness** is how bright it
  stays in quiet music (in complete silence it is dark), and **Cycle the colour** drifts round the
  colour wheel.

Either can be a layer of its own, so a Spectrum on top of a slow rainbow with *Add* works well.

Under the settings, **Sound** says what OpenLumen is listening to and lets you choose: **Sound playing on
this computer** (whatever comes out of your speakers or headphones; on Windows this is a "loopback"
recording of the default output device, so it follows the sound without a microphone and moves along if you
plug in headphones) or **Demo sound**, a made-up piece of music for trying the effects with nothing
playing. OpenLumen listens **only while a layer that follows sound is shown**; with none, nothing is
captured. It does not record or keep any sound: each moment is turned into a few numbers (how loud, bass,
mid, treble, 16 bands, a beat) and thrown away. The sound analysis is automatic-gain, so a quiet song and a
loud one move the lights about equally.

Listening to the computer's own sound is built into the **Windows** version only. On other systems the
panel says so and the Demo sound still works. The Windows part has been compiled but not yet tried on a real
Windows PC by its author: if it says it cannot listen, the message tells you what Windows answered.

### Pictures and animated GIFs

Choose the **Picture** effect, then **Upload a picture** in its settings (PNG, JPEG, GIF, WebP,
whatever your browser can show). The lights then show the part of the picture that sits under each
LED on the plot. Settings:

- **Fit**: *cover* fills the canvas and crops the picture, *contain* shows all of it with dark
  bars, *stretch* squashes it to the canvas.
- **Zoom**, **Move Left / Right**, **Move Up / Down**: pick which part of the picture the lights see.
- **Scroll Left / Right**, **Scroll Up / Down**: let the picture drift, in percent of the picture
  per second. Scrolling repeats the picture so it never runs out. **Repeat the picture** does the
  same without scrolling.
- **Animation Speed**: for an animated GIF, in percent of normal speed (0 holds the first frame).

Your browser reads the file and shrinks it first (a still to at most 800 pixels on its longest
side, an animation to 480 and at most 120 frames), then sends plain pixels to the daemon, which keeps
them in the `images` folder next to the settings file. So the picture keeps playing with no
browser open, and it is still there after a restart. Nothing leaves your computer. A browser
without animated-GIF support (the page tells you) uses only the first frame. Uploading a file under
a name that exists gives it a new name instead of replacing the old one; **Delete** asks twice.
Limits: 24 pictures, 24 MB each, 160 MB together.

### Scripts: your own effects

Write an effect in code, in the page, and watch it run on the lights. A **script** can draw shapes (circles,
rings, lines, glows, gradients) on a canvas, work out a colour for every LED from a formula, and read the
sound playing on your computer. The language is [Rhai](https://rhai.rs), which looks like JavaScript.

In the left column open **Scripts**, type a name, choose an example (Sound bars, Beat rings, Bouncing ball,
Plasma, Radar sweep, Fireflies) or an empty script, and press **New script**. Edit, then **Use in the picked layer**. A
script is one layer's effect, so it stacks with the others like any effect.

```rhai
// @param hue "Colour" hue 200
// @param size "Size" number 10 120 60

fn draw(g, f) {
    g.fade(0.9);                                  // keep 90 % of the last frame: trails
    let x = 160 + 120 * sin(f.time);
    g.glow(x, 100, f.param("size") + f.bass * 80, hsv(f.param("hue"), 1.0, 1.0));
}
```

- `draw(g, f)` paints on a 320 by 200 canvas that keeps what you painted; `pixel(x, y, f)` returns the colour
  of one LED at its position. `f` holds the time, the sound (`level`, `bass`, `mid`, `treble`, `beat`, 16
  `bands`) and your settings.
- A `// @param` comment line becomes a slider, hue picker, switch, colour or list in the page.
- Edit while it runs: each save changes the lights. A mistake never turns them off: **the last version that
  worked keeps running** and the editor shows the line that is wrong.
- Scripts are sealed in: no files, network, clock or modules, and an endless loop is stopped. They are plain
  text files in `scripts/` next to the settings file. Limits: 64 KB each, 50 scripts, 16 settings each.
- Sound is listened to only while a shown script reads it, like the Spectrum effect.

The whole language of effects, with a cookbook, is in [docs/scripting.md](docs/scripting.md). It is new:
it has been tested against a pretend OpenRGB and a demo sound, not yet on a real PC.

## Using it

| Where | What you do |
|---|---|
| Left, **Layers** | The stack of effects: add, switch off, blend, set opacity, choose which devices each shows on, reorder. |
| Left, **Effects** | Choose the effect of the layer picked above. |
| Left, **Devices** | See every connection and device. Switch a device off with its switch. Add or remove connections. |
| Centre, the plot | Your devices on the canvas. Drag to move, drag the corner to resize. Shift snaps to a grid of 5. With a device selected: arrow keys nudge by 1 (Shift: 10), `+` and `-` resize. |
| Right, top | The settings of the picked layer's effect. **Reset** puts them back to the defaults. |
| Right, below | The selected device: on/off, exact X and Y, size, brightness. |
| Top bar | Master brightness. The gear opens gamma, effect frame rate and device update rate. |

The plot is a lighting plan. What you see under the devices is the canvas the effect
paints; each small circle is one LED, filled with the colour it is actually being sent.

The lamp next to a connection: filled = connected, pulsing = connecting, red ring =
trouble (the message under it says what to do).

## Settings file

Everything you change is saved, a moment later, to one JSON file:

| System | Default location |
|---|---|
| Linux, macOS | `$XDG_CONFIG_HOME/openlumen/config.json`, or `~/.config/openlumen/config.json` |
| Windows | `%APPDATA%\openlumen\config.json` |

You can edit it by hand while the daemon is stopped. Missing fields take their
defaults and out-of-range numbers are clamped.

```json
{
  "listen": "127.0.0.1:7878",
  "fps": 60,
  "device_fps": 30,
  "restore_on_exit": true,
  "brightness": 1.0,
  "gamma": 1.0,
  "backends": [
    { "kind": "openrgb", "id": "openrgb", "host": "127.0.0.1", "port": 6742 },
    { "kind": "openrgb", "id": "desk-pc", "host": "192.168.1.20" },
    { "kind": "govee", "id": "govee", "addresses": ["192.168.1.23"] }
  ],
  "effect": { "id": "plasma", "params": { "speed": 4 } },
  "audio": { "source": "system" },
  "layers": [
    { "name": "Base", "enabled": true, "effect": { "id": "plasma", "params": { "speed": 4 } }, "blend": "normal", "opacity": 1.0, "targets": [] },
    { "name": "Glow", "enabled": true, "effect": { "id": "solid", "params": { "color": "#ff0000" } }, "blend": "add", "opacity": 0.4, "targets": ["openrgb:msi-mystic-light~fan-1"] }
  ]
}
```

`device_fps` is the most updates per second any one device receives. If a controller
flickers or lags, lower it; the effect itself keeps running at `fps`.

## Command line

```
openlumen [OPTIONS]

  --config <FILE>      settings file (default: see above)
  --listen <IP:PORT>   address to listen on (default 127.0.0.1:7878)
  --web-dir <DIR>      folder with the built web UI
  --sim                also run the virtual demo devices (not saved)
  --no-save            do not write the settings file
  --keep-lights        when stopping, leave the lights as they are (do not put devices back
                       in the mode they were in before)
  --probe [HOST:PORT]  check what an OpenRGB server lists, print a report and exit
                       (default 127.0.0.1:6742; nothing is sent to any device)
  --probe-out <FILE>   where --probe saves its full report (default openlumen-probe.json)
  --probe-raw          also save each device's raw bytes in that report (may contain serial numbers)
  -v, -vv              more logging
```

Do not change `--listen` to anything but a loopback address unless you have read
[Security](#security).

## Good to know

- **One program per device.** Close SignalRGB, iCUE, Armoury Crate, Razer Synapse and
  similar while OpenLumen is controlling the same lights; they overwrite each other.
- **OpenRGB owns the hardware.** If a device misbehaves, test it in OpenRGB itself
  first. OpenLumen asks OpenRGB to put each device in its per-LED mode (Direct or
  Custom) and then streams colours, like any OpenRGB client.
- **Off means dark.** Switching a device off in OpenLumen sends it black, once, and
  then leaves it alone. To let another program have a device, stop OpenLumen or remove
  the connection.
- **Devices are put back when OpenLumen stops.** Before OpenLumen switches a device to its per-LED
  mode it remembers the mode the device was in (a rainbow set in OpenRGB, the motherboard's own
  effect, ...). When you stop OpenLumen with Ctrl+C, or close its console window on Windows, it asks
  OpenRGB to put each such device back in that mode first. Start with `--keep-lights` (or set
  `"restore_on_exit": false` in the settings file) to leave the lights as they are instead. A
  device that was already in a per-LED mode has nothing to put back and keeps its last colours.
  If OpenLumen is killed (power cut, task manager), nothing is restored. Tested against a pretend
  OpenRGB server; not yet against real hardware.
- **Try one device first.** Switch the others off in the Devices list, check that it
  behaves, then enable the rest.
- **Devices are remembered by name.** OpenRGB gives no permanent id to its devices, so
  OpenLumen keys positions on the device name (plus serial or location if two devices
  share a name). Renaming a device in OpenRGB makes OpenLumen treat it as new.

## Security

OpenLumen has **no login**. It is safe only because it listens on `127.0.0.1`, which
only programs on the same computer can reach. Two checks stop a web page you happen
to have open from using that door: requests must carry a loopback `Host`, and a
browser `Origin` must be OpenLumen itself (or the Vite dev server). The details, and
what that does not protect against, are in [docs/security.md](docs/security.md).

A Govee connection also listens on UDP port 4002 on every network adapter, to hear the lights
answer; see [docs/security.md](docs/security.md) for what that allows.

If you put it on your network (`--listen 0.0.0.0:7878`), anybody on that network
can change your lights. Put it behind a reverse proxy that does authentication, or
do not do it.

## Development

```
crates/lumen-core      effects, layout, scene, parameters (no I/O)
crates/lumen-openrgb   OpenRGB SDK client (protocol, controller parsing, mock server in tests)
crates/lumen-daemon    engine thread, hub, backends, REST + WebSocket API, persistence
web/                   React 19 + Vite + TypeScript + Tailwind 4 UI
docs/                  architecture, API, protocol notes, security, SignalRGB notes
```

```sh
cargo test --workspace                    # 120 tests, a few seconds
cargo clippy --workspace --all-targets
cargo fmt --all --check

cd web
npm test                                  # 29 tests (pure logic: geometry, throttle, frame decoder)
npm run typecheck
npm run dev                               # http://localhost:5173, proxies /api and /ws to the daemon

python3 web/e2e/ui_smoke.py               # drives the UI in headless Chrome against a real daemon
                                          # (needs Playwright for Python and Chrome; see the file header)
```

For UI work, run the daemon (`cargo run -p lumen-daemon -- --sim`) and `npm run dev`
side by side. The dev server proxies to `127.0.0.1:7878`; set `OPENLUMEN_DAEMON` to
point it somewhere else.

More:

- [docs/architecture.md](docs/architecture.md): how a frame travels, threads, decisions, how to add an effect or a backend
- [docs/govee-notes.md](docs/govee-notes.md): the Govee LAN messages OpenLumen uses, and where they come from
- [docs/scripting.md](docs/scripting.md): write your own effects in code: the language, the canvas, sound, settings, a cookbook
- [docs/api.md](docs/api.md): every REST endpoint, the WebSocket messages and the binary preview format
- [docs/openrgb-protocol-notes.md](docs/openrgb-protocol-notes.md): the parts of the OpenRGB protocol we use
- [docs/signalrgb-notes.md](docs/signalrgb-notes.md): what SignalRGB documents publicly, and the plan for lightscript effects
- [docs/security.md](docs/security.md)
- [docs/licences.md](docs/licences.md): the licence policy, what ships under which licence, how to check
- [web/DESIGN.md](web/DESIGN.md): the UI's design rules and tokens

## Performance

Measured on the build machine with a release build and the five virtual devices
(202 LEDs, 60 fps), no hardware attached. Color Cycle was running without a browser,
Plasma with one:

| | |
|---|---|
| Daemon, no browser open | about 0.3 % of one CPU core, about 6 MB of memory |
| Daemon, UI open and previewing | about 1 % of one CPU core |
| Time the engine spends on one frame | about 0.13 ms (shown live under the plot) |
| Stress test: plasma over 6000 LEDs | about 0.5 ms per frame |

An effect is evaluated only where an LED sits, never over the whole canvas, so the
cost grows with the number of LEDs and not with the 64,000 canvas pixels. The real
limit is the hardware: how fast a controller accepts colours (see `device_fps`).
These numbers say nothing about USB latency, which was not measured.

## Roadmap

1. **Try it on real hardware** and fix what that finds. Everything else waits on this. The setup
   tools (finding where parts start and end, ring orientation, putting devices back on exit) are
   built; the first two are only checked against a pretend OpenRGB, so please try them on the
   motherboard.
2. **Lightscript host**: run SignalRGB-style HTML canvas effects (`<meta>` controls
   already share a schema with the built-in effects). See
   [docs/signalrgb-notes.md](docs/signalrgb-notes.md). Your own effects in code already work as
   [Scripts](#scripts-your-own-effects), in a small language of their own rather than HTML.
3. **More built-in effects** (screen ambience; audio-reactive and code-written effects are built).
4. **Native HID drivers**: not planned for now. OpenRGB stays the hardware layer. Reconsidered
   only if a device you own is not supported by OpenRGB (see [docs/licences.md](docs/licences.md)
   for the licence side).
5. **Optional access token** so the API can be used safely from other computers.
6. **Packaging**: a single installer, start with Windows, tray icon.
7. **Govee lights**: built (LAN control, one colour per light, from Govee's public guide), but only
   tried against a pretend light. Not built: Govee's cloud API, and lighting a strip's parts one by
   one (Govee's guide does not describe it).

## Clean-room statement

SignalRGB is a trademark of its owners. OpenLumen is not affiliated with them and
contains none of their code, effects, assets or protocols. It was built from
SignalRGB's *public documentation* only (the effect file format and the device
plugin API at docs.signalrgb.com), for the sake of interoperability: the goal is that
one day effects written for that format can run here. No SignalRGB program was
decompiled, disassembled or inspected to build it, and the built-in effects are
original.

OpenRGB is licensed GPL-2.0. OpenLumen does not include or link any OpenRGB code; it
only speaks to a running OpenRGB over the network, using the protocol OpenRGB
publishes. That is why OpenLumen can use a different licence. The only GPL-licensed
crate in the dependency tree is an independent OpenRGB client library used by the
cross-check tests; it is never part of the program. One small crate inside the
scripting language (`smartstring`, via Rhai) is under the file-level MPL-2.0 licence and
is shipped unmodified; it is a named exception. The full policy is in
[docs/licences.md](docs/licences.md).

## Licence

Either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

Dependency licences are listed in [docs/third-party-licences.md](docs/third-party-licences.md)
and checked with `python3 scripts/licences.py check`.
