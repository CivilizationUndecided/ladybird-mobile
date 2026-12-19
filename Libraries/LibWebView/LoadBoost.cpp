/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/ByteString.h>
#include <AK/StringView.h>
#include <LibWebView/Application.h>
#include <LibWebView/LoadBoost.h>
#include <LibWebView/ProcessManager.h>

#if defined(AK_OS_LINUX)
#    include <dirent.h>
#    include <stdlib.h>
#    include <string.h>
#    include <sys/syscall.h>
#    include <unistd.h>
#endif

namespace WebView {

// A page that never finishes loading must not keep the cores fast.
static constexpr auto longest_boost = AK::Duration::from_seconds(6);
// The page is often laid out and painted once more right after it loaded.
static constexpr auto boost_after_load = AK::Duration::from_milliseconds(300);
static constexpr auto sweep_delay = AK::Duration::from_seconds(1);

static constexpr u32 highest_utilization = 1024;
// Gives a thread its default back.
static constexpr u32 default_utilization = NumericLimits<u32>::max();

#if defined(AK_OS_LINUX)
static bool set_minimum_utilization(pid_t thread, u32 utilization)
{
    // NB: The C library may not have this structure, or have it without the last two members.
    struct {
        u32 size;
        u32 policy;
        u64 flags;
        i32 nice;
        u32 priority;
        u64 runtime;
        u64 deadline;
        u64 period;
        u32 minimum_utilization;
        u32 maximum_utilization;
    } attributes {};
    static_assert(sizeof(attributes) == 56);
    constexpr u64 keep_policy = 0x08;
    constexpr u64 keep_parameters = 0x10;
    constexpr u64 clamp_minimum_utilization = 0x20;
    attributes.size = sizeof(attributes);
    attributes.flags = keep_policy | keep_parameters | clamp_minimum_utilization;
    attributes.minimum_utilization = utilization;
    return syscall(SYS_sched_setattr, thread, &attributes, 0) == 0;
}

static void set_minimum_utilization_of_process(pid_t pid, u32 utilization)
{
    // A thread that starts while its process is boosted is boosted too, so this has to name each of them.
    auto* directory = opendir(ByteString::formatted("/proc/{}/task", pid).characters());
    if (!directory)
        return;
    while (auto const* entry = readdir(directory)) {
        if (auto thread = StringView { entry->d_name, strlen(entry->d_name) }.to_number<pid_t>(); thread.has_value())
            (void)set_minimum_utilization(*thread, utilization);
    }
    closedir(directory);
}
#endif

static void set_minimum_utilization_of_browser([[maybe_unused]] u32 utilization)
{
#if defined(AK_OS_LINUX)
    set_minimum_utilization_of_process(getpid(), utilization);
    Application::process_manager().for_each_process([&](Process& process) {
        if (process.pid() != getpid())
            set_minimum_utilization_of_process(process.pid(), utilization);
    });
#endif
}

LoadBoost& LoadBoost::the()
{
    // NB: Never destroyed, as its timers must not outlive the event loop they would unregister from.
    static auto* s_the = new LoadBoost;
    return *s_the;
}

LoadBoost::LoadBoost()
{
#if defined(AK_OS_LINUX)
    auto const* setting = getenv("LADYBIRD_LOAD_BOOST");
    if (setting && StringView { setting, strlen(setting) } == "0"sv)
        return;
    // Fails on a kernel without utilization clamping.
    m_is_supported = set_minimum_utilization(0, default_utilization);
#endif
    if (!m_is_supported)
        return;
    m_end_timer = Core::Timer::create_single_shot(longest_boost, [this] { end(); });
    // Catches what started from a boosted thread while end() went over the others.
    m_sweep_timer = Core::Timer::create_single_shot(sweep_delay, [this] {
        if (!m_is_boosted)
            set_minimum_utilization_of_browser(default_utilization);
    });
}

void LoadBoost::view_did_change_loading_state(u64 view_id, bool is_loading)
{
    if (!m_is_supported)
        return;
    if (is_loading) {
        m_loading_views.set(view_id);
        begin();
        return;
    }
    if (m_loading_views.remove(view_id) && m_loading_views.is_empty() && m_is_boosted)
        m_end_timer->restart(boost_after_load);
}

// A page from another site loads in a new process, which starts when the load is already under way.
void LoadBoost::process_was_added([[maybe_unused]] pid_t pid)
{
#if defined(AK_OS_LINUX)
    if (m_is_boosted)
        set_minimum_utilization_of_process(pid, highest_utilization);
#endif
}

void LoadBoost::begin()
{
    m_end_timer->restart(longest_boost);
    if (m_is_boosted)
        return;
    m_is_boosted = true;
    set_minimum_utilization_of_browser(highest_utilization);
}

void LoadBoost::end()
{
    m_end_timer->stop();
    if (!m_is_boosted)
        return;
    m_is_boosted = false;
    set_minimum_utilization_of_browser(default_utilization);
    m_sweep_timer->restart(sweep_delay);
}

}
