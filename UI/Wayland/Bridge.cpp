/*
 * Copyright (c) 2026, the Ladybird Mobile contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/ByteString.h>
#include <AK/Hex.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <AK/Queue.h>
#include <AK/Utf16String.h>
#include <LibCore/Environment.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Process.h>
#include <LibCore/Resource.h>
#include <LibCore/System.h>
#include <LibGfx/SystemTheme.h>
#include <LibGfx/VulkanContext.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/Transport.h>
#include <LibThreading/Thread.h>
#include <LibURL/URL.h>
#include <LibWebCommon/WebView/Utilities.h>
#include <LibWebView/SearchEngine.h>
#include <LibWebView/URL.h>
#include <LibWebView/UserAgent.h>
#include <LibWebCommon/Loader/UserAgent.h>
#include <UI/Wayland/Bridge.h>
#include <UI/Wayland/HubConnection.h>

#include <condition_variable>
#include <mutex>
#include <stdlib.h>
#include <string.h>
#include <signal.h>
#include <sys/socket.h>

namespace Ladybird::Bridge {

static std::mutex s_events_lock;
static Queue<lb_event> s_events;
static lb_wake_fn s_wake;
static void* s_wake_user;
static RefPtr<Core::WeakEventLoopReference> s_event_loop;
static RefPtr<HubConnection> s_hub;
static Optional<Core::Process> s_hub_process;
static Optional<WebView::SearchEngine> s_search_engine;
static u64 s_next_settings_change_id = 1;
static Vector<u64> s_presentation_modifiers;

bool presents_dmabufs()
{
    return !s_presentation_modifiers.is_empty();
}

// The GPU the Wayland compositor presents on. A phone has one: the first Vulkan device. Painting on it lets the
// Compositor allocate frames in the layouts the display imports (UBWC on Adreno) rather than linear ones.
static Optional<Gfx::GpuDeviceIdentity> presentation_gpu_device()
{
    VkApplicationInfo app {};
    app.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    app.apiVersion = VK_API_VERSION_1_1;
    VkInstanceCreateInfo create {};
    create.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    create.pApplicationInfo = &app;
    VkInstance instance = VK_NULL_HANDLE;
    if (vkCreateInstance(&create, nullptr, &instance) != VK_SUCCESS)
        return {};
    u32 count = 1;
    VkPhysicalDevice device = VK_NULL_HANDLE;
    auto result = vkEnumeratePhysicalDevices(instance, &count, &device);
    Optional<Gfx::GpuDeviceIdentity> identity;
    if ((result == VK_SUCCESS || result == VK_INCOMPLETE) && count > 0 && device != VK_NULL_HANDLE)
        identity = Gfx::gpu_device_identity_of(device);
    vkDestroyInstance(instance, nullptr);
    return identity;
}

// The engine for searches typed in the address bar: the one the settings name (built in or custom), else DuckDuckGo.
static WebView::SearchEngine search_engine_from_settings(JsonValue const& settings)
{
    Optional<String> name;
    Vector<WebView::SearchEngine> custom;
    if (settings.is_object()) {
        if (auto search = settings.as_object().get_object("searchEngine"sv); search.has_value()) {
            if (auto engine = search->get_string("engine"sv); engine.has_value())
                name = *engine;
            if (auto list = search->get_array("custom"sv); list.has_value()) {
                list->for_each([&](JsonValue const& value) {
                    if (!value.is_object())
                        return;
                    auto engine_name = value.as_object().get_string("name"sv);
                    auto url = value.as_object().get_string("url"sv);
                    if (engine_name.has_value() && url.has_value())
                        custom.append({ .name = *engine_name, .query_url = *url });
                });
            }
        }
    }
    auto find = [&](StringView wanted) -> Optional<WebView::SearchEngine> {
        for (auto const& engine : WebView::builtin_search_engines()) {
            if (engine.name == wanted)
                return engine;
        }
        for (auto const& engine : custom) {
            if (engine.name == wanted)
                return engine;
        }
        return {};
    };
    if (name.has_value()) {
        if (auto engine = find(*name); engine.has_value())
            return *engine;
    }
    return find("DuckDuckGo"sv).value();
}

void settings_changed(StringView settings_json)
{
    if (auto settings = JsonValue::from_string(settings_json); !settings.is_error())
        s_search_engine = search_engine_from_settings(settings.value());
    post_text(LB_EVENT_SETTINGS, 0, settings_json);
}

void post(lb_event event)
{
    {
        std::lock_guard locker { s_events_lock };
        s_events.enqueue(event);
    }
    if (s_wake)
        s_wake(s_wake_user);
}

void post_text(int kind, u64 view, StringView text)
{
    auto* copy = static_cast<char*>(malloc(text.length() + 1));
    if (!copy)
        return;
    memcpy(copy, text.characters_without_null_termination(), text.length());
    copy[text.length()] = '\0';
    post({ .kind = kind, .view = view, .text = copy });
}

// Runs `function` on the bridge thread.
static void on_bridge_thread(Function<void(HubConnection&)> function)
{
    if (!s_event_loop)
        return;
    auto event_loop = s_event_loop->take();
    if (!event_loop.is_alive())
        return;
    event_loop->deferred_invoke([function = move(function)] {
        if (s_hub)
            function(*s_hub);
    });
}

static Hub::UIInfo ui_info()
{
    Hub::UIInfo info;
    info.interface_color_scheme = Web::CSS::PreferredColorScheme::Dark;
    info.supports_picture_in_picture = false;
    info.has_location_source = false;
    info.has_translator = false;
    info.has_spell_checker = false;
    info.supports_selection_clipboard = false;
    info.supports_system_menu_bar = false;
    info.supports_vertical_tabs = false;
    info.supports_private_browsing_windows = false;
    info.supports_client_side_window_decorations = false;
    // The UI turns a fling into momentum scrolling itself, as a touchpad driver would.
    info.reports_scroll_momentum = true;
    info.scrolls_elastically = false;
    info.scrollbar_track_press_jumps = false;
    info.scrollbars_always_shown = false;
    info.prefers_reduced_motion = false;
    info.prefers_more_contrast = false;
    info.preferred_languages.append("en-US"_string);
    if (presents_dmabufs()) {
        info.presentation_gpu_device = presentation_gpu_device();
        info.presentation_drm_format_modifiers = s_presentation_modifiers;
    }
    return info;
}

static ErrorOr<ByteString> hub_executable_path()
{
    for (auto const& path : TRY(WebView::get_paths_for_helper_process("ladybird-hub"sv))) {
        if (!Core::System::access(path, X_OK).is_error())
            return path;
    }
    return Error::from_string_literal("Unable to find the Hub");
}

// The Hub found another browser running for the profile and handed it our URLs: this launch has nothing left to do.
static bool s_handed_off = false;

static ErrorOr<void> connect_to_hub(Vector<ByteString> arguments)
{
    auto hub_path = TRY(hub_executable_path());
    // Pages made for wider screens are laid out wide and fit to the phone's (WebContent's PageClient).
    TRY(Core::Environment::set("LADYBIRD_MOBILE_VIEWPORT"sv, "1"sv, Core::Environment::Overwrite::Yes));

    IPC::MessageBuffer ui_info_buffer;
    IPC::Encoder encoder { ui_info_buffer };
    TRY(encoder.encode(ui_info()));
    arguments.append(ByteString::formatted("--ui-info={}", encode_hex(ui_info_buffer.data().span())));
    arguments.append(ByteString::formatted("--ui-pid={}", Core::System::getpid()));

    Core::ProcessSpawnOptions spawn_options {
        .name = "ladybird-hub"sv,
        .executable = hub_path,
        .arguments = arguments,
    };
    int socket_fds[2] {};
    TRY(Core::System::socketpair(AF_LOCAL, SOCK_STREAM | SOCK_CLOEXEC, 0, socket_fds));
    spawn_options.file_actions.append(Core::FileAction::DupFd { .write_fd = socket_fds[1], .fd = socket_fds[1] });
    TRY(Core::Environment::set("SOCKET_TAKEOVER"sv, ByteString::formatted("ipc:{}", socket_fds[1]), Core::Environment::Overwrite::Yes));
    auto process = TRY(Core::Process::spawn(spawn_options));
    TRY(Core::Environment::unset("SOCKET_TAKEOVER"sv));
    TRY(Core::System::close(socket_fds[1]));

    s_hub = adopt_ref(*new HubConnection(TRY(IPC::Transport::adopt_fd(socket_fds[0]))));
    auto state_or_error = s_hub->try_initialize();
    if (state_or_error.is_error()) {
        s_hub = nullptr;
        auto exit_status = process.wait_for_termination();
        if (!exit_status.is_error() && exit_status.value() == 0) {
            s_handed_off = true;
            return Error::from_string_literal("Another browser is running and took the URLs");
        }
        return Error::from_string_literal("The Hub ended without starting the browser");
    }
    s_hub->did_initialize();
    s_hub_process = move(process);
    settings_changed(state_or_error.value().settings_json);
    return {};
}

static Core::AnonymousBuffer system_theme()
{
    static Optional<Core::AnonymousBuffer> theme;
    if (!theme.has_value()) {
        auto path = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Dark.ini"sv);
        auto loaded = Gfx::load_system_theme(path.string());
        if (loaded.is_error())
            loaded = Gfx::load_system_theme(LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv).string());
        theme = loaded.release_value_but_fixme_should_propagate_errors();
    }
    return *theme;
}

}

using namespace Ladybird;
using namespace Ladybird::Bridge;

extern "C" {

void lb_set_presentation_modifiers(uint64_t const* modifiers, int count)
{
    s_presentation_modifiers.clear();
    for (int i = 0; i < count; ++i)
        s_presentation_modifiers.append(modifiers[i]);
}

int lb_start(int argc, char const* const* argv, lb_wake_fn wake, void* user)
{
    s_wake = wake;
    s_wake_user = user;

    Vector<ByteString> arguments;
    for (int i = 1; i < argc; ++i)
        arguments.append(argv[i]);

    std::mutex lock;
    std::condition_variable started;
    bool done = false;
    int result = 0;

    auto thread = Threading::Thread::construct("LadybirdBridge"sv, [&, arguments = move(arguments)]() mutable -> intptr_t {
        WebView::platform_init();
        Core::EventLoop event_loop;
        s_event_loop = Core::EventLoop::current_weak();
        auto connected = connect_to_hub(move(arguments));
        {
            std::lock_guard locker { lock };
            if (connected.is_error()) {
                if (s_handed_off) {
                    result = 1;
                } else {
                    warnln("Bridge: {}", connected.error());
                    result = -1;
                }
            }
            done = true;
        }
        started.notify_one();
        if (connected.is_error())
            return 1;
        // SIGUSR1: write the pages' dumps (DOM, layout) to /tmp/kite-browser-dump.txt, for debugging.
        Core::EventLoop::register_signal(SIGUSR1, [](int) {
            if (s_hub)
                s_hub->request_page_dumps();
        });
        // SIGUSR2: save a screenshot of each page to ~/Downloads, for debugging.
        Core::EventLoop::register_signal(SIGUSR2, [](int) {
            if (s_hub)
                s_hub->request_screenshots();
        });
        auto exit_code = event_loop.exec();
        post({ .kind = LB_EVENT_QUIT });
        return exit_code;
    });
    thread->start();
    thread->detach();

    std::unique_lock locker { lock };
    started.wait(locker, [&] { return done; });
    return result;
}

int lb_next_event(lb_event* out)
{
    std::lock_guard locker { s_events_lock };
    if (s_events.is_empty())
        return 0;
    *out = s_events.dequeue();
    return 1;
}

void lb_free(char* text)
{
    free(text);
}

void lb_create_view(int width, int height, double device_pixel_ratio)
{
    on_bridge_thread([=](HubConnection& hub) {
        Web::DevicePixelSize size { width, height };
        auto response = hub.create_view({
            .is_private = WebView::IsPrivate::No,
            .device_pixel_ratio = device_pixel_ratio,
            .maximum_frames_per_second = 60,
            .display_id = {},
            .screen_shows_high_dynamic_range = false,
            .system_theme = system_theme(),
            .screen_rects = {},
            .owner_view_id = {},
            .websites_prefer_dark = true,
            .is_tab = true,
        });
        auto view_id = response.view_id();
        hub.async_view_set_viewport(view_id, size, device_pixel_ratio);
        hub.async_view_set_window_size(view_id, { width, height });
        hub.async_view_set_system_visibility_state(view_id, Web::HTML::VisibilityState::Visible);
        hub.async_view_set_has_system_focus(view_id, true);
        hub.did_create_view(view_id, response.take_state());
    });
}

void lb_set_viewport(uint64_t view, int width, int height, double device_pixel_ratio)
{
    on_bridge_thread([=](HubConnection& hub) {
        hub.async_view_set_viewport(view, Web::DevicePixelSize { width, height }, device_pixel_ratio);
        hub.async_view_set_window_size(view, { width, height });
    });
}

void lb_set_visible(uint64_t view, int visible)
{
    on_bridge_thread([=](HubConnection& hub) {
        hub.async_view_set_system_visibility_state(view, visible ? Web::HTML::VisibilityState::Visible : Web::HTML::VisibilityState::Hidden);
        hub.async_view_set_has_system_focus(view, visible != 0);
    });
}

void lb_load(uint64_t view, char const* user_input)
{
    auto input = ByteString(user_input);
    on_bridge_thread([=](HubConnection& hub) {
        auto url = WebView::sanitize_url(input, s_search_engine, WebView::AppendTLD::No);
        if (!url.has_value())
            return;
        hub.async_view_load(view, *url, Web::Bindings::NavigationHistoryBehavior::Auto);
    });
}

void lb_history(uint64_t view, int delta)
{
    on_bridge_thread([=](HubConnection& hub) { hub.async_view_traverse_the_history_by_delta(view, delta); });
}

void lb_reload(uint64_t view)
{
    on_bridge_thread([=](HubConnection& hub) { hub.async_view_reload(view, WebView::BypassCache::No); });
}

void lb_stop(uint64_t view)
{
    on_bridge_thread([=](HubConnection& hub) { hub.async_view_stop_loading(view); });
}

static u64 s_next_input_id = 1;

static Web::MouseEvent touch_event(Web::MouseEvent::Type type, int x, int y, int id)
{
    Web::MouseEvent event;
    event.type = type;
    event.position = { x, y };
    event.screen_position = { x, y };
    if (type == Web::MouseEvent::Type::MouseDown || type == Web::MouseEvent::Type::MouseUp)
        event.button = Web::UIEvents::MouseButton::Primary;
    if (type == Web::MouseEvent::Type::MouseDown || type == Web::MouseEvent::Type::MouseMove)
        event.buttons = Web::UIEvents::MouseButton::Primary;
    event.click_count = type == Web::MouseEvent::Type::MouseMove ? 0 : 1;
    Web::PointerProperties properties;
    properties.pointer_id = id + 2; // 1 is the mouse
    properties.pointer_type = Web::PointerType::Touch;
    properties.width = 20;
    properties.height = 20;
    properties.pressure = type == Web::MouseEvent::Type::MouseUp ? 0 : 0.5;
    event.pointer_data = Web::PointerInputData(properties);
    return event;
}

void lb_touch(uint64_t view, int kind, int x, int y, int id)
{
    on_bridge_thread([=](HubConnection& hub) {
        Web::MouseEvent::Type type;
        switch (kind) {
        case LB_POINTER_DOWN:
            type = Web::MouseEvent::Type::MouseDown;
            break;
        case LB_POINTER_UP:
            type = Web::MouseEvent::Type::MouseUp;
            break;
        case LB_POINTER_CANCEL:
            type = Web::MouseEvent::Type::MouseCancel;
            break;
        default:
            type = Web::MouseEvent::Type::MouseMove;
            break;
        }
        hub.async_view_enqueue_mouse_event(view, s_next_input_id++, touch_event(type, x, y, id));
    });
}

void lb_scroll(uint64_t view, int x, int y, double dx, double dy, int phase)
{
    on_bridge_thread([=](HubConnection& hub) {
        Web::MouseEvent event;
        event.type = Web::MouseEvent::Type::MouseWheel;
        event.position = { x, y };
        event.screen_position = { x, y };
        event.wheel_delta_x = dx;
        event.wheel_delta_y = dy;
        event.wheel_delta_precision = Web::WheelDeltaPrecision::Precise;
        event.wheel_tick_120ths_x = Web::wheel_tick_120ths_from_pixel_delta(dx, Web::WheelDeltaPrecision::Precise);
        event.wheel_tick_120ths_y = Web::wheel_tick_120ths_from_pixel_delta(dy, Web::WheelDeltaPrecision::Precise);
        switch (phase) {
        case LB_SCROLL_ONGOING:
            event.scroll_gesture_phase = Web::ScrollGesturePhase::Ongoing;
            break;
        case LB_SCROLL_MOMENTUM:
            event.scroll_gesture_phase = Web::ScrollGesturePhase::Momentum;
            break;
        case LB_SCROLL_ENDED:
            event.scroll_gesture_phase = Web::ScrollGesturePhase::Ended;
            break;
        default:
            event.scroll_gesture_phase = Web::ScrollGesturePhase::None;
            break;
        }
        hub.async_view_enqueue_mouse_event(view, s_next_input_id++, move(event));
    });
}

void lb_pinch(uint64_t view, int x, int y, double scale_delta, int continues)
{
    on_bridge_thread([=](HubConnection& hub) {
        Web::PinchEvent event;
        event.position = { x, y };
        event.scale_delta = scale_delta;
        event.continues_gesture = continues != 0;
        hub.async_view_enqueue_pinch_event(view, move(event));
    });
}

void lb_commit_text(uint64_t view, char const* utf8)
{
    auto text = Utf16String::from_utf8(StringView { utf8, strlen(utf8) });
    on_bridge_thread([=](HubConnection& hub) { hub.async_view_commit_text_from_input_method(view, text, 0, 0); });
}

void lb_key(uint64_t view, int key)
{
    on_bridge_thread([=](HubConnection& hub) {
        Web::UIEvents::KeyCode code;
        u32 code_point = 0;
        switch (key) {
        case LB_KEY_BACKSPACE:
            code = Web::UIEvents::KeyCode::Key_Backspace;
            code_point = 8;
            break;
        case LB_KEY_ENTER:
            code = Web::UIEvents::KeyCode::Key_Return;
            code_point = '\n';
            break;
        case LB_KEY_TAB:
            code = Web::UIEvents::KeyCode::Key_Tab;
            code_point = '\t';
            break;
        case LB_KEY_ESCAPE:
            code = Web::UIEvents::KeyCode::Key_Escape;
            break;
        case LB_KEY_LEFT:
            code = Web::UIEvents::KeyCode::Key_Left;
            break;
        case LB_KEY_RIGHT:
            code = Web::UIEvents::KeyCode::Key_Right;
            break;
        case LB_KEY_UP:
            code = Web::UIEvents::KeyCode::Key_Up;
            break;
        case LB_KEY_DOWN:
            code = Web::UIEvents::KeyCode::Key_Down;
            break;
        default:
            return;
        }
        for (auto type : { Web::KeyEvent::Type::KeyDown, Web::KeyEvent::Type::KeyUp }) {
            Web::KeyEvent event;
            event.type = type;
            event.key = code;
            event.code_point = code_point;
            event.should_insert_text = type == Web::KeyEvent::Type::KeyDown && (key == LB_KEY_ENTER || key == LB_KEY_TAB);
            hub.async_view_enqueue_key_event(view, s_next_input_id++, move(event));
        }
    });
}

static Web::UIEvents::KeyModifier web_modifiers(int modifiers)
{
    auto result = Web::UIEvents::KeyModifier::Mod_None;
    if (modifiers & LB_MOD_SHIFT)
        result |= Web::UIEvents::KeyModifier::Mod_Shift;
    if (modifiers & LB_MOD_CTRL)
        result |= Web::UIEvents::KeyModifier::Mod_Ctrl;
    if (modifiers & LB_MOD_ALT)
        result |= Web::UIEvents::KeyModifier::Mod_Alt;
    if (modifiers & LB_MOD_SUPER)
        result |= Web::UIEvents::KeyModifier::Mod_Super;
    return result;
}

void lb_mouse(uint64_t view, int kind, int x, int y, int button, int buttons, int modifiers, int click_count)
{
    on_bridge_thread([=](HubConnection& hub) {
        Web::MouseEvent event;
        switch (kind) {
        case LB_POINTER_DOWN:
            event.type = Web::MouseEvent::Type::MouseDown;
            break;
        case LB_POINTER_UP:
            event.type = Web::MouseEvent::Type::MouseUp;
            break;
        case LB_POINTER_CANCEL:
            event.type = Web::MouseEvent::Type::MouseLeave;
            break;
        default:
            event.type = Web::MouseEvent::Type::MouseMove;
            break;
        }
        auto is_button_event = event.type == Web::MouseEvent::Type::MouseDown || event.type == Web::MouseEvent::Type::MouseUp;
        // LibWeb cannot handle a press or release of no known button.
        if (is_button_event && (button & 0x1f) == 0)
            return;
        event.position = { x, y };
        event.screen_position = { x, y };
        event.button = is_button_event ? static_cast<Web::UIEvents::MouseButton>(button & 0x1f) : Web::UIEvents::MouseButton::None;
        event.buttons = static_cast<Web::UIEvents::MouseButton>(buttons & 0x1f);
        event.modifiers = web_modifiers(modifiers);
        event.click_count = is_button_event ? max(click_count, 1) : 0;
        hub.async_view_enqueue_mouse_event(view, s_next_input_id++, move(event));
    });
}

void lb_wheel(uint64_t view, int x, int y, double dx, double dy, int discrete, int modifiers)
{
    on_bridge_thread([=](HubConnection& hub) {
        auto precision = discrete ? Web::WheelDeltaPrecision::Discrete : Web::WheelDeltaPrecision::Precise;
        Web::MouseEvent event;
        event.type = Web::MouseEvent::Type::MouseWheel;
        event.position = { x, y };
        event.screen_position = { x, y };
        event.modifiers = web_modifiers(modifiers);
        event.wheel_delta_x = dx;
        event.wheel_delta_y = dy;
        event.wheel_delta_precision = precision;
        event.wheel_tick_120ths_x = Web::wheel_tick_120ths_from_pixel_delta(dx, precision);
        event.wheel_tick_120ths_y = Web::wheel_tick_120ths_from_pixel_delta(dy, precision);
        event.scroll_gesture_phase = Web::ScrollGesturePhase::None;
        hub.async_view_enqueue_mouse_event(view, s_next_input_id++, move(event));
    });
}

// The key code LibWeb expects: what the key types for characters (as the Qt UI reports Shift+1 as "!"), else the key.
static Web::UIEvents::KeyCode key_code_for(int evdev_code, u32 code_point)
{
    using namespace Web::UIEvents;
    if (code_point >= 'a' && code_point <= 'z')
        return static_cast<KeyCode>(Key_A + (code_point - 'a'));
    if (code_point >= 'A' && code_point <= 'Z')
        return static_cast<KeyCode>(Key_A + (code_point - 'A'));
    if (code_point >= '0' && code_point <= '9')
        return static_cast<KeyCode>(Key_0 + (code_point - '0'));
    switch (code_point) {
    case ' ': return Key_Space;
    case ')': return Key_RightParen;
    case '!': return Key_ExclamationPoint;
    case '@': return Key_AtSign;
    case '#': return Key_Hashtag;
    case '$': return Key_Dollar;
    case '%': return Key_Percent;
    case '^': return Key_Circumflex;
    case '&': return Key_Ampersand;
    case '*': return Key_Asterisk;
    case '(': return Key_LeftParen;
    case '+': return Key_Plus;
    case '-': return Key_Minus;
    case '/': return Key_Slash;
    case ',': return Key_Comma;
    case '.': return Key_Period;
    case ':': return Key_Colon;
    case '"': return Key_DoubleQuote;
    case '\'': return Key_Apostrophe;
    case ';': return Key_Semicolon;
    case '<': return Key_LessThan;
    case '=': return Key_Equal;
    case '>': return Key_GreaterThan;
    case '?': return Key_QuestionMark;
    case '[': return Key_LeftBracket;
    case ']': return Key_RightBracket;
    case '\\': return Key_Backslash;
    case '_': return Key_Underscore;
    case '{': return Key_LeftBrace;
    case '}': return Key_RightBrace;
    case '|': return Key_Pipe;
    case '~': return Key_Tilde;
    case '`': return Key_Backtick;
    default: break;
    }
    if (evdev_code >= 59 && evdev_code <= 68) // F1..F10
        return static_cast<KeyCode>(Key_F1 + (evdev_code - 59));
    switch (evdev_code) {
    case 1: return Key_Escape;
    case 14: return Key_Backspace;
    case 15: return Key_Tab;
    case 28: case 96: return Key_Return;
    case 29: return Key_LeftControl;
    case 97: return Key_RightControl;
    case 42: return Key_LeftShift;
    case 54: return Key_RightShift;
    case 56: return Key_LeftAlt;
    case 100: return Key_RightAlt;
    case 58: return Key_CapsLock;
    case 69: return Key_NumLock;
    case 70: return Key_ScrollLock;
    case 87: return Key_F11;
    case 88: return Key_F12;
    case 99: return Key_PrintScreen;
    case 102: return Key_Home;
    case 103: return Key_Up;
    case 104: return Key_PageUp;
    case 105: return Key_Left;
    case 106: return Key_Right;
    case 107: return Key_End;
    case 108: return Key_Down;
    case 109: return Key_PageDown;
    case 110: return Key_Insert;
    case 111: return Key_Delete;
    case 119: return Key_PauseBreak;
    case 125: return Key_LeftSuper;
    case 126: return Key_RightSuper;
    case 127: return Key_Menu;
    case 158: return Key_BrowserBack;
    case 159: return Key_BrowserForward;
    case 173: return Key_BrowserRefresh;
    default: return Key_Invalid;
    }
}

void lb_keyboard(uint64_t view, int down, int evdev_code, uint32_t code_point, int modifiers, int repeat)
{
    on_bridge_thread([=](HubConnection& hub) {
        auto key = key_code_for(evdev_code, code_point);
        u32 point = code_point;
        // Keys that type control characters, as the other UIs send them.
        switch (key) {
        case Web::UIEvents::Key_Return:
            point = '\n';
            break;
        case Web::UIEvents::Key_Tab:
            point = '\t';
            break;
        case Web::UIEvents::Key_Backspace:
            point = 8;
            break;
        default:
            break;
        }
        if (key == Web::UIEvents::Key_Invalid && point == 0)
            return;
        Web::KeyEvent event;
        event.type = down ? Web::KeyEvent::Type::KeyDown : Web::KeyEvent::Type::KeyUp;
        event.key = key;
        event.modifiers = web_modifiers(modifiers);
        if (evdev_code >= 71 && evdev_code <= 83)
            event.modifiers |= Web::UIEvents::KeyModifier::Mod_Keypad;
        event.code_point = point;
        event.repeat = repeat != 0;
        // Text goes in for keys that type something, unless Ctrl or Alt make them a shortcut. (Backspace is an
        // editing key, not text.)
        auto types_text = point != 0 && point != 8 && key != Web::UIEvents::Key_Escape && (point >= ' ' || point == '\n' || point == '\t');
        event.should_insert_text = down && types_text && !(modifiers & (LB_MOD_CTRL | LB_MOD_ALT | LB_MOD_SUPER));
        hub.async_view_enqueue_key_event(view, s_next_input_id++, move(event));
    });
}

void lb_set_user_agent(char const* preset)
{
    auto name = ByteString(preset ? preset : "");
    on_bridge_thread([name = move(name)](HubConnection& hub) {
        StringView user_agent = Web::default_user_agent;
        if (auto normalized = WebView::normalize_user_agent_name(name); normalized.has_value())
            user_agent = *WebView::user_agents.get(*normalized);
        hub.async_set_user_agent_string(MUST(String::from_utf8(user_agent)));
    });
}

void lb_release_frame(uint64_t page_id, int32_t bitmap_id)
{
    on_bridge_thread([=](HubConnection& hub) { hub.async_release_backing_store(page_id, bitmap_id); });
}

void lb_update_settings(char const* changes_json)
{
    auto changes = ByteString(changes_json);
    on_bridge_thread([changes = move(changes)](HubConnection& hub) {
        hub.async_update_settings(s_next_settings_change_id++, changes);
    });
}

void lb_clear_browsing_data(int history, int site_data, int cached_files, int download_history)
{
    on_bridge_thread([=](HubConnection& hub) {
        hub.async_clear_browsing_data(history != 0, site_data != 0, cached_files != 0, download_history != 0);
    });
}

void lb_download_content_blocker_lists(void)
{
    on_bridge_thread([](HubConnection& hub) { hub.async_download_missing_content_blocker_lists(); });
}

void lb_download(uint64_t id, int action)
{
    on_bridge_thread([=](HubConnection& hub) {
        switch (action) {
        case LB_DOWNLOAD_CANCEL:
            hub.async_cancel_download(id);
            break;
        case LB_DOWNLOAD_PAUSE:
            hub.async_pause_download(id);
            break;
        case LB_DOWNLOAD_RESUME:
            hub.async_resume_download(id);
            break;
        default:
            break;
        }
    });
}

void lb_prune_downloads(void)
{
    on_bridge_thread([](HubConnection& hub) { hub.async_prune_inactive_downloads(WebView::IsPrivate::No); });
}

void lb_quit(void)
{
    // The Hub ends with its UI: closing the connection is enough.
    on_bridge_thread([](HubConnection&) {
        s_hub = nullptr;
        Core::EventLoop::current().quit(0);
    });
}
}
