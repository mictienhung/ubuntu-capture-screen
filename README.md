# Capture Screen

Take a screenshot on Ubuntu 24.04 (GNOME, Wayland), then draw and write on it, in the spirit of Shutter. Written in Rust with GTK4.

## Build and install

```bash
sudo apt install build-essential pkg-config libgtk-4-dev gnome-screenshot
./install.sh
```

`install.sh` builds the app and installs it into `~/.local`, without `sudo`. Run it again to update.

Then press Super and type "Capture" to open the app. Right-click its dash icon to pin it (Pin to Dash) or to capture an area, a window or the full screen.

To uninstall, delete three files:

- `~/.local/bin/capture-screen`
- `~/.local/share/applications/capture-screen.desktop`
- `~/.local/share/icons/hicolor/scalable/apps/capture-screen.svg`

## Saving

- Every screenshot is saved right away to `Pictures/Capture Screen`. Change the folder in ☰ → **Choose save folder…**
- Edits are saved over the same file when you press **Save**, take the next screenshot, open another image or close the app. To keep the original too, use **Save as…**
- Images that you open yourself are never overwritten automatically. The app asks where to save them.

## Keyboard shortcuts for capturing

In Settings → Keyboard → View and Customize Shortcuts → Custom Shortcuts, add a command (replace `USER` with your user name):

| Command | What it does |
|---|---|
| `/home/USER/.local/bin/capture-screen --select` | Drag to select an area |
| `/home/USER/.local/bin/capture-screen --window` | Pick a window with GNOME's own selector |
| `/home/USER/.local/bin/capture-screen --full` | Capture the full screen right away |
| `/home/USER/.local/bin/capture-screen --full --delay 3` | Capture after 3 seconds |

To use the Print key, first disable it in the Screenshots section.

## Capturing an area

Drag to draw a frame. It stays on the screen for adjusting until you confirm:

- Drag an edge or corner to resize, drag inside to move, drag outside to draw a new frame.
- Press Enter, double-click inside the frame or use the **Capture** button to capture.
- Press Esc, right-click or use the **Cancel** button to cancel.

As a backdrop for the frame, the app takes a temporary picture of the screen and deletes it right away. Only the selected area is saved.

For a faster way, turn on ☰ → **Capture area on mouse release**: the area is captured as soon as you let go, without adjusting.

## History and copying

- The strip below the image shows the screenshots in the save folder, newest first. Click one to open it, or browse with ← and →.
- Switching to another image saves your edits over the current one. While the app is open, the 8 most recently viewed images can still be undone. After closing it, the drawings are part of the image.
- New screenshots are copied automatically, ready to paste. Turn this off in ☰ → **Copy new screenshots automatically**.
- The copy button on a thumbnail copies that image without opening it.
- The strip only lists files named by the app (`Screenshot_year-month-day_hour-minute-second`), because edits to images opened from it are saved over them.

## Keys in the editor

| Key | What it does |
|---|---|
| V | Select, move, resize (double-click text to edit it) |
| R, E, L, A | Rectangle, ellipse, line, arrow (hold Shift for even shapes) |
| P, H | Freehand pen, highlighter |
| T, N | Text, numbered step |
| B, C | Pixelate, crop |
| ←, → | Newer, older screenshot |
| Delete | Delete the selected object |
| Ctrl+Z, Ctrl+Shift+Z | Undo, redo |
| Ctrl+S, Ctrl+Shift+S | Save over the file, save as another file |
| Ctrl+C, Ctrl+O | Copy, open an image |
| Ctrl+scroll, +, -, 0, 1 | Zoom in, zoom out, fit to window, 100% |

## Notes

- The app captures with `gnome-screenshot`. Without it, the app uses GNOME's portal: GNOME asks for permission the first time, and the capture continues once you allow it. If you denied it by accident, turn it back on in Settings → Apps → Capture Screen.
- When capturing a window or through the portal, GNOME saves its own copy in Pictures. The app deletes that duplicate. To keep it, turn on ☰ → **Keep GNOME's own copy in Pictures**.
- To hide passwords or other sensitive content, use a rectangle with **Fill**. Pixelated content can sometimes be reconstructed.

## Tests

```bash
cargo test
```
