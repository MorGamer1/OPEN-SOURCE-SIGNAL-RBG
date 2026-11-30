# OpenRGB SDK protocol: what OpenLumen uses

OpenLumen controls hardware by being a *client* of an OpenRGB SDK server. This note records
the parts of the wire protocol the client in `crates/lumen-openrgb` relies on.

## Provenance, and how far to trust it

OpenRGB is GPL-2.0. The protocol was learned by reading OpenRGB's source and documentation
(`RGBController.cpp`, the network client and server). No OpenRGB code is included or linked;
`lumen-openrgb` is an independent implementation, so the project's licence is unaffected.

| Checked against | Covers |
|---|---|
| OpenRGB's source (read, not copied) | everything below, including the field order of every protocol version up to 5 |
| A scripted mock server written for this project (`crates/lumen-openrgb/tests/common`) | the client's behaviour: negotiation, timeouts, hang-ups, requests answered in any order, hot-plug, partial data |
| An independent client library, `openrgb` 0.1.2 on crates.io (dev-dependency of the tests only) | our packets and our parser against someone else's, **for protocol 3 only** |
| **A real OpenRGB server** | **not done.** Protocol 4 and 5 are covered only by the notes taken from the source. |

If something misbehaves against a real server, start here: this is the part with the least
independent evidence.

## Packets

All integers are little-endian. Every packet starts with a 16-byte header:

| Bytes | Content |
|---|---|
| 4 | `"ORGB"` |
| 4 | device index (0 for packets that are not about one device) |
| 4 | packet id |
| 4 | payload size in bytes |

