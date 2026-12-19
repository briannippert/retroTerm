"""Compare rendered RGB values, tolerating small differences between Mesa versions."""
import sys
from PIL import Image, ImageChops, ImageStat

reference, current = (Image.open(path).convert("RGB") for path in sys.argv[1:])
if reference.size != current.size:
    sys.exit(f"unexpected dimensions {current.size}, expected {reference.size}")
difference = ImageChops.difference(reference, current)
error = max(ImageStat.Stat(difference).rms)
print(f"{sys.argv[1]}: maximum channel RMS error {error:.3f}")
if error > 4:
    sys.exit("Render changed. Inspect the output before updating references.")
