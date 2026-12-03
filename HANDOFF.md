# PasteFlow — Project Handoff

Date: 2026-12-03  
Repository: `/home/unss/PasteFlow` (branch `fix/text-order-and-scroll-bar` on `55fd6df`; uncommitted changes built & installed)  
Target Environment: Linux Mint 22.1 Cinnamon (X11, Mesa `llvmpipe`, GTK 4.14.5, GtkSourceView 5.12.0, Rust `1.100.0`)

---

## 1. Current Status

All planned milestones (**M0–M10**) plus live-desktop X11/UI polish are **complete, tested, built in release mode, and installed** on this machine:

- **Installed binary**: `~/.local/bin/pasteflow` (`v0.1.0`, 12 MB stripped LTO release binary)
- **App launcher**: `~/.local/share/applications/app.pasteflow.PasteFlow.desktop`
- **Icon**: `~/.local/share/icons/hicolor/scalable/apps/app.pasteflow.PasteFlow.svg`
- **Autostart**: `~/.config/autostart/app.pasteflow.PasteFlow.desktop` (`--background`, CopyQ autostart disabled)
- **Measured live footprint**: ~0% idle CPU (event-driven XFixes, zero polling), ~100 MB PSS RAM, zero network crates.

---

## 2. Workspace Architecture

```text
/home/unss/PasteFlow/
├── Cargo.toml                         # Rust workspace (edition 2024, opt-level=3, lto=thin, strip=true)
├── crates/
│   ├── pf-core/                       # Pure domain crate (no GTK, no X11)
│   │   └── src/
│   │       ├── model.rs               # ClipKind, ClipRecord, SpaceRecord, QueueItemRecord, ClipFilter
│   │       ├── config.rs              # AppPaths, TOML Config, ShortcutSpec, exclusions, theme/density
│   │       ├── backend.rs             # ClipboardBackend trait, ClipboardEvent, HotkeyAction
│   │       ├── redact.rs              # Redacted<T> wrapper preventing payload leaks in logs
│   │       └── detect/                # Smart detectors: url, color (HEX/RGB/HSL), code, secret, email, phone, number
│   ├── pf-store/                      # Persistence crate (bundled SQLite WAL + FTS5 trigram)
│   │   ├── migrations/001_init.sql    # Schema: spaces, clips, clip_formats, images, queue_items, clips_fts
│   │   └── src/
│   │       ├── lib.rs                 # Store CRUD, batch delete_clips, touch_clip, FTS5/LIKE search, retention, Spaces, Queue, backups, recovery, JSON export/import
│   │       ├── blobs.rs               # Content-addressed atomic blobs + bounded 256px PNG thumbnails + orphan sweep
│   │       └── ephemeral.rs           # RAM-only Zeroizing<Vec<u8>> store for secrets & ≤1 h expiry clips (+ touch)
│   ├── pf-x11/                        # Pure-Rust X11 clipboard & input engine (x11rb)
│   │   ├── src/
│   │   │   ├── lib.rs                 # Probe helpers, XTEST chord injection, keymap lookup
│   │   │   ├── engine.rs              # X11Engine: XFixes monitor, ICCCM/INCR reader & server, owner ID, password hint, SAVE_TARGETS, empty-clipboard guard, debounced PRIMARY
│   │   │   └── hotkeys.rs             # XGrabKey manager (conflict detection), pointer query, XID overlay placement, _NET_ACTIVE_WINDOW focus restore, modifier-release wait
│   │   └── tests/                     # m0_spikes.rs, m1_engine.rs, m3_hotkeys.rs (Xvfb-ready)
│   ├── pf-app/                        # Native GTK4 application + CLI (`pasteflow`)
│   │   └── src/
│   │       ├── main.rs                # CLI (`--headless`, `list`, `search`, `show`, `copy`, `delete`, `pin`, `clear`) & GUI dispatch
│   │       ├── app.rs                 # Single-instance GtkApplication, GLib unix_fd watch + x11rb event drain, expiry scheduler, QueueController wiring, Wayland degraded mode
│   │       ├── tray.rs                # StatusNotifierItem tray via ksni (no GTK3)
│   │       ├── autostart.rs           # XDG autostart desktop file helper
│   │       ├── cinnamon_keys.rs       # gsettings custom keybindings provider (preserves existing custom0)
│   │       ├── queue.rs               # Paste Queue state machine (in-flight tracking, rapid-press buffer, 2s timeout)
│   │       └── ui/
│   │           ├── mod.rs             # Shared UI helpers, minimal ListStore diffing (sync_clip_model), scroll-preserving SingleSelection & MultiSelection sync, merge_and_sort_clips
│   │           ├── style.css          # Warm pastel card design system (inspired by colors.png), .pf-dark charcoal theme, contextual bulk action bar
│   │           ├── main_window.rs     # 1000×640 window: fixed 220px sidebar, drag-and-drop Spaces, MultiSelection ListView + Select checkboxes + bulk action bar, F9 detail toggle, dark/light toggle
│   │           ├── overlay.rs         # Floating 460×520 quick picker at pointer: filter pills, ephemeral+persistent merge, Click/Enter auto-paste, Shift+Enter copy, Tab filter, Esc restore focus
│   │           ├── detail.rs          # GtkSourceView5 syntax preview + language override, color swatch/HEX/RGB/HSL, URL info, full image preview/Save/Open, expiry selector
│   │           ├── queue_view.rs      # Paste Queue screen: Universal Paste, Manual mode, FIFO list, Alt+Up/Down reorder
│   │           ├── shortcut_dialog.rs # Live key recorder, conflict status, Pastily preset, Cinnamon provider toggle
│   │           ├── spaces_dialog.rs   # Space create/edit/delete, Move-to-Space (Ctrl+M), Rename Clip (F2)
│   │           └── settings.rs        # 5-tab Settings window (incl. Default auto-expire presets & custom duration) + Diagnostics (CopyQ conflict check, DB/WAL stats, Vacuum/Backup/Export/Import)
│   └── pf-testkit/                    # X11 test selection owner (INCR, WM_CLASS, _NET_WM_PID, password hints)
├── data/                              # .desktop, .metainfo.xml, scalable SVG icon
├── packaging/                         # deb/postrm (preserves user data), appimage/build-appimage.sh
└── docs/                              # FEASIBILITY.md (M0 report), WAYLAND.md (M10 compatibility)
```