A packet larger than 8 MiB is refused (that is the server's own limit).

Packet ids used:

| Id | Name | Direction | Payload |
|---|---|---|---|
| 0 | `REQUEST_CONTROLLER_COUNT` | client to server, answered | none; reply `u32` count |
| 1 | `REQUEST_CONTROLLER_DATA` | client to server, answered | `u32` protocol version (omitted for protocol 0); reply: the device description |
| 40 | `REQUEST_PROTOCOL_VERSION` | client to server, answered | `u32` highest version the client speaks; reply `u32` the server's |
| 50 | `SET_CLIENT_NAME` | client to server | NUL-terminated string, no reply |
| 100 | `DEVICE_LIST_UPDATED` | server to client | none; a device was added, removed or rescanned |
| 1050 | `RGBCONTROLLER_UPDATELEDS` | client to server | see below |
| 1051 | `RGBCONTROLLER_UPDATEZONELEDS` | client to server | implemented, not used by the daemon |
| 1052 | `RGBCONTROLLER_UPDATESINGLELED` | client to server | implemented, not used by the daemon |
| 1100 | `RGBCONTROLLER_SETCUSTOMMODE` | client to server | none |
| 1101 | `RGBCONTROLLER_UPDATEMODE` | client to server | `u32` total payload size, `i32` mode index, then the mode written exactly as in a device description (see below) |

Not implemented: saving modes, profiles, resizing zones, the plugin packets.
OpenLumen never edits a device's own modes. It streams per-LED colours, and at shutdown it uses
`UPDATEMODE` once to put a device back in the mode it was in before (see "Putting a device back").

## Starting a session

1. Connect (3 s timeout; Nagle's algorithm off).
2. Send `REQUEST_PROTOCOL_VERSION` with our maximum, **5**. Both sides then use the lower
   of the two versions. A server that does not answer within 1.5 s is treated as protocol 0
   (servers from before versioning never answer). A server newer than 5 is simply spoken to
   at 5.
3. Send `SET_CLIENT_NAME` ("OpenLumen").
4. `REQUEST_CONTROLLER_COUNT`, then `REQUEST_CONTROLLER_DATA` for index 0 to count-1.
5. From then on, handle `DEVICE_LIST_UPDATED` by reading the list again.

Replies are matched to requests by (packet id, device index), oldest request first, so
several requests can be in flight. Packets nobody asked for are ignored.

## Device description

Strings are `u16 length (including the final NUL)` followed by the bytes. The payload
starts with a `u32` total size.

```
controller:  u32 size
             u32 device type
             string name
             string vendor                       (protocol 1+)
             string description, version, serial, location
             u16 mode count
             i32 active mode
             mode * count
             u16 zone count
             zone * count
             u16 LED count
             led * count
             u16 colour count
             colour * count                      (4 bytes each: r g b 0)
             u16 count, string * count           LED display names   (protocol 5+)
             u32 flags                                               (protocol 5+)

mode:        string name
             i32 value
             u32 flags
             u32 speed min, speed max
             u32 brightness min, brightness max                      (protocol 3+)
             u32 colours min, colours max
             u32 speed
             u32 brightness                                          (protocol 3+)
             u32 direction
             u32 colour mode        1 = one colour per LED; other values: none, mode specific, random
             u16 colour count, colour * count

zone:        string name
             u32 type     0 single, 1 linear, 2 matrix, 3 linear loop,
                          4 matrix loop X, 5 matrix loop Y, 6 segmented
             u32 LEDs min, LEDs max, LEDs count
             u16 matrix size in bytes (0 = no matrix)
               u32 height, u32 width, u32 * (height*width)   LED index per cell, 0xFFFFFFFF = empty
             u16 segment count                                       (protocol 4+)
               string name, u32 type, u32 start index, u32 LED count
             u32 flags                                               (protocol 5+)

led:         string name
             u32 value
```

Details that are easy to get wrong:

- A zone's **first LED index is not sent**. It is the sum of the `LEDs count` of the zones
  before it, which is how OpenRGB's own client derives it.
- The matrix size field is in bytes and must equal `8 + 4 * height * width`; a mismatch is
  treated as a protocol error rather than guessed at.
- Every read is bounds-checked; a truncated description is an error, never a panic or an
  out-of-range read (a test cuts valid data at every possible length).
- The `value` field of modes and of LEDs exists only below protocol 6. Protocol 6 is not
  implemented: the client never offers more than 5, and refuses to parse a description
  for a higher version.

## Sending colours

A colour on the wire is four bytes: red, green, blue, 0.

`UPDATELEDS` payload: `u32 payload size` (including this field itself), `u16 colour count`,
then the colours. One packet sets every LED of one device, in the order of the device's LED
list. A frame for several devices is several packets sent in a single write.

**The first field is the whole payload size, not that size minus 4.** OpenRGB's own client
writes it that way and its current server rejects anything else (a legacy workaround for
older clients applies only to protocol 4 and below, and only if enabled). The independent
`openrgb` crate writes the smaller number; a test records that difference on purpose and
asserts ours.

Before streaming, a device whose active mode does not take one colour per LED (colour mode
other than 1) gets `SETCUSTOMMODE`, which asks the server to switch it to its Direct,
Custom or Static mode. That changes what the device is doing: it stays in that mode after
OpenLumen stops.

## Pacing

The server handles a connection's packets one after another, and some controllers (RGB
over a slow bus, for example) take a long time per update. Writing faster than that makes
frames queue up inside the socket buffers and the lights fall
seconds behind the effect. So after every batch the backend sends `REQUEST_CONTROLLER_COUNT`
and waits for the answer: the server answers in order, so the reply means "everything
before this is done". That cheap request is used as a barrier (`Client::sync`).

## Things to check on a first real run

- Does the device list match what OpenRGB's own window shows, with sensible LED positions?
  (Positions are derived from zones: matrix zones keep their map, linear zones become a
  row, loops a circle. See `backends/layout.rs`.)
- Do colours arrive in the right order on an irregular device (a keyboard with a matrix
  map)?
- Does a device whose mode is not per-LED switch correctly on connect?
- Does hot-plugging a device in OpenRGB make it appear or disappear without a restart?
- Which `device_fps` does each controller tolerate? Lower it for flicker.

## Putting a device back

Before the first `SETCUSTOMMODE` for a device, the daemon keeps a copy of the mode that was active
(the parsed `Mode`, from the device description). When OpenLumen stops, it sends `UPDATEMODE` for
that mode and then a `sync` (the cheap count request), so the server has handled it before we
disconnect. Nothing is sent after that.

The mode is written the way a device description writes it: name (`u16` length including the
NUL, then the bytes and the NUL), `i32` value, `u32` flags, speed min and max, brightness min and
max (protocol 3 and up), colour min and max, speed, brightness (protocol 3 and up), direction,
colour mode, `u16` colour count and the colours (4 bytes each). `controller::encode_mode` is the
mirror of `parse_mode`, and a test round-trips a mode through both at every protocol version.

How sure we are of this layout:

- The packet id (1101) and the field order are confirmed by the independent client library that
  `tests/crosscheck.rs` uses: it sends the same bytes for the same mode. The one difference is the
  first field, which that library fills with the payload size minus the size field itself, as it
  does for the LED packets (see the note at the top of that test); we follow OpenRGB's own client
  and send the full payload size.
- Not yet confirmed against a real server. If a device does not come back, that is what to look at
  first. `--keep-lights` turns the whole thing off.

