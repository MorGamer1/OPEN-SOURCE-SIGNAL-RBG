# Architecture

OpenLumen is three Rust crates and one web app.

```
crates/lumen-core      pure logic: effects, parameters, layout, scene, colour (no I/O, no async)
crates/lumen-openrgb   OpenRGB SDK client: wire protocol, device description parsing, connection
crates/lumen-daemon    the program: engine thread, hub, backends, REST + WebSocket API, settings
web/                   React UI, served by the daemon as static files
```

`lumen-core` knows nothing about networks. `lumen-openrgb` knows nothing about effects
(it depends on `lumen-core` only for the `Rgb` type). `lumen-daemon` joins them.

## A frame, from effect to LED

```
 engine thread (one OS thread, 60 fps by default)
 ┌─────────────────────────────────────────────────────────────────────────┐
 │ 1. apply queued commands (switch effect, move a device, ...)            │
 │ 2. effect.update(dt, params)         advance the animation, once        │
 │ 3. for each enabled device, for each LED:                               │
 │      pixel  = placement.xy + (led.xy + 0.5) * placement.scale           │
 │      colour = effect.color_at(pixel)                                    │
 │      colour = colour * (master brightness * device brightness)          │
 │      colour = gamma_lut[colour]          out = in ^ gamma               │
 │ 4. hub.push(device, colours)       identical frames are dropped         │
 └─────────────────────────────────────────────────────────────────────────┘
                                   │  one `watch` channel per device
                                   ▼
 tokio runtime
 ┌─────────────────────────────────────────────────────────────────────────┐
 │ backend task (one per connection)                                       │
 │    wake  ->  collect every device that changed  ->  ONE write           │
 │    ->  client.sync() (wait until the server has processed it)           │
 │    ->  sleep until the next slot of `device_fps`                        │
 └─────────────────────────────────────────────────────────────────────────┘
                                   │  TCP, OpenRGB SDK protocol
                                   ▼
                          OpenRGB server  ->  hardware
```

Things worth knowing about this path:

- **The effect is evaluated per LED, not per pixel.** The canvas is 320 x 200 = 64,000
  pixels, but a typical setup has a few hundred LEDs. `Effect::color_at(x, y)` is a pure
  function of position for the frame prepared by `update`, so a frame costs one call per
  LED. The full canvas is painted only for the UI preview.
- **The newest frame wins.** The hub keeps one `watch` channel per device. A backend that is
  slower than the engine sees only the latest colours, never a queue of stale ones. A slow
  device cannot slow the engine, the UI, or another connection.
- **A static effect is silent.** `Hub::push` drops a frame identical to the previous one, so
  Solid Color puts nothing on the wire after the first frame.
- **`sync()` paces the sender.** After each batch the backend asks the server a cheap
  question (`controller count`) and waits for the answer. The server handles one
  connection's packets in order, so the answer means the batch is done. Without this, a
  slow device lets frames pile up in socket buffers and the lights lag seconds behind.
- **Animation uses accumulated time.** Phases advance by `dt * speed` and wrap, so moving
  a speed slider never makes the animation jump and nothing loses precision over weeks of
  uptime. A long stall (sleep, debugger) advances by at most 0.25 s.

## Threads and channels

| Part | Runs on | Talks to the rest through |
|---|---|---|
| Engine (`engine.rs`) | its own OS thread; paced with `recv_timeout`, late frames are skipped, not queued | commands arrive on an `mpsc` channel, each with a `oneshot` reply; it publishes an immutable snapshot the API reads without locks |
| Hub (`hub.rs`) | shared | a `watch` channel per device, a `Notify` per backend |
| Backends (`backends/`) | tokio tasks, one per connection | the hub; each reports a status the API lists |
| HTTP + WebSocket (`api.rs`) | tokio | engine commands; a `changes` broadcast tells WebSocket sessions to resend the state; a `preview` broadcast carries binary frames |
| Settings (`persist.rs`) | tokio task | writes the JSON file a moment after the last change, through a temporary file and a rename, so a crash never leaves half a file |

The engine has its own thread so frame pacing does not depend on how busy the async runtime
is. The API never touches engine state directly: every change is a command that is
validated by the engine and answered with `204` or an error.