---

## 3. Runtime Data Paths (XDG)

| Path | Purpose |
|---|---|
| `~/.config/pasteflow/config.toml` | User settings (shortcuts, limits, exclusions, theme, density) |
| `~/.local/share/pasteflow/pasteflow.db` | SQLite WAL database (`0600`) |
| `~/.local/share/pasteflow/blobs/` | Content-addressed originals for images & text > 256 KiB |
| `~/.local/share/pasteflow/backups/` | Rotating `VACUUM INTO` snapshots (latest 3; wiped on Clear History) |
| `~/.cache/pasteflow/thumbs/` | Regenerable ≤ 256 px PNG thumbnails |

---

## 4. Key Engineering Decisions & Gotchas Solved

1. **Default `GSK_RENDERER=cairo`**: Set before `gtk4::init` unless overridden; saves ~50 MB RSS over `ngl` on `llvmpipe` and ensures Muffin honours XID overlay coordinates.
2. **Draining `x11rb`'s userspace buffer**: Because synchronous X11 replies (`QueryPointer`, `GetSelectionOwner`, `QueryKeymap`) can pull unrelated `KeyPress`/`SelectionRequest` events from the kernel socket into `x11rb`'s internal buffer, `app.rs` schedules `idle_add_local_once(drain_buffered_x11_events)` after X11 handlers and clipboard ownership calls.
3. **Muffin focus & auto-hide race**: `OverlayWindow` presents with `present_with_time(hotkey_ts)` + `_NET_ACTIVE_WINDOW`, uses a 300 ms grace window before `is_active=false` auto-hides it, and waits 120 ms after hiding before `XTEST` injects `Ctrl+V` / `Ctrl+Shift+V`.
4. **Dark host theme contrast**: Explicit ink colors in `style.css` prevent `Mint-Y-Dark-Orange`'s `.navigation-sidebar` rules from rendering white-on-white labels in Light mode; `.pf-dark` provides a dedicated charcoal dark theme toggled from the toolbar, tray, or Settings.
5. **Privacy honesty**: Sensitive clips and ≤ 1 h timers live exclusively in RAM (`EphemeralStore` with `zeroize`) and never touch SQLite or disk. `x-kde-passwordManagerHint=secret` aborts before reading data. Default exclusions include `bitwarden-app` (Flatpak comm name), `Bitwarden`, `KeePassXC`, and `1Password`.
6. **Zero network crates**: Enforced via `cargo tree -e normal | grep -E 'reqwest|hyper|ureq'`.
7. **GTK4 `ListView` scroll stability on delete/refresh**: Removing the bottom row in a virtualized GTK4 `ListView` can cause `GtkSingleSelection` (`autoselect`) or `GtkListBase`'s focus tracker/anchor to snap scroll back to row `0`, and row buttons with default `focus_on_click=true` trigger focus-loss recovery when removed. Solved via minimal `ListStore` diffing (`sync_clip_model` with single-item move fast-paths), `sync_clip_list_view` / `sync_clip_multi_list_view` (disabling `autoselect` during mutation, re-anchoring via `ListView::scroll_to`, and re-applying `vadjustment` after GTK4's frame-clock layout pass), `focus_on_click(false)` + `can_focus(false)` on row action buttons, and a `reloading_spaces` guard on `reload_spaces_sidebar()`.
8. **Consistent recency ordering**: Pinned clips stay at the top, followed by all other clips newest-first (`last_used_at DESC, id DESC`). Re-copying/pasting an existing clip from PasteFlow updates `last_used_at` (`Store::touch_clip` / `EphemeralStore::touch`), and ephemeral clips are merged into the same order in both Main Window and Overlay (`merge_and_sort_clips`).

