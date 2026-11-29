/*
 * Copyright (c) 2026, the Ladybird Mobile contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// The C interface of libladybird-bridge: the phone browser's UI (a Rust app on kite's metro-ui toolkit) drives Ladybird
// through it. The bridge runs Ladybird's event loop and the connection to the Hub on a thread of its own. Calls from the
// UI are queued to that thread and return at once; what the Hub reports comes back as events, which the UI takes with
// lb_next_event() whenever the bridge calls its wake function (from the bridge thread).
//
// Coordinates and sizes are in device pixels.

#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum lb_event_kind {
    LB_EVENT_NONE = 0,
    // A view exists (the answer to lb_create_view). view.
    LB_EVENT_VIEW_CREATED = 1,
    // A frame to show: a shared-memory BGRA image (WL_SHM_FORMAT_ARGB8888). fd is a new descriptor the UI owns (close it
    // when done); width/height are the part of the image the frame covers, stride and buffer_height describe the whole
    // image. The image may be shown again in later frames under the same page_id/bitmap_id. Once the UI shows a newer
    // frame and no longer reads this one, it hands it back with lb_release_frame().
    LB_EVENT_FRAME = 2,
    // The images of page_id are gone: the UI drops whatever it made of them (it releases nothing for them).
    LB_EVENT_IMAGES_RETIRED = 3,
    LB_EVENT_TITLE = 4,   // text
    LB_EVENT_URL = 5,     // text
    LB_EVENT_LOADING = 6, // a = is loading
    LB_EVENT_HISTORY = 7, // a = can go back, b = can go forward
    // A text field has focus (a = 1) or lost it (a = 0); x/y/w/h is the caret, when known (w > 0).
    LB_EVENT_TEXT_INPUT = 8,
    LB_EVENT_ALERT = 9,   // text; the bridge has already answered it
    LB_EVENT_CRASHED = 10,
    LB_EVENT_PAGE_BACKGROUND = 11, // a = 0xAARRGGBB
    LB_EVENT_QUIT = 12,
    // Open this URL (text): from another launch of the browser, or a link that wants a new tab or window. The phone
    // browser has one page, so it opens there.
    LB_EVENT_OPEN_URL = 13,
    // The browser's settings (text: the Hub's settings JSON), at start and after every change.
    LB_EVENT_SETTINGS = 14,
    // A page was visited (for history): text = "url\ntitle" (the title may be empty, and change later: VISIT_TITLE).
    LB_EVENT_VISITED = 15,
    LB_EVENT_VISIT_TITLE = 16, // text = "url\ntitle"
    // A download began or changed: page_id = its id, bitmap_id = status (0 in progress, 1 paused, 2 done,
    // 3 canceled, 4 failed), a = bytes so far, b = total bytes (-1 unknown), text = "url\ndestination\nerror".
    LB_EVENT_DOWNLOAD = 17,
    LB_EVENT_DOWNLOAD_REMOVED = 18, // page_id = its id
    // The page wants another mouse cursor over it: a = enum lb_cursor.
    LB_EVENT_CURSOR = 19,
};

enum lb_cursor {
    LB_CURSOR_DEFAULT = 0,
    LB_CURSOR_POINTER = 1, // a hand, over links
    LB_CURSOR_TEXT = 2,
    LB_CURSOR_CROSSHAIR = 3,
    LB_CURSOR_MOVE = 4,
    LB_CURSOR_WAIT = 5,
    LB_CURSOR_PROGRESS = 6,
    LB_CURSOR_NOT_ALLOWED = 7,
    LB_CURSOR_EW_RESIZE = 8,
    LB_CURSOR_NS_RESIZE = 9,
    LB_CURSOR_NWSE_RESIZE = 10,
    LB_CURSOR_NESW_RESIZE = 11,
    LB_CURSOR_GRAB = 12,
    LB_CURSOR_GRABBING = 13,
    LB_CURSOR_HELP = 14,
    LB_CURSOR_HIDDEN = 15,
    LB_CURSOR_ZOOM_IN = 16,
    LB_CURSOR_ZOOM_OUT = 17,
};

typedef struct lb_event {
    int kind;
    uint64_t view;
    // LB_EVENT_FRAME / LB_EVENT_IMAGES_RETIRED. A frame is either shared memory (fd, stride, buffer_height) or, with
    // dmabuf = 1, a GPU image the Wayland compositor imports with linux-dmabuf (the plane_* arrays, drm_format, modifier,
    // buffer_width/buffer_height); every fd is the UI's to close.
    int fd;
    uint64_t page_id;
    int32_t bitmap_id;
    int32_t width, height, stride, buffer_height;
    int32_t dmabuf;
    int32_t buffer_width;
    uint32_t drm_format;
    uint64_t modifier;
    int32_t plane_count;
    int32_t plane_fd[4];
    uint32_t plane_offset[4];
    uint32_t plane_stride[4];
    // LB_EVENT_TITLE / URL / ALERT: UTF-8, owned by the UI (free it with lb_free)
    char* text;
    int64_t a, b;
    int32_t x, y, w, h;
} lb_event;

typedef void (*lb_wake_fn)(void* user);

// The DRM format modifiers the Wayland compositor imports for ARGB8888 dma-bufs. Call before lb_start(): with them, pages
// are painted on the GPU and their frames shown as they are; without, they are copied into shared memory.
void lb_set_presentation_modifiers(uint64_t const* modifiers, int count);

// Starts the bridge thread: it starts the Hub (from argv[0]'s prefix) and connects. Returns 0 once connected; 1 when
// a browser was already running and the Hub handed it the URLs in argv (this launch is done then); -1 on failure.
int lb_start(int argc, char const* const* argv, lb_wake_fn wake, void* user);
// Takes the next event; returns 0 when there are none.
int lb_next_event(lb_event* out);
void lb_free(char* text);

void lb_create_view(int width, int height, double device_pixel_ratio);
void lb_set_viewport(uint64_t view, int width, int height, double device_pixel_ratio);
void lb_set_visible(uint64_t view, int visible);
void lb_load(uint64_t view, char const* user_input);
void lb_history(uint64_t view, int delta);
void lb_reload(uint64_t view);
void lb_stop(uint64_t view);

enum lb_pointer_kind {
    LB_POINTER_DOWN = 0,
    LB_POINTER_UP = 1,
    LB_POINTER_MOVE = 2,
    LB_POINTER_CANCEL = 3,
};
// A touch point (finger). id tells fingers apart.
void lb_touch(uint64_t view, int kind, int x, int y, int id);
enum lb_scroll_phase {
    LB_SCROLL_NONE = 0,
    LB_SCROLL_ONGOING = 1,
    LB_SCROLL_MOMENTUM = 2,
    LB_SCROLL_ENDED = 3,
};
// Scroll by (dx, dy) device pixels, as a touchpad would (precise deltas; positive dy scrolls down).
void lb_scroll(uint64_t view, int x, int y, double dx, double dy, int phase);
void lb_pinch(uint64_t view, int x, int y, double scale_delta, int continues);
// Text from the on-screen keyboard, inserted at the caret.
void lb_commit_text(uint64_t view, char const* utf8);
enum lb_key {
    LB_KEY_BACKSPACE = 1,
    LB_KEY_ENTER = 2,
    LB_KEY_TAB = 3,
    LB_KEY_ESCAPE = 4,
    LB_KEY_LEFT = 5,
    LB_KEY_RIGHT = 6,
    LB_KEY_UP = 7,
    LB_KEY_DOWN = 8,
};
void lb_key(uint64_t view, int key);

// A mouse (a docked desktop), as opposed to lb_touch's fingers.
enum lb_modifier {
    LB_MOD_SHIFT = 1,
    LB_MOD_CTRL = 2,
    LB_MOD_ALT = 4,
    LB_MOD_SUPER = 8,
};
enum lb_mouse_button {
    LB_BUTTON_LEFT = 1,
    LB_BUTTON_RIGHT = 2,
    LB_BUTTON_MIDDLE = 4,
    LB_BUTTON_BACK = 8,
    LB_BUTTON_FORWARD = 16,
};
// kind: LB_POINTER_DOWN / UP (button = the one that changed) / MOVE / CANCEL (the mouse left the page). buttons = the
// buttons held after the event; click_count counts quick clicks at one place (2 = double click).
void lb_mouse(uint64_t view, int kind, int x, int y, int button, int buttons, int modifiers, int click_count);
// A mouse wheel turned by (dx, dy) device pixels; discrete = notches of a wheel (else a touchpad's precise deltas).
void lb_wheel(uint64_t view, int x, int y, double dx, double dy, int discrete, int modifiers);
// A key of a hardware keyboard went down (down = 1, repeat = 1 for auto-repeat) or up. evdev_code = the Linux key code
// (KEY_*), code_point = the character it types (0 for none), modifiers = enum lb_modifier.
void lb_keyboard(uint64_t view, int down, int evdev_code, uint32_t code_point, int modifiers, int repeat);

// The user agent pages see from the next load on: one of Ladybird's presets by name ("Chrome Android Mobile",
// "Chrome Linux Desktop", ...), or Ladybird's own for NULL or an unknown name.
void lb_set_user_agent(char const* preset);

void lb_release_frame(uint64_t page_id, int32_t bitmap_id);
// Change settings: a JSON object of the members to change, nested as in the settings JSON (null removes a member).
void lb_update_settings(char const* changes_json);
// Delete browsing data, since the start of time.
void lb_clear_browsing_data(int history, int site_data, int cached_files, int download_history);
// Download the enabled content blocker lists that were never downloaded (after turning the blocker or lists on).
void lb_download_content_blocker_lists(void);
enum lb_download_action {
    LB_DOWNLOAD_CANCEL = 0,
    LB_DOWNLOAD_PAUSE = 1,
    LB_DOWNLOAD_RESUME = 2,
};
void lb_download(uint64_t id, int action);
// Forget finished, canceled and failed downloads.
void lb_prune_downloads(void);
void lb_quit(void);

#ifdef __cplusplus
}
#endif
