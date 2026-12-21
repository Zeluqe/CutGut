<div align="center">

<h1>CutGut</h1>

<p><strong>A simpler way to find, edit and share your gameplay clips.</strong></p>

<p>
  <a href="docs/INSTALL.md"><img src="https://img.shields.io/badge/Windows%2010%20%2F%2011-0078D6?style=flat&logo=windows11&logoColor=white" alt="Windows 10/11"></a>
  &nbsp;
  <a href="docs/INSTALL.md#linux-port"><img src="https://img.shields.io/badge/Linux%20%7C%20Wayland%20%2B%20KDE%20Plasma-FCC624?style=flat&logo=linux&logoColor=black" alt="Linux Wayland KDE Plasma"></a>
  <br>
  <a href="https://github.com/Zeluqe/CutGut/releases/latest"><img src="https://img.shields.io/github/v/release/Zeluqe/CutGut?style=flat-square&label=Release" alt="Release"></a>
  &nbsp;
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-555555?style=flat-square" alt="MIT License"></a>
</p>

<a href="docs/screenshots/editor.png">
  <img src="docs/screenshots/editor.png" alt="CutGut editor" width="900">
</a>

</div>

CutGut helps you turn your gameplay recordings into clips worth sharing. Find the recording you're looking for, trim the parts you don't need, crop it for your favourite platform and export it in just a few clicks.

Need to send a clip on Discord but it's too big? Just set a file size limit and CutGut takes care of the rest. No guessing settings, no jumping between apps, and no exporting the same clip five times.

I started building CutGut because editing my own gameplay clips was getting annoying. I'd find a recording, open another app to trim it, try to shrink it, check the file size, and repeat the whole process when it didn't fit. I wanted something that handled all of that in one place.

So I made it.

<p align="center">
  <a href="docs/INSTALL.md">
    <img src="https://img.shields.io/badge/Download_%26_Install-0078D6?style=for-the-badge" alt="Download & Install">
  </a>
  &nbsp;
  <a href="docs/BUILDING.md">
    <img src="https://img.shields.io/badge/Building_from_source-374151?style=for-the-badge" alt="Building from source">
  </a>
  &nbsp;
  <a href="docs/ADVANCED.md">
    <img src="https://img.shields.io/badge/Advanced_documentation-374151?style=for-the-badge" alt="Advanced documentation">
  </a>
</p>

## What can you do with CutGut?

- **Find your clips easily** – recordings are grouped by game, with thumbnails, search and favourites.
- **Cut out the good parts** – trim your recordings and fine-tune the start and end down to individual frames.
- **Get the right format** – crop clips for TikTok, YouTube Shorts, Instagram or wherever you want to share them.
- **Keep files under a size limit** – make your clips fit Discord's 20 MB limit or any other target you choose.
- **Save moments you almost missed** – use Instant Replay to save the last few seconds of gameplay with a shortcut.
- **Control your audio** – adjust individual audio tracks, mute what you don't need or mix everything together.

## Technologies

| Area | Technologies |
|---|---|
| Core | Rust |
| Interface | eframe / egui |
| Media | FFmpeg |
| Windows | Windows APIs |
| Linux | Wayland, KDE Plasma, gpu-screen-recorder, VA-API |

## Documentation

- [Download and installation](docs/INSTALL.md)
- [Building from source](docs/BUILDING.md)
- [Advanced documentation](docs/ADVANCED.md)
- [Recorder](docs/RECORDER.md)
- [Export quality and hard limit](docs/EXPORT_QUALITY_AND_HARD_LIMIT.md)

## License

MIT. See [LICENSE](LICENSE).
