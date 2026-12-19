/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/HashTable.h>
#include <AK/RefPtr.h>
#include <AK/Types.h>
#include <LibCore/Timer.h>
#include <sys/types.h>

namespace WebView {

// Asks the Linux scheduler to run the browser's processes on fast cores at high clocks while a page loads, through
// utilization clamping. Without it, a phone raises its clocks only once a load has kept a core busy for a while, when
// much of the load is over.
class LoadBoost {
public:
    AK_ALLOC_WITH_KMALLOC;

    static LoadBoost& the();

    void view_did_change_loading_state(u64 view_id, bool is_loading);
    void process_was_added(pid_t);

private:
    LoadBoost();

    void begin();
    void end();

    HashTable<u64> m_loading_views;
    RefPtr<Core::Timer> m_end_timer;
    RefPtr<Core::Timer> m_sweep_timer;
    bool m_is_supported { false };
    bool m_is_boosted { false };
};

}
