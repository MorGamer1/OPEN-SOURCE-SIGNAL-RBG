# API reference

The web UI uses nothing but this API, so anything the UI can do, a script can do.

- Base address: `http://127.0.0.1:7878` (the `listen` setting).
- Requests and responses are JSON. Changes answer `204 No Content` on success.
- Errors are `{"error": "what went wrong"}` with status `400` (bad value), `404` (unknown
  effect, device or backend) or `409` (a connection with that name already exists).
- There is no login. See [security.md](security.md) for what protects the API and what does
  not. Non-browser tools such as `curl` work without any extra header.

## Summary

| Method and path | Does |
|---|---|
| `GET /api/state` | Everything the UI draws |
| `GET /api/effects` | The effect catalogue, with each effect's parameters |
| `PUT /api/effect` | Switch effect (of the layer in `?layer=ID`, else the bottom layer) |
| `PATCH /api/effect/params` | Change an effect's parameters (same `?layer=ID`) |
| `POST /api/layers` | Add a layer on top, answers `201` with its `id` |
| `PATCH /api/layers/{id}` | Rename, switch on or off, blend, opacity, which devices it shows on |
| `DELETE /api/layers/{id}` | Remove a layer (the last one stays) |
| `POST /api/layers/{id}/move` | Move a layer to a place in the stack |
| `PATCH /api/settings` | Master brightness, gamma, frame rates |
| `PATCH /api/devices/{id}` | Move, resize, switch on/off, dim one device |
| `PUT /api/splits/{id}` | Split a device into parts (fans, strips), or put it back together |
| `PUT /api/audio` | Choose what the sound effects listen to: `{"source": "system"}` or `{"source": "demo"}` |
| `PUT /api/images/{name}` | Keep a picture for the `image` effect (raw RGB pixels in the body). `DELETE` removes it |
| `GET /api/scripts/{name}` | A script's source. `PUT` (body `{"source": "..."}`) saves it and says what is wrong with it; `DELETE` removes it |
| `POST /api/script-check` | Check a script's source without saving or running it |
| `GET /api/script-examples` | The scripts that come with the program |
| `POST /api/locate/{id}` | Light a run of a device's LEDs and turn the rest of it off, to see where they are |
| `DELETE /api/locate/{id}` | Hand the device back to the effect |
| `PUT /api/presets/{name}` | Save the current look under a name |
| `POST /api/presets/{name}/apply` | Apply a saved look |
| `DELETE /api/presets/{name}` | Delete a saved look |
| `PUT /api/layouts/{name}` | Save where the devices sit, and how they are split, under a name |
| `POST /api/layouts/{name}/apply` | Apply a saved layout |
| `DELETE /api/layouts/{name}` | Delete a saved layout |
| `POST /api/layout/reset` | Pack all devices onto the canvas again |
| `GET /api/backends` | Connection status |
| `POST /api/backends` | Add a connection |
| `DELETE /api/backends/{id}` | Remove a connection |
| `GET /ws` | WebSocket: state as JSON, live preview as binary |

Device ids contain a colon (`openrgb:corsair-k70`); in a URL path write it as it is, or
percent-encode it (`%3A`).

## State

`GET /api/state` (the same JSON is sent over the WebSocket):

