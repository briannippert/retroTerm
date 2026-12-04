#!/usr/bin/env python3
# Render packaging/retroterm.svg to PNGs with librsvg.
# Usage: render-icons.py SVG OUTDIR SIZE...
import sys, gi
gi.require_version("Rsvg", "2.0")
from gi.repository import Rsvg
import cairo
src, outdir = sys.argv[1], sys.argv[2]
handle = Rsvg.Handle.new_from_file(src)
for size in map(int, sys.argv[3:]):
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    ctx = cairo.Context(surf)
    vp = Rsvg.Rectangle(); vp.x = 0; vp.y = 0; vp.width = size; vp.height = size
    handle.render_document(ctx, vp)
    surf.write_to_png(f"{outdir}/retroterm-{size}.png")
