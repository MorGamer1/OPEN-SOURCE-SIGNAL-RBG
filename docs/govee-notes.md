# Govee lights: what OpenLumen uses

OpenLumen controls Govee lights through Govee's **LAN API**: small UDP messages sent over the home network, with
no account, no key and no internet. This note records the facts the backend in
`crates/lumen-daemon/src/backends/govee.rs` relies on.

## Provenance, and how far to trust it

The facts come from Govee's own public page, the **"LAN API User Guide"** (`app-h5.govee.com/user-manual/wlan-guide`),
read on 2026-12-01, in the page's English text. The page is built by a script, so it was read from the text that
script contains. No community project, no Govee program and no Govee app was looked at, and no Govee code is used.
The facts are written here in our own words.

| Checked against | Covers |
|---|---|
| Govee's LAN API User Guide (read) | everything below |
| A fake Govee light written for this project (`govee.rs` tests, `tests/e2e.rs`) | what the backend sends and how it reacts to replies, loss and silence |
| **A real Govee light** | **not done.** Nobody has tried it on one yet. |

If something misbehaves with a real light, start here: it is the part with the least independent evidence.

## What the page says

**Turning it on.** The light must be added in the Govee Home app with Wi-Fi connected, and the **LAN switch** in its
Device Settings turned on. Only the products on Govee's supported list have the switch. If a listed product shows
no switch, unplug it, plug it in again and wait about 30 minutes.

**Finding lights.** A light with LAN control on joins the multicast group `239.255.255.250` and listens on UDP port
**4001**. The client joins that group, sends a "request scan" message to port 4001, and listens on UDP port **4002**
for the answers.

```json
{ "msg": { "cmd": "scan", "data": { "account_topic": "reserve" } } }
```

`account_topic` has to be `"reserve"`; nothing else is allowed. Each light answers with the scan message again,
carrying its details:

```json
{ "msg": { "cmd": "scan", "data": { "ip": "192.168.1.23", "device": "1F:80:C5:32:32:36:72:4E", "sku": "Hxxxx",
  "bleVersionHard": "3.01.01", "bleVersionSoft": "1.03.01", "wifiVersionHard": "1.00.10", "wifiVersionSoft": "1.02.03" } } }
```

`ip` is the light's own IPv4 address, used for control. `device` is its unique identity. `sku` is its model.
The four version fields are the Bluetooth and Wi-Fi hardware and software versions.

**Controlling a light.** The client sends UDP messages to the light's IP address on port **4003**:

| Message | Meaning |
|---|---|
| `{"msg":{"cmd":"turn","data":{"value":0}}}` | `value` 0 is off, 1 is on |
| `{"msg":{"cmd":"brightness","data":{"value":20}}}` | a whole number from 1 to 100 |
| `{"msg":{"cmd":"colorwc","data":{"color":{"r":0,"g":12,"b":8},"colorTemInKelvin":7200}}}` | colour or colour temperature. `r`, `g`, `b` are 0 to 255. `colorTemInKelvin` is 2000 to 9000. If it is not 0 the light turns that temperature into a colour and ignores `r`, `g`, `b`. If it is 0 the light uses `r`, `g`, `b` |
| `{"msg":{"cmd":"devStatus","data":{}}}` | asks for the light's state; the light answers |

The answer to `devStatus`:

```json
{ "msg": { "cmd": "devStatus", "data": { "onOff": 1, "brightness": 100, "color": { "r": 255, "g": 0, "b": 0 }, "colorTemInKelvin": 7200 } } }
```

Of the four commands, only `devStatus` is answered. The others get no answer.

## What the page does not say

- **How often a light can be told a new colour.** No limit is given. UDP has no delivery guarantee and the light
  gives no confirmation, so a message can be lost.
- **Which port the `devStatus` answer comes back to.** OpenLumen sends from port 4002 and listens there, so an
  answer to either the sending port or port 4002 arrives.
- **Controlling the parts of a strip, or a separate colour for each LED.** The page documents one colour per light.
  Nothing else is used.
- **Terms of use.** The page says nothing about licence or terms.

## What OpenLumen does with it

- **One light is one device with one LED.** Whatever colour the effect has where the device sits on the plot is
  what it is told. It can be moved and resized on the plot like any device, but it cannot be split into parts.
- **Finding.** On start and then every 30 seconds it sends the scan. A light that has not answered for 75 seconds
  disappears from the device list and comes back when it answers again. Because multicast does not always cross
  every network adapter (a PC with a VPN or a virtual machine adapter often sends it the wrong way), a connection can
  also be given **addresses**: lights it should talk to directly, found by `devStatus` instead of the scan.
- **Colours.** The first colour turns the light on, sets its brightness to 100 (so that the colour is the whole
  story) and sends the colour. After that only a changed colour is sent, at most **10 times a second** per light
  (an assumption: the page gives no figure). The same colour is sent again every 5 seconds, so a lost message
  mends itself. Black means `turn` 0.
- **Putting it back.** Before the first change it asks the light for its state (`devStatus`). When OpenLumen stops,
  it sends that brightness, colour or colour temperature and on or off state back. Like the OpenRGB restore, it
  runs at shutdown only, and a killed program restores nothing. If the light never answered the question there is
  nothing to put back.
- **One connection.** The port is fixed by Govee, so only one Govee connection can listen at a time; a second
  one reports that the port is taken and retries. One connection finds every light on the network.
- **Safety checks.** The program listens on UDP port 4002 on every network adapter while a Govee connection exists.
  An answer is only believed if the `ip` in it is the address it came from; at most 64 lights are kept; a message
  that is not the expected JSON is ignored.
