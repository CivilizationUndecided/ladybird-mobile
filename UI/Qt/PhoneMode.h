/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

class QWidget;

namespace Ladybird {

// Whether the browser's windows are on a phone's own screen, rather than on a monitor plugged into the phone, where they
// work as on any computer. LADYBIRD_MOBILE says it until the first window is on a screen.
bool is_on_phone();

// Looks at where the window is, now that its size or state changed, and has the whole browser follow.
void follow_screen_of_window(QWidget&);

// Whether a window of this size, in logical pixels, is on a phone's own screen. There, windows fill the screen.
constexpr bool window_is_on_phone(bool is_maximized, int width, int height)
{
    // A phone on its side is as wide as a small monitor, but much less high.
    constexpr int largest_height_of_phone_on_its_side = 480;
    return is_maximized && (height > width || height < largest_height_of_phone_on_its_side);
}

static_assert(window_is_on_phone(true, 360, 750));
static_assert(window_is_on_phone(true, 360, 410)); // With the on-screen keyboard.
static_assert(window_is_on_phone(true, 800, 310));
static_assert(!window_is_on_phone(true, 1920, 1040));
static_assert(!window_is_on_phone(true, 960, 500)); // A monitor of 1920x1080 at a scale of 2.
static_assert(!window_is_on_phone(false, 500, 900));

}