The preview is built only while at least one WebSocket is listening, at 20 per second, at a
quarter of the canvas resolution. With the UI closed the engine does nothing but the steps
above.

## The OpenRGB backend

One task per connection (`backends/openrgb.rs`):

1. Connect, negotiate the protocol version, name the client "OpenLumen".
2. Read every controller. Turn its zones into LED positions (`backends/layout.rs`): matrix
   zones keep their map, linear zones become a row, loop zones a circle, and zones are
   stacked top to bottom with an empty row between them. The function always returns exactly
   one point per LED, whatever the server sent.
3. Give each device a stable id, `<connection>:<slug of the name>` (serial, location or
   index is added if two devices share a name), and register it with the hub.
4. If a device's active mode does not take per-LED colours, remember that mode (once per run) and
   send `SETCUSTOMMODE` so the server switches it to its Direct/Custom mode. At shutdown the
   daemon sends each remembered mode back with `UPDATEMODE` (`Manager::restore_all`, 2 s limit) and
   the backend stops sending colours, so nothing can switch the device again.
5. Stream frames as described above. A person can ask for a run of one controller's LEDs to be
   shown on its own (`Control::Locate`, from `POST /api/locate/{id}`): that controller then sends
   the lit run instead of the effect, for a limited time, while the effect keeps rendering
   underneath. This is how the setup tools in the UI work.
   When the server reports that its device list changed, read it again, keeping the placement of devices that are still there.
6. If anything fails, drop the devices of this connection, report the reason, and retry with
   a backoff from 0.5 s to 10 s. A session that lasted at least 10 s resets the backoff.

Several connections run side by side and know nothing about each other.

### Layers

The `Scene` (`lumen-core/src/scene.rs`) holds a stack of layers, bottom first. Each layer owns an effect
instance and its parameters and has a blend mode (`blend.rs`), an opacity, an on/off switch and a list
of target devices. Per frame every enabled layer is updated once; per device the scene first works out
which layers reach it (a target matches a device id, or the controller id of a part, `<id>~<part>`),
then each LED is the layers laid over each other from the bottom, starting from black. Brightness and
gamma come after. With one layer, normal blend and full opacity the result is the effect's own colour
untouched, so nothing changed for a scene with a single effect. The methods that predate layers
(`effect`, `params`, `set_effect`, `set_param`) act on the bottom layer. The daemon's engine takes
layer commands over the same channel as everything else and saves the stack to the settings file.

### Sound

`lumen-core/src/audio.rs` turns mono samples into `Levels` (loudness, bass, mid, treble, 16 log-spaced bands
and a decaying beat pulse): a 2048-point FFT every 512 samples with a Hann window, an automatic gain that
follows the loudest recent band and never drops below a silence floor, and a beat detector that looks for the
bass jumping over its recent average. The levels go to a shared `AudioFeed`; the effects in `audio_fx.rs`
read it once per frame, and treat levels older than 0.3 s as silence. The core captures nothing.

The daemon's `AudioManager` (`lumen-daemon/src/audio.rs`) owns the capture thread. The engine tells it every
frame whether any enabled layer follows sound (`EffectDef::audio`), and it starts or stops on the change,
so nothing is captured when no such layer is shown. Sources: a demo generator (any system, and what the tests
use) and, on Windows only, a WASAPI loopback stream through `cpal` (`audio/windows.rs`, a Windows-only
dependency, so other systems build without it). The Windows source follows the default output device and
starts again if the stream breaks. Each capture run has a generation number so a thread that was stopped can
never report over its successor.

### Pictures

The picture effect (`lumen-core/src/image_fx.rs`) reads from an `ImageLibrary` held in an `Assets`
handle that the scene passes to every effect it creates. The library is shared with the daemon's
`PictureStore`, which keeps the files and answers the API; every change bumps a version number, so
the effect notices a new or replaced picture on its next frame and no effect has to be recreated.
The core decodes no image formats and does no file work: a picture arrives as plain RGB frames
(the browser decodes and shrinks it), with limits on size, frames and memory. There is no
process-wide state, so several daemons in one process (tests) never see each other's pictures.

### Scripts

