<p align="center">
  <img src="desktop/branding/featheryone-banner.png" alt="FeatheryOne">
</p>

# FeatheryOne

My Linux desktop, put together as one system: Nobara 44 with Hyprland, the Caelestia shell and
Waywallen wallpapers. The colours come from the wallpaper and reach the bar, the terminal, GTK/Qt apps,
Steam and Discord.

This repo has the pieces that keep it running: snapshots before changes, backups, a reproducible build
of Hyprland and friends, a colour settings page inside the shell (with an optional liquid glass
look), a small Android app to check on and control the PC, a control panel for an old Android tablet
over USB or Wi-Fi, and an experimental core in Rust that runs in shadow mode until I switch it on.

It was made for my own machine. You can use it, but expect to adapt things.

## Quick start

```bash
git clone https://github.com/holid4y/FeatheryOneOS.git
cd FeatheryOneOS
./install.sh
```

Everything else (requirements, configuration, the Android app, recovery) is in the
[wiki](https://github.com/holid4y/FeatheryOneOS/wiki).

## License

[PolyForm Strict 1.0.0](LICENSE.md) for my code. Third-party files keep their own licenses, see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
