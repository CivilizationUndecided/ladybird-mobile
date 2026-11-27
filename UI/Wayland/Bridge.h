/*
 * Copyright (c) 2026, the Ladybird Mobile contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/StringView.h>
#include <AK/Types.h>
#include <UI/Wayland/LadybirdBridge.h>

namespace Ladybird::Bridge {

// Queues an event for the UI and wakes it. Called on the bridge thread.
void post(lb_event);
// An event with a copy of the text (UTF-8), for the UI to free with lb_free().
void post_text(int kind, u64 view, StringView text);
// The Hub's settings JSON changed: remember what the UI process needs of it (the search engine) and tell the UI.
void settings_changed(StringView settings_json);
// Whether frames go to the UI as GPU images (the UI said what the Wayland compositor imports).
bool presents_dmabufs();

}
