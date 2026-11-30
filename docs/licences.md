# Licences

State on 2026-11-29. This page is the project's licence policy and the reasons for it. It is
not legal advice. Check the licence texts yourself before you publish or sell anything.

## The short version

- OpenLumen is licensed **MIT OR Apache-2.0**, at your option (`LICENSE-MIT`, `LICENSE-APACHE`).
- Hardware is reached through **OpenRGB, run as a separate program** and spoken to over the network. No OpenRGB
  code is copied, ported or linked. That is what lets OpenLumen keep a permissive licence (OpenRGB is GPL-2.0).
- **Nothing from SignalRGB is used.** Its public documentation only.
- Everything that ends up in the program, and everything used to build it, has a permissive licence. The only GPL
  code in the dependency tree is one test-only crate (see [the exception](#the-one-exception)).

## Policy

1. **Project licence.** MIT OR Apache-2.0. Changing it needs an explicit decision (see [When to revisit](#when-to-revisit)).
2. **OpenRGB is a separate program.** OpenLumen is a *client* of OpenRGB's SDK server (default `127.0.0.1:6742`).
   - Allowed: read OpenRGB's source and documentation to learn the protocol; write the facts down in our own words
     (`docs/openrgb-protocol-notes.md`); implement the client ourselves.
   - Not allowed: copy, translate or port OpenRGB source files, drivers, tables or tests into this repository;
     link an OpenRGB library; vendor a GPL crate or npm package.
3. **SignalRGB: public documentation only.** No SignalRGB program, effect, plugin or asset is decompiled, inspected or
   included. The licences of its device plugins and effect libraries are unchecked, so none of it is reused.
4. **Dependencies.** Code that ends up in the program, or is used to build it, must be under one of:
   MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unlicense, 0BSD, BSL-1.0, CC0-1.0, Unicode-3.0.
   For `A OR B` licences it is enough that one option is allowed. The web UI may also bundle fonts under OFL-1.1.
   Anything else (GPL, AGPL, LGPL, MPL, a licence we cannot identify) is refused until it is discussed and written
   down on this page.
5. **Test-only exceptions** are named in `scripts/licences.py` and listed on this page. They are never shipped.
6. **Check before you merge.** `python3 scripts/licences.py check` must pass. After adding or updating a dependency,
   run `python3 scripts/licences.py write` and commit `docs/third-party-licences.md`.
7. **Contributions** are accepted under the same dual licence. Apache-2.0 section 5 already says so for anything
   deliberately submitted, unless stated otherwise.
8. **Redistribution.** A zip or installer must contain `LICENSE-MIT`, `LICENSE-APACHE`, and the licence text of the
   bundled font. Shipping the *full notices* of every dependency (the MIT and Apache-2.0 notice requirements) is part
   of the packaging step on the roadmap and is **not done yet**.

## What ships, under which licence

| Part | Licence | Notes |
| --- | --- | --- |
| OpenLumen (all four parts of the repo) | MIT OR Apache-2.0 | our own code |
| Rust crates built into the daemon (114) | all permissive | full list in [third-party-licences.md](third-party-licences.md) |
| Rust crates used only to build (1) | permissive | |
| Web UI, built into the page: React, React DOM, Scheduler | MIT | |
| Barlow Semi Condensed typeface | OFL-1.1 | copyright The Barlow Project Authors. Bundled as font files; ship its licence text with `web/dist` |
| OpenRGB | GPL-2.0 | **not part of OpenLumen.** The user installs and runs it separately |
| SignalRGB | a trademark of its owners | not affiliated, nothing used |

If an installer ever *bundles* OpenRGB next to OpenLumen, treat that as its own decision: OpenRGB's GPL terms
(licence text and a way to get its source) would then apply to that program. They would still not apply to OpenLumen.

## The one exception

| Crate | Licence | Where | Why it is acceptable |
| --- | --- | --- | --- |
| `openrgb` 0.1.2 | GPL-2.0 | dev-dependency of `lumen-openrgb`, used by `tests/crosscheck.rs` | an independent client library used to check our packets against someone else's (protocol 3 only). It is compiled into test programs only. It is not in the daemon, the zip or any installer |

It is the reason the README says "no OpenRGB *code*" and not "no GPL code in the repository". Open decision: keep it
(the cross-check is useful) or replace it with a hand-written reference. Until that is decided it stays.

## Things to know

- **`sync_wrapper` is Apache-2.0 only** (pulled in by `axum` and `tower`, so it *is* in the daemon). That is fine under
  MIT OR Apache-2.0. It matters only if the project ever moved to GPL-2.0 *only*: the FSF treats Apache-2.0 as
  incompatible with GPL-2.0 (it is compatible with GPL-3.0).
- **`cpal` is Apache-2.0** (listening to the sound playing on Windows; a Windows-only dependency, so other builds do not
  contain it). It brings in the Microsoft `windows` crates (MIT OR Apache-2.0). Same note as `sync_wrapper`: fine under
  MIT OR Apache-2.0, and a reason to keep the project off GPL-2.0-only.
- **Not checked: whether OpenRGB is "GPL-2.0 only" or "GPL-2.0 or later".** It matters only if we ever wanted to reuse
  its code.
- **`scripts/licences.py` trusts what each package declares** about its own licence. It does not read licence files or
  detect a wrong declaration.
- Native USB drivers are **not planned for now**. Hardware support is OpenRGB's job (see
  [architecture.md](architecture.md#decisions)). They would be reconsidered only if a device you own is not supported
  by OpenRGB (see [When to revisit](#when-to-revisit)).

## When to revisit

Reopen the licence question only if one of these happens:

- A device we need is not supported by OpenRGB and the practical way to support it is to **reuse OpenRGB's driver
  code**. That would require releasing OpenLumen under GPL-2.0, which has costs: anyone distributing it must release
  their source under GPL, contributions become GPL, going back later is hard, and `sync_wrapper` (above) would have to
  be dealt with. Writing a driver from scratch from public documents or your own captures does not trigger this.
- A dependency we want is not under an allowed licence.
- OpenLumen is to be sold or bundled into a closed product. That needs the permissive licence and a notices review.

## How to check

```sh
python3 scripts/licences.py check     # fails if a dependency breaks the policy
python3 scripts/licences.py write     # regenerates docs/third-party-licences.md
```

It reads the Rust crates with `cargo metadata --locked` and the web UI from `web/package-lock.json`, so it works
without `npm install`. It needs Python 3 and Cargo.
