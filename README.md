<div align="center">

<img src="build/icon.png" width="96" alt="">

# Network Doctor

Finds out why the internet is down, and fixes what can be fixed from your computer.

[**Download for Windows**](https://github.com/CyberKird/network-doctor/releases/latest/download/Network-Doctor-Setup-x64.exe)
&nbsp;·&nbsp; [All downloads](https://github.com/CyberKird/network-doctor/releases/latest)
&nbsp;·&nbsp; [What's new](CHANGELOG.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.png">
  <img src="docs/images/home-light.png" width="860" alt="The home screen: this computer, the router, the provider and the internet, joined by cables, with a response time under each">
</picture>

</div>

When a page does not load, the cause can sit in your computer, in the router, at your provider or
further away. Network Doctor checks these links one after the other, starting at your computer,
and tells you in plain words which one is broken and what to try.

It is free, has no ads and no account, and speaks English and Romanian.

## What it does

**Fix my internet.** Checks the adapter, the router, the line and DNS, in this order, then
suggests one step. Nothing on your computer changes until you confirm it.

<img src="docs/images/repair.gif" width="860" alt="Fix my internet checks one link after the other, finds that DNS does not answer and offers to switch to a public DNS">

**Speed test that shows more than speed.** Measures download, upload, and how slow everything else
gets meanwhile. That last number explains why calls break up on a line that looks fast. It also
works on very slow lines, and shows kb/s instead of a zero.

**Monitor and history.** If you turn it on, it checks the line every half minute from the tray and
notes each outage, along with where it happened: at home, on the line to the provider, inside the
provider's network, or beyond it. *Report for the provider* copies all of that as text you can
paste into a complaint.

**Wi-Fi.** Your signal, your channel, and which neighbours share it. Tells you when the same
network is also in reach on 5 GHz.

**Router in one click.** Opens the page of your router and copies the password you saved, ready to
paste.

**Tools, each with what it costs.** Clear the DNS cache, renew the IP address, restart the adapter,
switch to public DNS and back, reset Winsock or the whole network. Before you click, you see
whether it interrupts the connection or needs a restart.

**Adapters.** Turn them on and off. Performance mode switches off the power saving of the network
driver, and *Original settings* puts back what was there before.

<table>
  <tr>
    <td><img src="docs/images/speed.png" alt="Speed test: download, upload and response time under load"></td>
    <td><img src="docs/images/history.png" alt="History: response times over a week and the list of outages"></td>
  </tr>
  <tr>
    <td><img src="docs/images/wifi.png" alt="Wi-Fi: networks nearby, drawn over the channels they use"></td>
    <td><img src="docs/images/diagnostics.png" alt="Diagnostics: response, loss, DNS servers and the IP configuration"></td>
  </tr>
</table>

## Download

Windows 10 (version 1809 or newer) or Windows 11, 64-bit.

| | |
|---|---|
| [**Installer**](https://github.com/CyberKird/network-doctor/releases/latest/download/Network-Doctor-Setup-x64.exe) | For most people. Installs for your account only, needs no administrator, and can update itself. |
| [**Zip**](https://github.com/CyberKird/network-doctor/releases/latest/download/Network-Doctor-Portable-x64.zip) | The same program without installing: unpack and run. Settings are still kept in your user profile. |

On **Linux and macOS**, [version 4.2.1](https://github.com/CyberKird/network-doctor/releases/tag/v4.2.1)
is the last one for now. It is an older, simpler app.

**Coming from version 4?** Click the update inside the app, or run the new installer. It replaces
the old version and keeps your theme, router password and adapter settings.

### "Windows protected your PC"

The installer is not signed, because a certificate costs money every year and this is a free
project. Until enough people have downloaded a version, SmartScreen warns about it. To continue,
click **More info**, then **Run anyway**.

If you would rather check first, compare the file with `SHA256SUMS.txt` from the same release:

```powershell
Get-FileHash .\Network-Doctor-Setup-x64.exe
```

With the [GitHub CLI](https://cli.github.com) you can also verify that it was built from this
repository:

```powershell
gh attestation verify .\Network-Doctor-Setup-x64.exe --repo CyberKird/network-doctor
```

## Privacy

There is no telemetry, no account and no server of ours. Settings, history and logs stay in
`%APPDATA%\NetworkDoctor`. The router password is encrypted by Windows for your user.

A network tool has to talk to the network, so this is the whole list:

| When | Who is contacted |
|---|---|
| Checks and diagnostics | your router, `1.1.1.1` (Cloudflare), `8.8.8.8` and `google.com` (Google) |
| Looking for a sign-in page, as in hotels | `connectivitycheck.gstatic.com` (Google) |
| Comparing DNS servers | Cloudflare, Google, Quad9, OpenDNS and your own, asked about five well-known sites |
| Speed test, and the small probes of the monitor | `speed.cloudflare.com` |
| Monitor, only if you turn it on | your router, `1.1.1.1` and its IPv6 address, your DNS server, and the first routers of your provider |
| Looking for updates at start, which you can turn off | `github.com` |

## Questions

**Why does it ask for administrator rights?** The app runs without them. Windows asks only for the
one step that needs them, such as restarting an adapter, and only after you clicked it.

**How much data does it use?** A speed test takes a few hundred MB on a fast line and very little on
a slow one. The small probes of the monitor take about 1 MB each (twice that with IPv6), a few more when
it confirms a slowdown. They stop at a daily limit and can be turned off.

**Can it repair a problem at my provider?** No. It can show that the problem is there, and since
when, which usually makes the call shorter.

**How do I remove it?** In Windows settings, under Apps. The uninstaller asks whether to delete your
settings and history as well. Public DNS and performance mode are settings of Windows and stay, so
undo them in the app first.

**It is wrong about my network.** Please [open an issue](https://github.com/CyberKird/network-doctor/issues/new/choose)
and attach the report from the Diagnostics screen.

## Build it yourself

You need [Rust](https://rustup.rs) and the Visual Studio Build Tools with *Desktop development with
C++*. The right Rust version installs itself on the first run.

```powershell
git clone https://github.com/CyberKird/network-doctor
cd network-doctor
cargo run --release -- --demo
```

`--demo` shows made-up data and changes nothing on your computer; leave it out for the real thing.
[CONTRIBUTING.md](CONTRIBUTING.md) explains how the code is laid out, and
[docs/releasing.md](docs/releasing.md) how the installer is made.

The app is written in Rust with [GPUI](https://www.gpui.rs), the interface library of the Zed
editor. A modified copy is in `vendor/gpui`.

## Support

If it saved you a call to your provider, you can
[buy me a coffee on Ko-fi](https://ko-fi.com/joltarise). Bug reports help just as much.

## License

Copyright (C) 2026 CyberKird. [GPL-3.0-or-later](LICENSE): use it, read it, change it and share it;
versions you pass on must stay open under the same license. GPUI is Apache-2.0, the Atkinson
Hyperlegible fonts are under the SIL Open Font License. The full list ships with the app as
`THIRD-PARTY.txt`.