```json
{
  "version": 12,
  "effect": {
    "id": "plasma",
    "name": "Plasma",
    "description": "Soft interfering sine fields blended between two hues.",
    "specs": [
      { "property": "speed", "label": "Speed", "type": "number", "min": 0, "max": 10, "default": 3 },
      { "property": "hue_a", "label": "Hue A", "type": "hue", "min": 0, "max": 360, "default": 260 }
    ],
    "values": { "speed": 3, "scale": 30, "hue_a": 260, "hue_b": 330 }
  },
  "layers": [
    { "id": 1, "name": "Base", "enabled": true, "blend": "normal", "opacity": 1.0, "targets": [], "effect": { "id": "plasma", "name": "Plasma" } }
  ],
  "brightness": 1.0,
  "gamma": 1.0,
  "fps": 60,
  "canvas": { "width": 320, "height": 200 },
  "devices": [
    {
      "id": "openrgb:corsair-k70",
      "name": "Corsair K70",
      "vendor": "Corsair",
      "kind": "keyboard",
      "backend": "openrgb",
      "leds": [{ "x": 0, "y": 0 }, { "x": 1, "y": 0 }],
      "grid": { "w": 18, "h": 6 },
      "placement": { "x": 96, "y": 64, "scale": 5 },
      "enabled": true,
      "brightness": 1.0,
      "controller": { "id": "openrgb:corsair-k70", "name": "Corsair K70", "leds": 108, "zones": [{ "name": "Keyboard", "first": 0, "count": 108 }] }
    }
  ],
  "splits": {},
  "presets": [{ "name": "Night mode", "effect": "plasma", "brightness": 0.4, "gamma": 1.5 }],
  "layouts": [{ "name": "Desk", "devices": 5, "parts": 0 }],
  "images": [{ "name": "Sunset", "width": 640, "height": 400, "frames": 1, "bytes": 768000 }],
  "scripts": [{ "name": "Sound bars", "problem": null, "mode": "draw", "sound": true }],
  "audio": { "source": "system", "available": true, "active": true, "device": "Speakers (Realtek Audio)", "message": null },
  "settings": { "device_fps": 30 },
  "backends": [
    { "id": "openrgb", "kind": "openrgb", "state": "connected", "message": "", "devices": 3, "address": "127.0.0.1:6742" }
  ]
}
```

