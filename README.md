# search-win

A small web browser for Windows built with Rust, [tao](https://github.com/tauri-apps/tao), and [wry](https://github.com/tauri-apps/wry).

The toolbar sits on a native DWM blur window, while the actual UI is rendered in HTML. This keeps text crisp and still gives the bar a real glass backdrop.

![Screenshot](.github/screenshot.png)

## Features

- Tabbed browsing with a compact toolbar
- Address bar for URLs and search queries
- Switchable search engine
- Home page with widgets: clock, date, weather, pomodoro, and buddy
- Reading mode for article pages
- Custom photo backgrounds on the home page
- Bundled Montserrat fonts

## Project layout

- `src/main.rs`: app entry, window setup, navigation, persistence
- `src/bar.rs`: native Windows blur veil (DWM + Direct2D)
- `src/bar.html`: toolbar UI
- `src/home.html`: home page
- `src/widgets/`: widget pages
- `src/assets/`: fonts and photos
- `buddy_images/`: images used by the buddy widget

## Build

You need Rust (stable toolchain) on Windows. WebView2 also needs to be available on the system.

```bash
cargo run
```

Release build:

```bash
cargo build --release
```

## Notes

- The native blur module is Windows only.
- Preferences are saved locally in `search-win/prefs.json` under your config directory.
