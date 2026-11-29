# SignalRGB: what is public, and the plan for lightscripts

OpenLumen is a clean-room project. Everything here comes from SignalRGB's public developer
documentation at <https://docs.signalrgb.com>. No SignalRGB program, effect or plugin was
decompiled, copied or inspected, and nothing from them is included.

## What the documentation says

### Effects ("lightscripts")

Source: <https://docs.signalrgb.com/developer/lightscripts/> and
<https://docs.signalrgb.com/developer/lightscripts/meta-tags-.md>

- An effect is **one HTML file**. A `<canvas>` (the example is 320 x 200) is in the body; a
  `<script>` gets its 2D context and animates it, in the example with a
  `requestAnimationFrame` loop using `fillStyle` and `fillRect`.
- User controls are declared as **`<meta>` tags in the `<head>`**. Each has `property` (the
  variable name the script uses), `label`, `type`, `default`, and optionally `tooltip`.
- The documented control types are `number`, `hue`, `boolean`, `color`, `textfield` and
  `list`. `min` and `max` apply to `number` and `hue` (hue is 0 to 360); `values` is a
  comma-separated list for `list`. A boolean default is `0` or `1`, a colour default is a
  hex value, and a list default must be one of its values.
- The pages I read do not say how audio or other data reaches a script, and do not spell
  out the global variable names. A host built only from the public pages would have to
  guess those, so **effects that use them may not work**.

### Device plugins

Source: <https://docs.signalrgb.com/developer/plugins/> and
<https://docs.signalrgb.com/developer/plugins/plugin-exports/>

- A plugin is **one JavaScript file for one USB device**. It exports functions such as
  `Name`, `Publisher`, `VendorId`, `ProductId`, `Size`, `LedNames`, `LedPositions`,
  `ControllableParameters`, `Validate(endpoint)` (which USB endpoints to open),
  `Initialize`, `Render`, `Shutdown`, and `ConflictingProcesses`.
- Inside `Render`, a plugin calls `device.color(x, y)` to read a pixel of the canvas and
  sends it to the hardware. The default frame interval is 30 ms.
- `Shutdown` is where a plugin returns a device to its hardware lighting mode, so the LEDs
  do not go dark when SignalRGB is not running.
- The released plugins are open source in a public repository. **Their licences were not
  checked**, so nothing was copied from them.

### Local REST API

Source: <https://docs.signalrgb.com/developer/signalrgb-api/introduction/>

SignalRGB serves a REST API at `http://127.0.0.1:16038/api/v1` (effects list and apply,
global brightness, on/off, presets). The documentation and community integrations say most
of it requires SignalRGB Pro. OpenLumen does not use or imitate it; its own API is in
[api.md](api.md).

## How the ideas map onto OpenLumen

| SignalRGB (public docs) | OpenLumen |
|---|---|
| Effect = HTML canvas program | Effect = Rust type with `update` and `color_at` (built in); an HTML host is planned, below |
| `<meta>` control tags | `ParamSpec`, with the same six type names and the same attribute names, so a lightscript's controls can be read straight into it |
| 320 x 200 canvas | Same canvas size |
| Device plugin: `Size` + `LedPositions` | A device's `grid` and `leds` (from OpenRGB zones today) |
| Plugin `Render` reads `device.color(x, y)` | The backend sends what the engine sampled at each LED |
| Drag devices on a canvas | The plot |
| USB drivers in JavaScript plugins | Not done. Hardware goes through OpenRGB. |

## Plan: a lightscript host

The `Effect` trait already fits: `update` runs the script for one frame into its own
canvas, and `color_at(x, y)` reads one pixel back. The six control types already exist.
What is missing is something that can run a page with a canvas. Two routes:

1. **Host in the browser.** The web UI loads the effect in a hidden frame or worker,
   renders it, and sends the canvas (or just the sampled LED colours) to the daemon over
   the WebSocket. This is the quickest to build and has the best compatibility, because it
   *is* a browser. The cost: the lights run only while a tab is open, which breaks the
   promise that the daemon keeps going without a window.
2. **Host in the daemon.** An embedded JavaScript engine plus a 2D-canvas implementation
   covering what effects actually use (`fillRect`, gradients, `arc`, `globalAlpha`,
   transforms, `drawImage` of its own canvas). No browser needed, but it is real work, and
   effects using other canvas features, or `engine.*` globals the public pages do not
   describe, will not run.

The plan is route 1 first, to find out what real effects need, then route 2 for the subset
that matters. Either way the trait, the parameter schema and the preview format stay as
they are. **Effects written by other people, and SignalRGB's own effect library, are not
redistributable here**; the host is for effects the user writes or is licensed to use.

## Not planned

- Running SignalRGB's device plugins. They need a JavaScript host that provides USB access
  functions, and their licence has not been checked. Native drivers (Rust) as new backends
  are the intended way to cover devices OpenRGB does not.
- Compatibility with SignalRGB's REST API, or with its closed-source engine or its cloud
  features.