| Field | Meaning |
|---|---|
| `version` | Counts changes; grows with every edit. |
| `effect.specs` | The controls of the current effect. `type` is `number`, `hue`, `boolean`, `color`, `textfield` or `list`. `min`, `max` come with `number` and `hue`; `values` with `list`; `tooltip` is optional. |
| `effect.values` | Current value of each parameter, keyed by `property`. Colours are `"#rrggbb"`. |
| `brightness` | Master brightness, 0 to 1. |
| `gamma` | Output curve `out = in ^ gamma`, 0.5 to 3. Above 1 darkens the mid-tones. |
| `fps` | Effect frame rate, 5 to 240. |
| `canvas` | Always 320 x 200 today. |
| `devices[].leds` | One point per LED, in the device's own grid cells, in the order the colours are sent. |
| `devices[].grid` | Size of that grid in cells. |
| `devices[].placement` | Where the device sits on the canvas: top-left corner `x`, `y` in canvas pixels, and `scale`, canvas pixels per grid cell. |
| `devices[].kind` | `keyboard`, `mouse`, `cooler`, `ledstrip`, `motherboard`, `gpu`, `dram`, ... |
| `devices[].controller` | The whole device this one belongs to (its `id`, `name` and total `leds`). For an unsplit device it is the device itself; for a part it is the device that was split. `zones` lists its zones that have LEDs (a lighting header, a keyboard matrix, ...) with their `first` LED (from 0) and `count`. `null` for virtual devices, which cannot be split. |
| `presets` | Saved looks: `name`, the `effect` id it uses, and its master `brightness` and `gamma`. |
| `layouts` | Saved arrangements: `name`, how many `devices` it positions and how many `parts` it splits devices into. |
| `scripts` | The scripts that were written: `name`, what is wrong with it right now (`problem`, or `null`), how it draws (`mode`: `draw` or `pixel`, `null` if it does not compile) and whether it reads the sound. See [Scripts](#scripts) |
| `splits` | Devices that are split into parts, keyed by the id of the device that is split. Each value is the list of parts as it was sent. |
| `settings.device_fps` | Most updates per second any one device receives, 1 to 120. |

The settings file also has `restore_on_exit` (default `true`): when the daemon stops it asks OpenRGB
to put each device it had switched to per-LED mode back in the mode it was in before. It is not
part of the API; `--keep-lights` on the command line overrides it for one run.
| `backends[].state` | `connecting`, `connected` or `error`. `message` explains an error. `address` is `null` for virtual devices. |

An LED reads the canvas at
`(placement.x + (led.x + 0.5) * placement.scale, placement.y + (led.y + 0.5) * placement.scale)`.
Positions are clamped to `-1000..1000` and `scale` to `0.25..60`.

## Effects

`GET /api/effects` returns `[{ "id", "name", "description", "specs": [...] }]` for every
built-in effect: `solid`, `color_cycle`, `rainbow_wave`, `plasma`, `breathing`, `gradient`, `image`, `spectrum`, `audio_pulse`, `script`. Each entry also says `audio` (true for the two that follow sound; a `script` layer follows sound when its script reads it).
The `image` effect shows an uploaded picture; see [Pictures](#pictures). Its `image` parameter has the
type `image` (the name of a picture, `""` for none) and is accepted even if no picture of that name
exists yet.
The `script` effect runs a script written by the user; see [Scripts](#scripts). Its first parameter, `script`, has the
type `script` (the name of a script, `""` for none) and, like `image`, is accepted before the script exists. **The
rest of its parameters are the settings that script declares**, so a layer's `specs` change when its script does
(and are just `script` while none is chosen). So `PUT /api/effect` accepts only `script` among them (a declared
setting in the same request is a `400`, `unknown parameter`, because the script is not chosen yet): choose the
script first, then set its settings with `PATCH /api/effect/params`. A saved preset or layer stack does it in the
right order for you: it applies `script` first, then the rest.

```sh
curl -X PUT localhost:7878/api/effect -H 'content-type: application/json' \
     -d '{"id": "plasma", "params": {"speed": 5, "hue_a": 200}}'
```

`params` is optional. **Leaving it out resets every parameter of that effect to its
default**; parameters you do not list also fall back to their defaults.

```sh
curl -X PATCH localhost:7878/api/effect/params -H 'content-type: application/json' \
     -d '{"speed": 7}'
```

`PATCH` changes only the parameters you send. Numbers are clamped to the control's range;
a colour must be `#rgb` or `#rrggbb`; a `list` value must be one of its `values`. An
unknown parameter or a value of the wrong type is a `400`, and nothing is changed.

### Layers

A scene is a stack of **layers**, bottom first. `effect` in the state is the bottom layer's effect, so
everything written before layers existed keeps working: `PUT /api/effect` and
`PATCH /api/effect/params` change the bottom layer unless `?layer=ID` names another.

```sh
# a solid red layer on top of whatever is there, added to it at 40 %, on one device only
ID=$(curl -s -X POST localhost:7878/api/layers -H 'content-type: application/json' -d '{"effect": "solid"}' | jq .id)
curl -X PUT "localhost:7878/api/effect?layer=$ID" -H 'content-type: application/json' \
     -d '{"id": "solid", "params": {"color": "#ff0000"}}'
curl -X PATCH localhost:7878/api/layers/$ID -H 'content-type: application/json' \
     -d '{"name": "Glow", "blend": "add", "opacity": 0.4, "targets": ["openrgb:msi-mystic-light~fan-1"]}'
curl -X POST localhost:7878/api/layers/$ID/move -H 'content-type: application/json' -d '{"to": 0}'
curl -X DELETE localhost:7878/api/layers/$ID
```

Each entry of `layers` in the state has an `id` (never reused), a `name`, `enabled`, `blend`
(`normal`, `add`, `multiply` or `screen`), `opacity` (0 to 1), `targets` and its `effect` (with `specs`
and `values` like the top-level one). A new layer goes on top, shows a solid colour (or the `effect`
you name), blends normally at full opacity and shows on every device; its name is the lowest free
"Layer N".

`targets` lists device ids; empty means every device. A device id also covers its parts, so
`openrgb:msi-mystic-light` reaches `openrgb:msi-mystic-light~fan-1` and the other parts, while a part
id reaches only that part. A device that no enabled layer reaches is dark. Ids of devices that are not
connected are kept and simply do nothing. The name is trimmed (1 to 40 characters), `opacity` must be a
number (clamped to 0 to 1), up to 64 targets. `move` takes `{"to": N}`, the place in the stack (0 is the
bottom; past the top means the top). `400` with a reason for a bad value, a full stack (16 layers),
or removing the last layer; `404` for a layer or effect that does not exist. Nothing changes when a
request is refused.

The WebSocket preview shows all enabled layers together, whichever devices they are aimed at; the
colours of each device in it are what that device actually gets.

Presets save the whole stack. `GET /api/state` lists each preset's `layers` count; applying one replaces
the stack. A preset saved before layers existed applies as a single layer.

## Settings

```sh
curl -X PATCH localhost:7878/api/settings -H 'content-type: application/json' \
     -d '{"brightness": 0.6, "gamma": 1.8, "fps": 60, "device_fps": 30}'
```

All four fields are optional. `brightness` is clamped to 0..1 and `gamma` to 0.5..3;
`fps` must be 5..240 and `device_fps` 1..120, otherwise `400`.

## Devices

```sh
curl -X PATCH localhost:7878/api/devices/openrgb:corsair-k70 -H 'content-type: application/json' \
     -d '{"x": 100, "y": 60, "scale": 5, "enabled": true, "brightness": 0.8}'
```

All fields optional. Each device keeps its own brightness (0 to 1), multiplied with the
master brightness. A device that is switched off (`"enabled": false`) is sent black once, so
its lights go dark, and nothing after that; it also drops out of the live preview. The
placement, brightness and on/off state of a device are remembered by its id, even while it is
unplugged.

### Splitting a device into parts

An addressable lighting header drives a whole chain (fans, a cooler, a strip) as one long list of
LEDs. Splitting it into parts gives each physical thing its own run of LEDs, and its own place on
the canvas.

```sh
curl -X PUT localhost:7878/api/splits/openrgb:msi-mystic-light -H 'content-type: application/json' \
     -d '{"parts": [
           {"name": "Fan 1", "first": 0,  "count": 16, "shape": "ring"},
           {"name": "Strip", "first": 16, "count": 30, "shape": "strip"}]}'
```

A ring can also say how it hangs, with two optional fields: `"top": 3` (which LED of the part,
counted from 0 along the chain, is at 12 o'clock as you look at the fan; default 0) and
`"reverse": true` (the chain runs counter-clockwise from there; default clockwise). They only change
where the part's LEDs are drawn on the canvas, so that the picture matches the real fan. Both are
left out of the saved settings when they have their default value, and `top` must be one of the
part's LEDs.

`{id}` is the `controller.id` of a device. `first` counts from 0 in the order the device lists
its LEDs (the UI shows them numbered from 1, both ends counting: `Fan 1, 1, 16` is `first` 0,
`count` 16); `shape` is `strip` (a row, the default) or `ring` (a circle). Each part becomes a device
of its own, with the id `<device id>~<name as a slug>` (for example
`openrgb:msi-mystic-light~fan-1`) and the name `<device name> / <part name>`. Its placement,
brightness and on/off state are kept by that id like any other device's. LEDs that no part covers
stay dark. Switching one part off with `PATCH /api/devices/{id}` darkens only its LEDs, which is
the way to find out which part is which.

The list is checked as a whole and refused with `400` and a reason if a part has no name or no
LED, runs past the last LED, shares LEDs with another, or has the same name as another (up to 64
parts). `404` if there is no such device. An empty list puts the device back together. The parts
are saved in the settings file (`splits`) and applied again whenever the device appears; saved
parts that no longer fit the device (say its LED count changed) are ignored, and the device is
shown whole.

### Finding LEDs

```sh
curl -X POST localhost:7878/api/locate/openrgb:msi-mystic-light -H 'content-type: application/json' \
     -d '{"first": 60, "count": 12, "mode": "range", "seconds": 20}'
curl -X DELETE localhost:7878/api/locate/openrgb:msi-mystic-light
```

Lights LEDs `first` to `first + count - 1` of the device with that `controller.id` and turns every
other LED of that device off, so a person can see which physical fan, cooler or strip a range is.
The numbers count LEDs of the whole device from 0, whatever its parts are, and it works the same
for a device that is split. The effect keeps running underneath and takes over again when the
request is cancelled (`DELETE`) or runs out: `seconds` (1 to 120, default 20) is how long it stays
lit unless asked again, so a closed browser tab can never leave the lights stuck. Sending it again
moves or extends the run. Changing the device's parts while it is lit does not end it.

`mode` is `range` (the default: every LED of the run white) or `direction`: the first LED red, the
second green, the third blue and the rest faint white, which shows where a ring starts and which way
it runs. A run of up to 8 LEDs is bright; a longer run is dimmer, because a lighting header can only
feed so much current. `400` with a reason if the run is empty or runs past the last LED, `404` if
there is no connected device with that id. The web UI uses this for its **Find where each part
starts and ends** and **Rings: top and direction** tools.

### Sound

`spectrum` and `audio_pulse` follow the sound playing on the computer. Every effect in the state and in
`GET /api/effects` has `audio`, true for those, so a client can show a sound control when one is in use.

```sh
curl -X PUT localhost:7878/api/audio -H 'content-type: application/json' -d '{"source": "demo"}'
```

`source` is `system` (what is playing through the default output device: on Windows a loopback
recording; other systems answer that it is not built in) or `demo` (a made-up piece of music; it works
everywhere). The choice is saved in the settings file (`audio.source`, default `system`). `400` for any
other value or an unknown field.

The state's `audio` says what is going on:

| Field | Meaning |
|---|---|
| `source` | `system` or `demo` |
| `available` | whether this build can listen to that source at all (`system` is false off Windows) |
| `active` | listening right now. It is only ever true while a shown (switched on) layer follows sound |
| `device` | what it listens to (`Demo sound`, or the name of the output device), once it does |
| `message` | why it is not working, in words, or `null` |

OpenLumen listens only while some enabled layer's effect has `audio` true: it starts when one appears and
stops when the last one is switched off, removed or changed to another effect. Sound that stops arriving
(nothing is playing) counts as silence after about 0.3 seconds, so the bars fall instead of freezing.

### Pictures

```sh
# a 2 x 1 picture: one red pixel, one blue pixel
printf '\xff\x00\x00\x00\x00\xff' | curl -X PUT 'localhost:7878/api/images/Two%20pixels?width=2&height=1' \
     -H 'content-type: application/octet-stream' --data-binary @-
curl -X PUT localhost:7878/api/effect -H 'content-type: application/json' \
     -d '{"id": "image", "params": {"image": "Two pixels", "fit": "stretch"}}'
curl -X DELETE 'localhost:7878/api/images/Two%20pixels'
```

The body is the pixels as plain RGB, 3 bytes each, row by row, frame after frame. The daemon
reads no image formats: the web UI decodes the file in the browser, shrinks it and sends these
pixels, so any format the browser can show works. `width` and `height` are of one frame. An
animation passes `delays=100,100,...`, one number of milliseconds per frame (kept between 20 ms and
10 s); leaving it out means a still picture of one frame.

Names are 1 to 40 characters, trimmed. Sending a name that exists replaces that picture, and the
effect follows on its next frame. Pictures are written to an `images` folder next to the settings
file and loaded again at start (with `--no-save` they live in memory only). `400` with a reason
if the pixels do not match `width` x `height` x frames, the name or `delays` is wrong, or a side
is over 2048 pixels or there are over 300 frames; `413` if one picture would need over 24 MB of
memory (also for a body past that size); `409` if 24 pictures are kept already or all of them
together would pass 160 MB. `DELETE` answers `404` for a name that does not exist.

### Scripts

A script is a short program, in a small language, that works out what the lights show: see
[scripting.md](scripting.md) for the language. Scripts are kept as text files in a `scripts` folder next to the
settings file (with `--no-save` in memory only) and loaded again at start.

```sh
# save a script, use it as the effect of the bottom layer, then change the setting it declared
curl -X PUT 'localhost:7878/api/scripts/Slow%20glow' -H 'content-type: application/json' \
     -d '{"source": "// @param hue \"Colour\" hue 200\nfn draw(g, f) { g.clear(hsv(f.param(\"hue\"), 1.0, 0.5 + 0.5 * sin(f.time))); }"}'
curl -X PUT localhost:7878/api/effect -H 'content-type: application/json' \
     -d '{"id": "script", "params": {"script": "Slow glow"}}'
curl -X PATCH localhost:7878/api/effect/params -H 'content-type: application/json' -d '{"hue": 30}'
curl localhost:7878/api/scripts/Slow%20glow          # {"name": "...", "source": "..."}
curl -X DELETE localhost:7878/api/scripts/Slow%20glow
```

`PUT /api/scripts/{name}` answers with a report, and **a script that does not work is still saved** (so it can be
finished a little at a time):

```json
{ "ok": false, "error": { "message": "Unexpected ';'", "line": 2, "column": 11 },
  "mode": null, "sound": false, "params": [], "param_problems": [] }
```

The report finds what can be found by reading the script: a missing bracket, a misspelt keyword, a missing `draw`
or `pixel`, a bad `@param` line. A mistake that only shows when the script runs, such as calling a function that
does not exist or dividing text by a number, passes the report and appears afterwards in the state's
`scripts[].problem` (for example `line 2, column 3: Function not found: foo (i64)`) once a layer runs it.

| Field | Meaning |
|---|---|
| `ok` | whether the script compiles and has a `draw(g, f)` or `pixel(x, y, f)` |
| `error` | when not `ok`: `message`, and `line` and `column` when they are known |
| `mode` | `draw` or `pixel` (`pixel` wins if there are both) |
| `sound` | whether it reads the sound, so something has to listen |
| `params` | the settings it declares with `// @param`, in the same shape as an effect's `specs` |
| `param_problems` | `@param` lines that could not be used, each as a sentence with its line number |

A script that is running is replaced as soon as it is saved. If the new text does not compile, **the last
version that worked keeps running** and the problem appears in the state's `scripts[].problem`, so edits never
turn the lights off. A script that fails while it runs (an error, or running too long) shows up the same way.

`POST /api/script-check` with `{"source": "..."}` gives the same report without saving or running anything:
it is for showing mistakes while someone types. `GET /api/script-examples` lists `{name, description, source}`
for the scripts that come with the program.

Names are 1 to 40 characters, trimmed (`400` otherwise). A script is at most 64 KB (`413`) and 50 are kept
(`409`; replacing an existing one is always allowed). `DELETE` and `GET` answer `404` for a name that does not
exist. Deleting a script that a layer uses leaves that layer dark, and it recovers if a script of that name is
saved again. Any unknown JSON field is a `400`.

### Presets and layouts

A **preset** is a look: the effect with all its settings, plus the master brightness and gamma.
A **layout** is an arrangement: where every device sits on the canvas, whether it is lit and how
bright it is, and how devices are split into parts. Both are saved in the settings file, by name.

```sh
curl -X PUT  localhost:7878/api/presets/Night%20mode            # save the current look
curl -X POST localhost:7878/api/presets/Night%20mode/apply      # apply it
curl -X PUT  localhost:7878/api/layouts/Desk                    # save the current arrangement
curl -X POST localhost:7878/api/layouts/Desk/apply
curl -X DELETE localhost:7878/api/presets/Night%20mode
```

Names are 1 to 40 characters, spaces and any letters allowed (percent-encode them in the path),
and saving under an existing name replaces it. At most 100 of each. `400` for a bad name or a full
list, `404` for a name that is not saved. A preset whose effect no longer exists is refused with
`404` and changes nothing. Applying a layout puts every device it knows where it says, restores
the splits, and packs devices the layout does not know into free spots.

`POST /api/layout/reset` places every device on the canvas again. Each gets a default size
(at most about 90 canvas pixels across, smaller if it would not fit) and the first free
spot, scanning left to right and top to bottom.

## Connections

```sh
# an OpenRGB server on another computer
curl -X POST localhost:7878/api/backends -H 'content-type: application/json' \
     -d '{"kind": "openrgb", "id": "desk-pc", "host": "192.168.1.20", "port": 6742}'

# Govee lights on this network (found by themselves; "addresses" is optional)
curl -X POST localhost:7878/api/backends -H 'content-type: application/json' \
     -d '{"kind": "govee", "addresses": ["192.168.1.23"]}'

# five virtual devices
curl -X POST localhost:7878/api/backends -H 'content-type: application/json' -d '{"kind": "sim"}'

curl -X DELETE localhost:7878/api/backends/desk-pc
```

`id`, `host` and `port` are optional (defaults: the first free name out of `openrgb`,
`openrgb-2`, `openrgb-3`, ..., then `127.0.0.1` and `6742`; virtual devices default to `sim`,
`sim-2`, ...). An id is 1 to 32 characters: lowercase letters, digits, `-` and `_`,
starting with a letter or digit. A duplicate id is `409`. `POST` answers `201` with the
new connection's status, which starts as `connecting`: the connection is made in the
background, and a server that is not running is not an error here; the status says so.
Removing a connection removes its devices from the plot.

**Govee lights** (`kind: "govee"`, ids default to `govee`, `govee-2`, ...): the connection scans the local
network and each light that answers becomes a device with one LED (`kind: "light"`, name like `Govee H6199 724E`,
id `<connection>:<light's identity as a slug>`). `addresses` is an optional list of IPv4 addresses of lights to
talk to directly, for networks that do not carry the scan; an entry that is not an IPv4 address is `400`, as are more
than 32 entries and any unknown field. The status of the connection is `connected` once it listens, and its
`message` says how many lights it found (or, with none, that LAN control has to be switched on in the Govee Home
app). `error` means it could not listen on UDP port 4002 (another program has it, or another Govee connection: only one can run at a time) and it retries. Lights come and
go as they answer: one that is silent for 75 seconds leaves the device list and returns when it answers. A light
cannot be split into parts, and `/api/locate` does not apply to it. See [govee-notes.md](govee-notes.md) for the
protocol and what OpenLumen does with it.

## WebSocket

`GET /ws` (a normal WebSocket upgrade; from a browser the page must come from the daemon
itself or an allowed origin).

- **Text messages**: the full state JSON, once on connect and again after every change.
  Bursts of changes are merged into one message.
- **Binary messages**: preview frames, about 20 per second, only while at least one client
  is connected.
- Clients send nothing. A client that cannot keep up skips frames; it never slows others.

### Binary preview frame

All integers little-endian.

| Bytes | Type | Content |
|---|---|---|
| 1 | u8 | magic `0x4C` (`L`) |
| 1 | u8 | version, `1` |
| 2 | u16 | engine frames per second, times 10 |
| 4 | u32 | average time the engine spent on a frame, microseconds |
| 2 | u16 | preview width `w` (80) |
| 2 | u16 | preview height `h` (50) |
| `w*h*3` | u8 | canvas pixels, RGB, row by row (a quarter of the real canvas in each direction) |
| 2 | u16 | number of devices `n` |
| per device: 2 | u16 | length of the id in bytes |
| id length | UTF-8 | device id |
| 2 | u16 | number of LEDs `m` |
| `m*3` | u8 | the colour of each LED, RGB, in the order of `devices[].leds` |

LED colours are what is actually being sent: after master brightness, device brightness
and gamma. Devices that are switched off are left out. A decoder must reject a frame with
the wrong magic or version, or with bytes missing or left over; the reference decoder is
`web/src/api/preview.ts`, with tests against a frame captured from the daemon.

## Cross-origin rules

Browser requests are accepted only from the daemon's own address and from the origins in
the `allowed_origins` setting (default: the Vite dev server, `http://localhost:5173` and
`http://127.0.0.1:5173`). Anything else gets `403`. A request whose `Host` is not
`localhost`, `127.0.0.1` or `[::1]` also gets `403` while the daemon listens on loopback.