---

## 5. Recent Changes (Uncommitted on `fix/text-order-and-scroll-bar`)

- **Clip recency ordering**: Added `Store::touch_clip` and `EphemeralStore::touch`; `copy_clip_to_clipboard` bumps `last_used_at` and refreshes open views; ephemeral clips merged by recency in Main Window and Quick Picker overlay.
- **Scroll-position preservation**: Fixed bottom-delete jump-to-top in both Main Window and Quick Picker overlay; verified with live GTK4 `xvfb-run` regression tests (`gtk_listview_delete_at_bottom_does_not_jump_to_top` and `gtk_multiselection_bulk_delete_at_bottom_does_not_jump_to_top`).
- **Bulk selection & bulk actions (Main Window)**: Switched Main Window to `MultiSelection` (`Ctrl+Click`, `Shift+Click`, `Ctrl+A`, `Esc`) + toolbar **Select** toggle button showing card checkboxes + contextual bulk action bar (**Delete**, **Pin/Unpin**, **Move to Space**, **Add to Queue**, **Copy Combined**, **Select All**, **Clear**) backed by single-transaction `Store::delete_clips`.
- **Default auto-expire UI (Settings → Privacy)**: Added **"Default auto-expire for new clips"** preset dropdown (`Never`, `15s`–`7d`, plus `Custom…` with value + Seconds/Minutes/Hours/Days) wired to `Config::default_expiry_secs`, and merged ephemeral short-expiry clips into the Quick Picker overlay.

---

## 6. Common Developer Commands

```bash
export PATH="$HOME/.cargo/bin:$PATH"

# Unit tests (37 tests; safe while PasteFlow is running on :0)
cargo test --workspace --lib --bins

# Live GTK4 ListView scroll regression tests under Xvfb (run individually — GTK4 requires one thread per init)
GSK_RENDERER=cairo xvfb-run -a cargo test -p pf-app --bin pasteflow gtk_listview_delete_at_bottom_does_not_jump_to_top -- --ignored
GSK_RENDERER=cairo xvfb-run -a cargo test -p pf-app --bin pasteflow gtk_multiselection_bulk_delete_at_bottom_does_not_jump_to_top -- --ignored

# Full isolated X11 integration tests under Xvfb
Xvfb :99 -screen 0 1280x720x24 &
DISPLAY=:99 PASTEFLOW_XVFB_ACTIVE=1 cargo test -p pf-x11 --test m0_spikes -- --test-threads=1
DISPLAY=:99 PASTEFLOW_XVFB_ACTIVE=1 cargo test -p pf-x11 --test m1_engine -- --test-threads=1
DISPLAY=:99 PASTEFLOW_XVFB_ACTIVE=1 cargo test -p pf-x11 --test m3_hotkeys -- --test-threads=1

# Rebuild release & update installed user binary
cargo build --release -p pf-app --bin pasteflow
~/.local/bin/pasteflow --quit 2>/dev/null || true
install -m755 target/release/pasteflow ~/.local/bin/pasteflow
nohup ~/.local/bin/pasteflow --background </dev/null >/dev/null 2>&1 &

# Build .deb package
cargo deb -p pf-app
```

---

## 7. Commit History

- `0b093d7` — M0: workspace init & feasibility spikes (`docs/FEASIBILITY.md`)
- `b8615bb` — M1: headless core engine, SQLite/FTS5/blob store, CLI
- `9503c16` — M2: GTK4 app shell, `ksni` tray, autostart, Main Window
- `fbe2764` — M3: global shortcuts, Cinnamon keybinding provider, Floating Overlay
- `9f88614` — M4: smart content detectors & `GtkSourceView 5` detail panel
- `0945047` — M5: Paste Queue, Universal Paste mode, `XTEST` sequential pasting
- `ebc8555` — M6: Spaces CRUD, drag-and-drop to sidebar, Move-to-Space, clip titles
- `421ed73` — M7: ephemeral RAM `zeroize` store, expiry scheduler, backups, recovery, debounced PRIMARY
- `8e889f7` — M8: Settings window, theme/density, JSON export/import, diagnostics, desktop metadata
- `64caab1` — M9–M10: `.deb`/AppImage packaging, Wayland degraded mode, `README.md`, `docs/WAYLAND.md`
- `a09db04`..`55fd6df` — Live Mint fixes & visual polish (event drain, Click/Enter auto-paste, warm pastel card design system, dark-theme contrast, fixed sidebar width, 1-click Dark/Light toggle)

---

## 8. Potential Future Enhancements

- Native Wayland `ext-data-control-v1` / `wlr-data-control` backend via `wl-clipboard-rs` once Cinnamon's Muffin Wayland session exposes it.
- Optional SQLCipher encryption backed by Secret Service (`org.freedesktop.impl.portal.Secret`).
- Live 1-second countdown label ticking in clip rows while the Main Window is visible.
- `criterion` search latency benchmarks (`pf-store/benches/search.rs`) at 2k / 10k / 50k synthetic rows.