A script effect (`lumen-core/src/script_fx.rs`) runs text written by the user with [Rhai](https://rhai.rs).
Several files, one idea each:

- `script_canvas.rs`: `Color` and `Surface`, a canvas of f32 RGB with smooth-edged shapes, blend modes and
  fading. No scripting in it.
- `script.rs`: the `ScriptLibrary` (script name to source, with a version number, and the problems found in
  each), the shipped examples, the `// @param` parser and the text scan that says whether a script reads sound.
  The library is held in `Assets`, like pictures, so effects see new text on their next frame.
- `script_fx.rs`: the engine, the `ScriptFx` effect and the functions a script can call.

The engine is built once (`Engine::new_raw()` plus only the packages for logic, arrays, maps and strings; no
modules, no clock, `eval` off, `print` dropped) and shared. A script is compiled when its text changes. If the new
text does not compile, the old compiled version keeps running and the error goes to the library. Each frame calls
`draw(g, f)` once, or `pixel(x, y, f)` per LED, with an operation limit (500,000), a 100 ms check, and caps on
string, array and map sizes. A script's own values do not survive frames: `f.remember` and `f.recall` are the
only memory, and the canvas persists.

Declared settings are the one place an effect's parameters change shape: `Effect::dynamic_specs()` returns the
settings read from the `@param` lines and a version number, and the scene (`sync_specs`) rebuilds that layer's
`ParamSet` when the version moves, keeping values that still fit. `Scene::update` returns true when specs or
problems changed, and the engine then publishes a new state; so the page learns of a new slider or a mistake
without being asked. `Effect::wants_audio()` is true for a script that reads sound, which is what makes the
`AudioManager` listen.

The daemon's `ScriptStore` (`lumen-daemon/src/scripts.rs`) owns the files (`scripts/<name>-<hash>.rhai`, the name
on a `//! name:` first line, written through a temporary file) and the API. The core opens no files.

## The Govee backend (`backends/govee.rs`)

One task per connection, for Govee lights on the local network. `docs/govee-notes.md` has the protocol. It binds
one UDP socket on port 4002, sends from it and listens on it, so an answer finds its way back to whichever port
the light uses. Every 30 seconds (and again 2 seconds after the start) it sends Govee's scan to the multicast group;
each light that answers (and whose answer names its own address) becomes a hub device with one LED. A light that is
quiet for 75 seconds leaves the hub and returns when it answers. Lights named in the connection are asked for their
state directly instead (for networks that do not carry multicast).

