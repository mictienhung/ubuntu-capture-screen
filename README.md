# Capture Screen

Take a screenshot on Ubuntu 24.04 (GNOME, Wayland), then draw and write on it, in the spirit of Shutter. Written in Rust with GTK4.

## Build and install

```bash
sudo apt install build-essential pkg-config libgtk-4-dev gnome-screenshot
./install.sh
```

`install.sh` builds the app and installs it into `~/.local`, without `sudo`. Run it again to update.

Then press Super and type "Capture" to open the app. Right-click its dash icon to pin it (Pin to Dash) or to capture an area, a window or the full screen.

To uninstall, first remove the capture shortcut if you set one (☰ → **Capture shortcut…** → **Remove**), then delete three files:

- `~/.local/bin/capture-screen`
- `~/.local/share/applications/capture-screen.desktop`
- `~/.local/share/icons/hicolor/scalable/apps/capture-screen.svg`

## Saving

- Every screenshot is saved right away to `Pictures/Capture Screen`. Change the folder in ☰ → **Choose save folder…**
- Edits are saved over the same file when you press **Save** in the edit window. To keep the original too, use **Save as…** there.
- Images that you open yourself are never overwritten. The app asks where to save your edits.

## A key for capturing

☰ → **Capture shortcut…** gives the area capture a key that works in every app, for example Super+Shift+S. The dialog says when the keys are already used for something else, and removes the shortcut again.

For the other ways to capture, add a command in Settings → Keyboard → View and Customize Shortcuts → Custom Shortcuts (replace `USER` with your user name):

| Command | What it does |
|---|---|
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

## Editing

The main window only shows images. Press **Edit**, press E or double-click the image to draw on it in a window of its own. **Save** writes the file, closes that window and shows the result in the main window. Closing it with unsaved edits asks what to do with them.

One image is edited at a time. You can still take screenshots meanwhile: both windows get out of the way, and the edit window comes back with everything you have drawn.

After saving, the drawings are part of the image and can no longer be undone.

- What you just drew stays selected: drag a handle to resize it, drag the shape to move it, or change its color, width and fill in the tool bar. Press Esc or start the next shape elsewhere to leave it. Pen and highlighter strokes do not stay selected, so that you can keep drawing.
- The tool bar only shows what fits the tool or the selected object.
- To crop, drag a frame over the part to keep. It can be adjusted like the one for capturing an area, until Enter, a double-click inside it or the **Crop** button crops the image. Esc drops the frame. Saving or copying crops to an open frame first.

## History and copying

- The strip below the image shows the screenshots in the save folder, newest first. Click one to open it, or browse with ← and →.
- New screenshots are copied automatically, ready to paste. Turn this off in ☰ → **Copy new screenshots automatically**.
- Right-click the image to copy, edit or save it as another file.
- The copy button on a thumbnail, or a right click on it, copies that image without opening it.
- The strip only lists files named by the app (`Screenshot_year-month-day_hour-minute-second`), because edits to images opened from it are saved over them.

## Keys

In both windows:

| Key | What it does |
|---|---|
| Ctrl+C | Copy the image |
| Ctrl+Shift+S | Save as another file |
| Ctrl+scroll, +, -, 0, 1 | Zoom in, zoom out, fit to window, 100% |

In the main window:

| Key | What it does |
|---|---|
| ←, → | Newer, older screenshot |
| E | Edit the image |
| Ctrl+O | Open an image |

In the edit window:

| Key | What it does |
|---|---|
| V | Select, move, resize (double-click text to edit it) |
| R, E, L, A | Rectangle, ellipse, line, arrow (hold Shift for even shapes) |
| P, H | Freehand pen, highlighter |
| T, N | Text, numbered step |
| B, C | Pixelate, crop |
| Delete | Delete the selected object |
| Enter | Crop to the frame |
| Esc | Drop the crop frame, then the selection, then switch to V |
| Ctrl+Z, Ctrl+Shift+Z | Undo, redo |
| Ctrl+S | Save over the file and close the window |

## Notes

- The app captures with `gnome-screenshot`. Without it, the app uses GNOME's portal: GNOME asks for permission the first time, and the capture continues once you allow it. If you denied it by accident, turn it back on in Settings → Apps → Capture Screen.
- When capturing a window or through the portal, GNOME saves its own copy in Pictures. The app deletes that duplicate. To keep it, turn on ☰ → **Keep GNOME's own copy in Pictures**.
- To hide passwords or other sensitive content, use a rectangle with **Fill**. Pixelated content can sometimes be reconstructed.

## Tests

```bash
cargo test
```
