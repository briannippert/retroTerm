# Visual regression checks

Run on a Linux graphical desktop with a working GPU, X11 session, a fixed
window manager, and the same installed fonts. Capture a reference from the
base revision and a candidate from the change under review:

```sh
tools/visual/capture.sh /tmp/retroterm-reference 1
tools/visual/capture.sh /tmp/retroterm-reference 2
# Switch to the revision under review, then:
tools/visual/capture.sh /tmp/retroterm-candidate 1
tools/visual/capture.sh /tmp/retroterm-candidate 2
```

The fixtures cover green, amber, and color phosphors at normal and HiDPI
scales. The capture uses the same static terminal output and configuration,
disables animation and warm-up, and keeps the shell alive until capture.
`WINIT_X11_SCALE_FACTOR` is an X11 override; on other platforms set the display
scale in system settings and record it separately. Record OS, GPU, driver,
backend, scale, font and revision with reference images. Keep references
outside the working tree or attach them to the review; regenerate them only
after reviewing intentional design changes.

Compare matching PNGs with ImageMagick (version 7 uses `magick compare`):

```sh
compare -metric RMSE /tmp/retroterm-reference/green-1.png \
  /tmp/retroterm-candidate/green-1.png /tmp/retroterm-diff.png
```

Repeat for every image. Compare reports normalized RMSE in parentheses and
returns a nonzero status when pixels differ. On the same GPU and driver, use
0.01 normalized RMSE as an initial review threshold; cross-GPU results can
vary more due to rasterization, shader precision, and color management. This
is a review aid, not a universal pass criterion: inspect every diff, including
small localized changes in text, clipping, geometry, and colors. Different
image dimensions must be investigated before comparing. These checks are
optional when a graphical session or GPU is unavailable.