Frames work as for OpenRGB: the engine publishes the newest colour of each device to the hub and wakes the task.
A changed colour goes out at most 10 times a second per light (and never faster than the engine's `device_fps`); the
same colour is repeated every 5 seconds because UDP can lose a message and a light does not confirm one. Black is
`turn 0`; the first colour sends `turn 1`, `brightness 100` and the colour. The state a light was in is read
(`devStatus`) before the first change and kept for the life of the connection, even while the light is away,
so `Control::Restore` at shutdown can put brightness, colour or temperature and on/off back, and then the task
sends nothing more. The protocol (message builders and tolerant parsers) is the `proto` module in the same file and
is tested against the examples in Govee's guide; the task's behaviour is tested against a fake light on loopback
(`backends/govee/tests.rs`) and the whole daemon in `tests/govee.rs`. `GoveePorts` (config) makes the ports
changeable for those tests only.

## Decisions

| Decision | Why | What it costs |
|---|---|---|
| Rust daemon + web UI, not one desktop app | The lights must keep running with no window open, and frame pacing should not share a thread with a UI. A browser tab is a free, familiar UI that can also be opened on a second monitor. | Two build tools (Cargo and Node). The UI is a separate program that talks over HTTP. |
| OpenRGB first | It already knows a very large range of hardware. Writing USB drivers for even a handful of devices would be most of the work, and this project is about the engine and the UI. | OpenRGB must be installed and must support your devices. Frames cross a TCP socket. |
| Evaluate effects per LED | Cost scales with LEDs, not canvas pixels. | An HTML "lightscript" host (planned) must paint the whole canvas each frame, so it is the heavier kind of effect. The trait already allows for both. |
| Latest frame wins | Lag never builds up; slow hardware just skips frames. | A device cannot be sent every frame of a fast effect. `device_fps` makes that explicit. |
| Loopback only, no login | The simplest safe model for a personal tool. | See [security.md](security.md): it must not be exposed to a network as it is. |
| Device ids from names | OpenRGB (protocol 5 and below) gives devices no permanent identity. | Renaming a device in OpenRGB makes OpenLumen see a new device. |
| Scripts in Rhai, not JavaScript or Lua | Rhai is written in Rust and embeds without a separate runtime. It can be sealed (no files, clock or network unless added) and stopped (operation limit, size caps), which a script written by the user needs. | A small, less common language. It brings a dependency under MPL-2.0 (see [licences.md](licences.md#the-exceptions)). Speed is below a JIT: heavy per-LED formulas cost, and `draw` is the cheap way to make a rich effect. |
| Govee lights through their LAN control, one LED each | The LAN guide documents one colour per light and nothing for strip parts; it needs no account or key, and works with the internet off. | No per-segment control of strips. Only models with the LAN switch work. The rate (10 a second) is a guess because the guide gives none. The cloud API (key, rate limits, internet) is not used. |
| One shared canvas, fixed 320 x 200 | Same idea as SignalRGB's canvas: every effect and every layout speaks the same coordinates, and layouts do not depend on the effect. | The canvas aspect ratio is not configurable yet. |

## Adding things

**An effect.** In `crates/lumen-core/src/effects.rs`: write a struct that implements
`Effect` (`update` once per frame, `color_at(x, y)` per LED, no side effects), then add an
`EffectDef` to `REGISTRY` with an id, a name, a description, the parameter specs, and a
constructor. Nothing else is needed: the API lists the effect, validates its parameters
against the specs, and the UI draws its controls from them. Parameter types are `number`,
`hue`, `boolean`, `color`, `textfield` and `list`, the same names SignalRGB uses in its
effect files.

**A backend.** In `crates/lumen-daemon/src/backends/`: a module with `pub async fn run(...)`
that registers devices with the hub (`Hub::add`), drains each device's `watch` receiver,
and reports through a `StatusHandle`. Add a variant to `BackendConfig` and an arm to
`Manager::launch`. The UI shows any backend generically; only the "Add connection" dialog
needs to learn the new kind.

**An API field.** Add it to the command and its validation in `engine.rs`, to the
snapshot if the UI should see it, and to `web/src/api/types.ts`. Keep unknown fields
rejected (`deny_unknown_fields`): it turns typos into clear errors.

## Tests

| Where | What it covers |
|---|---|
| `lumen-core` unit tests | effects, parameter validation, sampling geometry, gamma, brightness |
| `lumen-openrgb` unit tests, `tests/client.rs`, `tests/crosscheck.rs` | framing; parsing for protocol versions 0 to 5; version negotiation; timeouts and hang-ups; concurrent requests; truncated data (every truncation is an error, never a panic). `crosscheck.rs` also checks our packets against an independent client library (protocol 3 only). A scripted mock server lives in `tests/common`. |
| `lumen-core` script tests | the sandbox (no files or clock, endless loops stopped, `eval` off), every drawing call, colours, settings and their mistakes, sound, the shipped examples, errors with line numbers |
| `lumen-daemon` unit tests | hub, layout derivation, guard, persistence, preview encoding, engine behaviour |
| `lumen-daemon` Govee tests | the messages against the examples in Govee's guide, every kind of junk answer, discovery, a light that goes quiet and returns, named addresses, a taken port, the 64-light cap, colours and their rate, repeats, off and on, restoring at shutdown (and not restoring what was never read or never changed). `tests/govee.rs` runs the whole daemon against a fake light on loopback |
| `lumen-daemon/tests/e2e.rs` | the whole daemon against the mock OpenRGB server: frames on the wire, reconnect, hot-plug, two servers, API validation, the guard on the real router, WebSocket state and preview frames |
| `web` (vitest) | geometry and hit-testing, throttling, preview frame decoder (against a frame captured from the real daemon) |

The UI has no component tests. Instead `web/e2e/ui_smoke.py` starts the real daemon with
virtual devices, opens the UI in headless Chrome, and drives it like a person (drag, resize,
keyboard nudges, sliders, typing a colour, switches, the connection dialog, removal). Each
step is checked against the daemon's state over the API. It needs Playwright for Python and
a Chrome or Chromium; its header explains how to run it.
