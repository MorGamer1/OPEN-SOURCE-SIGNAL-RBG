# Security model

OpenLumen is a tool for one person on one computer. Its security rests on one rule:

> **The API listens on `127.0.0.1` only, and anyone who can reach that address is trusted.**

There is no login, no token and no encryption.

## What a visitor could do

Anyone who can send requests to the API can change the lights, add or remove connections,
and make the daemon open a TCP connection to any host and port they name (that is what an
OpenRGB connection is). They cannot read files, run programs or change anything outside
OpenLumen's own settings file. The worst realistic outcome is mischief with your lighting,
or using the daemon to probe other machines on your network through "Add connection".

## What stops a web page from doing that

A web page open in your browser can send requests to `127.0.0.1` too. Two checks in
`crates/lumen-daemon/src/guard.rs` close the two classic holes:

| Check | Stops |
|---|---|
| `Host` must be `localhost`, `127.0.0.1` or `[::1]` (when the daemon listens on a loopback address) | **DNS rebinding**: a page that makes its own host name point at 127.0.0.1 reaches the daemon under *its own* name, which is refused. |
| A browser `Origin`, when present, must be the daemon itself or listed in `allowed_origins` | **Cross-site requests**: another site cannot `fetch` the API or submit a form to it. WebSocket handshakes carry an `Origin` too, so cross-site WebSockets are refused as well. |

Both checks are covered by tests against the real router (`tests/e2e.rs`, `guard.rs`),
including a WebSocket handshake from a foreign origin.

Requests with no `Origin`, such as `curl` or a script, are accepted; they are not a browser
attack and they already run on your computer.

`allowed_origins` defaults to the Vite dev server (`http://localhost:5173`,
`http://127.0.0.1:5173`) so that UI development works. Remove them from the settings file
if you do not develop the UI.

## What is not protected

- **Other users and programs on the same computer.** Anything running on this machine can
  talk to the API. On a shared computer, any other account can too.
- **A network exposure.** With `--listen 0.0.0.0:7878` or another non-loopback address the
  `Host` check is switched off (a LAN address is a legitimate name then). The `Origin` check
  still blocks other websites in browsers, but non-browser clients are not stopped by
  anything: the API is open to everybody who can reach the port. Do not do this on a network you do not fully trust,
  and never on the internet. If you need remote access, put a reverse proxy with
  authentication and TLS in front and keep OpenLumen on loopback.
- **The Govee connection.** While a Govee connection exists the daemon listens on UDP port 4002 on **every
  network adapter**, to hear the lights answer, and sends Govee's scan to the multicast group `239.255.255.250`. Anyone
  on the same network can send datagrams to that port. What they can do is limited: an answer is only used
  if it is JSON in the shape Govee documents *and* the address it names is the address it came from, at most 64 lights
  are kept, and the only thing the daemon then does with such an address is send that machine light-control messages
  (UDP port 4003). They cannot reach other machines through it, read anything, or change settings. Govee's LAN
  control has no authentication and no encryption either, so anyone on the network can also control the lights directly;
  that is Govee's design, not something OpenLumen adds. Without a Govee connection none of this is open.
- **The OpenRGB connection.** OpenRGB's SDK server has no authentication either. If you run
  it for another computer, it is open to that network.
- **Denial of service.** There are no rate limits. Requests are validated and bounded
  (JSON bodies are typed, numbers are clamped, parameter sets are checked before anything
  is applied), but a visitor can still keep the daemon busy.

## Why not add a login now

A password on a loopback-only personal tool adds a way to lock yourself out and a secret to
store, and protects nothing the two checks above do not. When remote access becomes a goal,
the right design is an access token, sent as a header and stored in the settings file; that
is on the [roadmap](../README.md#roadmap).

## Changing the guard

If you find a hole in `guard.rs`, fix it and add a test that fails without the fix. The
existing tests in `guard.rs` and `tests/e2e.rs` show the shape.
