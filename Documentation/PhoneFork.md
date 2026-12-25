# Ladybird for phones

This is a fork of [Ladybird](https://github.com/LadybirdBrowser/ladybird) that makes its Qt interface work on a phone
with a touch screen. It is made for, and tested on, a Motorola ThinkPhone running Arch Linux ARM and Plasma Mobile. It is
not an official Ladybird build: please report problems with it here, not upstream.

The changes below are a few commits on top of Ladybird's `master` branch, as of commit `63e34429c0` (December 25, 2026). The branch `metro-archive` keeps
the earlier version, with an interface of its own.

## What it adds

- **Touch** (`UI/Qt/TouchGestures.cpp`): tap to click, drag and flick to scroll, two fingers to zoom and move the page,
  and a drag from the left or right edge to go back or forward. A touch that stops a flick does not click.
  A flicked page glides as on an iPhone, faster after another flick, and stretches and springs back at its edges.
- **Holding a finger**: on text, selects the word, and more of them as the finger moves, then offers to copy, cut, paste
  and select all. On a link, an image or a video, opens its menu.
  A finger that lands while the page moves, or right after, only stops it, however long it rests there.
- **Pages that handle touch themselves**, such as maps, keep their drags, through `preventDefault()` or `touch-action`.
- **The scrollbar** can be grabbed with a finger while it is shown.
- **The on-screen keyboard** opens when a field is tapped. Ladybird asks for it by itself by now; the fork makes that
  work on Wayland for every field, also when a page moves the focus by itself, closes it when a page's field loses the
  focus or its page goes away, and keeps it closed when a finger dragged something.
- **Phone layout**: pages are laid out by their `<meta name=viewport>`, and those without one at 980 pixels, scaled to
  fit. Sites are told that the pointer is coarse and cannot hover, and get a User-Agent of a mobile browser.
- **Zooming** holds the raster of the page while the fingers move, so it stays smooth on a screen with many pixels.
- **Video decodes in hardware** through V4L2 (`Libraries/LibMediaCodecs/Rust/src/v4l2`), which is what phone SoCs have in
  place of VA-API and Vulkan Video: 8-bit H.264, HEVC and VP9, shown without a copy. Other video, such as AV1 and 10-bit,
  decodes in software. `--disable-features=v4l2_video` turns it off. Video calls encode in software, as VP8.
- **Pages load faster**: while a page loads, the browser asks Linux for fast cores at high clocks
  (`Libraries/LibWebView/LoadBoost.cpp`), for 6 seconds at most. This needs a kernel with `CONFIG_UCLAMP_TASK`.
  `LADYBIRD_LOAD_BOOST=0` in the environment turns it off.
- **A phone's layout** (`UI/Qt/PhoneBar.cpp`): the address field is at the bottom, above a row of buttons to go back, open a bookmark,
  open a tab, list the tabs and open the menu. Holding a button offers more. Sliding along the address field goes to the
  next tab, and holding it offers to copy the address or go to a copied one. Holding a word while editing selects it, and
  offers to cut, copy and paste. The row reaches down to the edge of the screen, under the line that the phone's shell draws there
  (`PhoneBar::fit_to_window`), when the shell gives the window that much room.
- **The pages for history, bookmarks and extensions** have a layout for narrow screens.
- **Pulling a page down** from its top loads it again (`UI/Qt/PullToRefresh.cpp`). The compositor says when a finger pulls
  with nothing further up to scroll to, so a list within the page that can still scroll does not count.
- **Popovers fit the screen**: those of extensions, the downloads, the list of tabs, the find bar and the prompts.
- **kite's accent color** (`accent` in `~/.config/kite/settings.conf`) is that of the interface and of the logomark on the
  Ladybird button, unless a theme is chosen in Ladybird's settings (`UI/Qt/SystemAppearance.cpp`). It changes at once.
- **The interface**: taller menu rows, lists that scroll by touch, no feedback button in the toolbar (the
  settings can show it), and no window buttons in a maximized window.

On a monitor plugged into the phone, Ladybird is the desktop browser instead: the phone layout, the mobile User-Agent, the
coarse pointer, the fading and thicker scrollbars and the changes to the interface all go away, and come back when the
windows return to the phone (`UI/Qt/PhoneMode.h`). There it is also light or dark as the desktop is, by
`desktop_theme` in `~/.config/kite/settings.conf`, unless a theme is chosen in Ladybird's settings. Pages that are already open keep the version the site sent until they
are reloaded. `LADYBIRD_MOBILE=0` in the environment says that the browser starts on a monitor, so that its first page is
the desktop version too. `LADYBIRD_FRAME_TIMING=1` logs each frame the compositor finishes.

## An app made of sites

With `LADYBIRD_SITE_APP` in the environment, the browser is an app made of the sites that the file it names lists
(`UI/Qt/SiteApp.h` describes it). On the phone's screen, a row of these sites takes the place of the address field and the
buttons, and each has a tab of its own. The address shows for pages of other hosts. kite's Social Hub uses it, with a
profile of its own (`--profile-path`).

## Calls in a page without a window

The phone's Phone app makes Google Voice calls through a page that `--headless=manual` shows to nobody. With
`LADYBIRD_HEADLESS_AUDIO=1` in the environment, such a page has the real microphone and speaker instead of pretend ones
(`Libraries/LibWebView/HelperProcess.cpp`), and `PULSE_SINK` and `PULSE_SOURCE` say which devices
(`Libraries/LibWebView/Process.cpp` passes them on). A test run does not set it, so it stays silent.

## Building

`Meta/CMake/phone/toolchain.cmake` cross-compiles for aarch64 Linux. It needs `PHONE_TOOLS`, a folder with the compiler
wrappers `aarch64-linux-gnu-clang` and `aarch64-linux-gnu-clang++`, and `PHONE_SYSROOT`, the phone's root file system
with Qt's headers and libraries. This computer's Qt must be the same version as the phone's.

```sh
cmake -S . -B Build/phone -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DLADYBIRD_VCPKG_TYPE=phone \
    -DVCPKG_CHAINLOAD_TOOLCHAIN_FILE="$PWD/Meta/CMake/phone/toolchain.cmake" \
    -DVCPKG_TARGET_TRIPLET=arm64-linux-phone -DVCPKG_HOST_TRIPLET=x64-linux-dynamic \
    -DRUST_TARGET_TRIPLE=aarch64-unknown-linux-gnu \
    -DQT_HOST_PATH=/usr -DQT_HOST_PATH_CMAKE_DIR=/usr/lib/cmake
cmake --build Build/phone
```

## Following upstream

Make a new branch from the fork's, and rebase it onto a newer commit of `master` or onto a release tag:

```sh
git fetch upstream
git rebase --onto upstream/master <old base> <new branch>
```

These parts are easy to lose without an error:

- `ViewImplementation::send_input_event()` in `Libraries/LibWebView` must send touches through the compositor, as it does
  the events of the mouse. Dragging the scrollbar and stopping a flick depend on it.
- `Hub::UIInfo::is_on_phone` tells the Hub, and the `phone` debug request every page, that the windows moved to a monitor.
- `LADYBIRD_MOBILE` is set in `UI/Qt/main.cpp` before any other process starts. `Libraries/LibWebView/Process.cpp` passes
  the variables that begin with `LADYBIRD_` on to the helper processes, and renderers are copies of a zygote that gets
  them too.
- The V4L2 decoder is a platform feature, `v4l2_video`, whose number `Libraries/LibMediaCodecs` repeats. Its device file has
  to be in the list that `Services/VideoDecoderServer/SandboxLinux.cpp` gives to Landlock, or it fails to open and video
  falls back to software without an error.
- `on_pull_past_top` goes from the compositor through the Hub to the window. A new callback of a view needs a message in
  `Services/Hub/HubClient.ipc` and a line in `Services/Hub/View.cpp`, or the window never hears of it.
- Touches, unlike the mouse, reach `on_finish_handling_mouse_event` only because of the fork, which is how the page says
  that it keeps a drag for itself.
