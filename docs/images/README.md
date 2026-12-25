# Pictures

The main README uses these names. Replace a file, keep its name.

All of them come from a release build with `--demo`, so they show no real network. English, 3D
quality High, window of 1080 x 760 points, display scaling 150% or more (at least 1620 x 1140 pixels).
Only the window, without desktop or shadow. Wait until the numbers have stopped moving. PNG,
compressed without loss, under 600 KB each.

| File | Theme | Command, after `network-doctor.exe --demo --language en --graphics high --place 100,100,1080,760` | What must be visible |
|---|---|---|---|
| `home-dark.png` | dark | `--theme dark --screen home` | All links up, response time under each, the three buttons |
| `home-light.png` | light | `--theme light --screen home` | The same moment, same size |
| `repair.gif` | dark | `--theme dark --screen repair --fake dns` | See below |
| `speed.png` | dark | `--theme dark --screen speed --test-speed` | A finished test with download, upload, the three response times and the grade |
| `history.png` | dark | `--theme dark --screen history` | Range Week, both charts, at least two outages with their place |
| `wifi.png` | dark | `--theme dark --screen wifi` | Own network marked, several neighbours, two bands to choose from |
| `diagnostics.png` | dark | `--theme dark --screen diagnostics` | All four targets, the DNS comparison finished, the IP configuration |

`repair.gif`: 8 to 10 seconds, 1080 px wide, 20 frames per second, under 8 MB. Start with the check
running, the links turn green one by one, DNS fails, the proposal appears, the pointer clicks it and
the confirmation opens. Hold the last frame for two seconds. No cuts.

`social-preview.png` (1280 x 640) is the picture for links to the repository. It is not used in the
README; it is uploaded under Settings, General, Social preview.
