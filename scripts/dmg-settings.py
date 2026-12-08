# Layout of the macOS disk image, read by dmgbuild (see bundle-macos.sh).
# The background picture is drawn for exactly these positions: the app on the
# left, the Applications folder on the right, a label plate under each.
import os.path

app = defines["app"]  # noqa: F821 (dmgbuild provides `defines`)
name = os.path.basename(app)

format = "UDZO"
filesystem = "HFS+"
files = [app]
symlinks = {"Applications": "/Applications"}

background = "assets/macos/dmg-background.png"  # the @2x file next to it is picked up too
window_rect = ((200, 140), (660, 428))
default_view = "icon-view"
show_icon_preview = False
include_icon_view_settings = True
include_list_view_settings = False
arrange_by = None
grid_spacing = 100
label_pos = "bottom"
text_size = 13
icon_size = 128
icon_locations = {name: (217, 190), "Applications": (507, 190)}
