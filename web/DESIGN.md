# Web UI: design notes

The UI is a control panel for light, so the design rule is about light.

> **The chrome is unlit. Only the lights carry colour.**

Everything that has a colour on screen is a light: the effect painted on the canvas, each
LED, a device's current average colour. The tools around them are graphite and white.
Selection is brightness and weight, never a hue. That keeps the colour you are working with
the loudest thing on the page, whatever effect is running.

## Concept: the light plot

A lighting designer's plan view. The centre of the screen is a plot of the 320 x 200 canvas
with rulers in real canvas coordinates, a grid, devices as outlined fixtures with name
tags, and a small title block under it (canvas size, devices, LEDs, frame rate, frame
time). The device panel on the right is the fixture schedule for the selected device.

```
 ┌────────────┬──────────────────────────────────┬─────────────┐
 │ Effects    │  ruler                           │ Effect      │
 │  (radio    │  ┌────────────────────────────┐  │ settings    │
 │   list)    │  │ black plot, effect under   │  │ (faders)    │
 │            │  │ the devices, LED cores     │  │             │
 │ Devices    │  │ lit with real output       │  │ Device      │
 │  per       │  └────────────────────────────┘  │ (X, Y,      │
 │  connection│  title block, hint               │  size, dim) │
 └────────────┴──────────────────────────────────┴─────────────┘
   top bar: wordmark lamp, master brightness, gear (engine settings)
```

Below 74 rem the three columns stack; from 48 rem the side panels sit side by side under
the plot. On a narrow screen the selected device's settings come right after the plot.

## Tokens

Defined once, in `src/index.css` (`@theme`).

| Token | Value | Use |
|---|---|---|
| `pasteboard` | `#0d0f12` | the page, and the stage around the plot |
| `panel` | `#16191e` | side panels, dialogs |
| `raised` | `#1e2228` | fields, buttons |
| `hover` | `#262b32` | hover and current row |
| `hairline` | `#2b3038` | every rule and outline |
| `text` | `#e9ecf1` | body text |
| `muted` | `#9ba3b1` | labels, descriptions |
| `faint` | `#7d8594` | the quietest text; still 4.5:1 on `panel` |
| `lit` | `#ffffff` | selection, focus ring, the lit state of a control |
| `fault` | `#ff8d85` | problems only |

Type: one family, Barlow Semi Condensed (400, 500, 600), bundled with the app so it works
offline. A condensed face keeps long device names and numbers compact. Tabular numerals
everywhere so values do not jitter while a slider moves. Scale: 12/16 for meta, 13.5/18 for
the interface, 15/20 for panel titles, 19 for the wordmark. Sentence case throughout.

Shape: no radius on the plot and panels, 3 px on controls. No cards, no shadows, no
gradients as decoration. The only gradient in the product is the hue fader, which shows
the spectrum because it *is* the spectrum.

## Components

- **Lamp**: the status mark. Filled = on or connected, pulsing ring = connecting, plain ring =
  off or not selected, red ring = fault. A device's lamp shows its live average colour.
- **Fader**: a native range input restyled. A thin rule, a white thumb. The hue fader paints
  its own spectrum.
- **Switch**: outlined; when on, a lit outline and a lit knob.
- **Plot**: a canvas. The effect picture is dimmed under the fixtures so the LED cores read.
  Tags avoid each other and the rulers; a tag that cannot be placed is dropped unless its
  device is selected or hovered. Selection draws corner brackets and a scale handle.

## Behaviour that matters

- **Live data does not go through React state.** The daemon streams binary preview frames
  about 20 times a second; they go to an external store and are painted straight onto
  the canvas. React renders from the JSON state, which changes only when you change
  something.
- **The tab pays for itself.** When the tab is hidden the WebSocket closes, so the daemon
  stops building previews; it reconnects when the tab is visible again.
- **Sliders feel instant.** A control shows the value you set and holds it for 0.8 s, so
  the daemon's echo cannot snap it back mid-drag. Parameter changes are throttled and
  merged into one request per interval.
- **Dragging a device** keeps a local draft that the plot draws immediately, sends the
  position at most every 50 ms, and drops the draft when the daemon has caught up (or after
  1.5 s). The plot and the daemon use the same geometry (`src/lib/geometry.ts`); tests check
  it. Drag moves in whole canvas pixels; Shift snaps to 5. The corner handle scales with a
  least-squares fit along the diagonal; Shift snaps to 0.5.
- **Keyboard**: with a device selected, arrows nudge by 1 (Shift: 10), `+` and `-` resize,
  Escape deselects. Every control has a visible focus ring (white, 2 px).
- **Errors say what to do.** "OpenRGB isn't answering. Start OpenRGB and switch on its SDK
  Server..." rather than "connection refused". Daemon errors show in the dialog or a toast
  in the daemon's own words.
- Reduced motion is respected: nothing pulses.

## Working on it

```sh
cd web
npm install
npm run dev        # http://localhost:5173, proxies /api and /ws to 127.0.0.1:7878
npm run typecheck
npm test           # pure logic only: geometry, throttle, preview decoder
npm run build      # typecheck + production bundle in dist/ (about 82 KB of JavaScript, gzipped)
```

Start the daemon first (`cargo run -p lumen-daemon -- --sim` from the repository root); the
page shows "Can't reach OpenLumen" until it answers and then connects on its own.
`OPENLUMEN_DAEMON=127.0.0.1:9000 npm run dev` points the proxy somewhere else.

`src/api/types.ts` is the contract with the daemon (the JSON the API returns). Changing a
field there means changing `crates/lumen-daemon/src/engine.rs` and `docs/api.md` too.
`src/api/__fixtures__` holds a state and a binary frame captured from the real daemon; the
decoder tests run against them.
