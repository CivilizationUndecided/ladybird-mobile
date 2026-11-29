/*
 * Copyright (c) 2026, the Ladybird Mobile contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Debug.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/Cursor.h>
#include <UI/Wayland/Bridge.h>
#include <UI/Wayland/HubConnection.h>

#include <AK/LexicalPath.h>
#include <LibCore/File.h>
#include <LibCore/System.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

namespace Ladybird {

static HubConnection* s_the;

HubConnection::HubConnection(NonnullOwnPtr<IPC::Transport> transport)
    : IPC::ConnectionToServer<HubClientEndpoint, HubServerEndpoint>(*this, move(transport))
{
    s_the = this;
}

HubConnection::~HubConnection()
{
    if (s_the == this)
        s_the = nullptr;
}

HubConnection* HubConnection::the_if_connected()
{
    return s_the;
}

void HubConnection::did_initialize()
{
    m_did_initialize = true;
    set_peer_owns_this_process(true);
}

void HubConnection::die()
{
    // A Hub that ends before answering initialize() has found there is nothing for us to do; lb_start() reports that.
    if (!m_did_initialize)
        return;
    Bridge::post({ .kind = LB_EVENT_QUIT });
}

HubConnection::View* HubConnection::find_view(u64 view_id)
{
    auto it = m_views.find(view_id);
    return it == m_views.end() ? nullptr : it->value.ptr();
}

void HubConnection::did_create_view(u64 view_id, Hub::ViewState state)
{
    auto view = make<View>();
    // The UI hands frames to the Wayland compositor as they are: GPU images (dma-bufs) when it can import them, otherwise
    // shared memory.
    async_view_set_presents_from_cpu_memory(view_id, !Bridge::presents_dmabufs());
    auto empty = Hub::ViewState {};
    report_state(view_id, empty, state);
    view->state = move(state);
    m_views.set(view_id, move(view));
    Bridge::post({ .kind = LB_EVENT_VIEW_CREATED, .view = view_id });
}

// ---------------------------------------------------------------------------------------------------- frames

void HubConnection::import_images(u64 view_id, View& view, Vector<i32> const& bitmap_ids, Vector<Gfx::SharedImage>& images)
{
    for (size_t i = 0; i < bitmap_ids.size() && i < images.size(); ++i) {
        auto buffer = Gfx::SharedImageBuffer::import_from_shared_image(move(images[i]));
        if (buffer.is_error()) {
            warnln("Bridge: could not import image {} of view {}: {}", bitmap_ids[i], view_id, buffer.error());
            continue;
        }
        if (!buffer.value().bitmap_if_present() && !buffer.value().linux_dmabuf_handle()) {
            warnln("Bridge: image {} of view {} is neither in CPU memory nor a dma-buf", bitmap_ids[i], view_id);
            continue;
        }
        view.images.set(bitmap_ids[i], make<Gfx::SharedImageBuffer>(buffer.release_value()));
    }
}

void HubConnection::view_install_backing_stores(u64 view_id, u64 page_id, Vector<i32> bitmap_ids, Vector<Gfx::SharedImage> backing_stores)
{
    auto* view = find_view(view_id);
    if (!view || bitmap_ids.is_empty()) {
        if (!bitmap_ids.is_empty())
            async_release_backing_store(page_id, bitmap_ids.first());
        return;
    }
    if (view->page_id != 0)
        Bridge::post({ .kind = LB_EVENT_IMAGES_RETIRED, .view = view_id, .page_id = view->page_id, .bitmap_id = -1 });
    view->images.clear();
    view->given_to_ui.clear();
    view->page_id = page_id;
    // The first of the new images is the front one: it is ours until a later frame replaces it.
    view->front_bitmap_id = bitmap_ids.first();
    import_images(view_id, *view, bitmap_ids, backing_stores);
}

void HubConnection::view_add_backing_stores(u64 view_id, Vector<i32> bitmap_ids, Vector<Gfx::SharedImage> backing_stores)
{
    if (auto* view = find_view(view_id))
        import_images(view_id, *view, bitmap_ids, backing_stores);
}

void HubConnection::view_retire_backing_stores(u64 view_id, Vector<i32> bitmap_ids)
{
    auto* view = find_view(view_id);
    if (!view)
        return;
    for (auto bitmap_id : bitmap_ids) {
        view->images.remove(bitmap_id);
        view->given_to_ui.remove(bitmap_id);
        Bridge::post({ .kind = LB_EVENT_IMAGES_RETIRED, .view = view_id, .page_id = view->page_id, .bitmap_id = bitmap_id });
    }
}

void HubConnection::view_present_backing_store(u64 view_id, u64 page_id, i32 bitmap_id, Gfx::IntSize size, double)
{
    auto* view = find_view(view_id);
    if (!view || page_id != view->page_id) {
        async_release_backing_store(page_id, bitmap_id);
        return;
    }
    auto previous = view->front_bitmap_id;
    view->front_bitmap_id = bitmap_id;
    view->presented_size = size;
    // An image the UI never got a frame of is ours to hand back; the UI hands back the ones it shows, once the Wayland
    // compositor is done reading them.
    if (previous >= 0 && previous != bitmap_id && !view->given_to_ui.contains(previous))
        async_release_backing_store(page_id, previous);
}

void HubConnection::view_accept_presented_backing_store(u64 view_id, i32 bitmap_id, Gfx::IntRect)
{
    auto* view = find_view(view_id);
    if (!view || bitmap_id != view->front_bitmap_id)
        return;
    auto image = view->images.find(bitmap_id);
    if (image == view->images.end())
        return;
    if (auto const* dmabuf = image->value->linux_dmabuf_handle()) {
        auto size = view->presented_size.is_empty() ? dmabuf->size : view->presented_size;
        lb_event event {
            .kind = LB_EVENT_FRAME,
            .view = view_id,
            .fd = -1,
            .page_id = view->page_id,
            .bitmap_id = bitmap_id,
            .width = min(size.width(), dmabuf->size.width()),
            .height = min(size.height(), dmabuf->size.height()),
            .buffer_height = dmabuf->size.height(),
            .dmabuf = 1,
            .buffer_width = dmabuf->size.width(),
            .drm_format = dmabuf->drm_format,
            .modifier = dmabuf->modifier,
        };
        for (auto const& plane : dmabuf->planes) {
            if (event.plane_count >= 4 || plane.object_index >= dmabuf->objects.size())
                break;
            int fd = dup(dmabuf->objects[plane.object_index].fd());
            if (fd < 0)
                break;
            event.plane_fd[event.plane_count] = fd;
            event.plane_offset[event.plane_count] = plane.offset;
            event.plane_stride[event.plane_count] = plane.pitch;
            ++event.plane_count;
        }
        if (event.plane_count == 0)
            return;
        view->given_to_ui.set(bitmap_id);
        Bridge::post(event);
        return;
    }
    auto bitmap = image->value->bitmap();
    int fd = dup(bitmap->anonymous_buffer().fd());
    if (fd < 0)
        return;
    auto size = view->presented_size.is_empty() ? bitmap->size() : view->presented_size;
    view->given_to_ui.set(bitmap_id);
    Bridge::post({
        .kind = LB_EVENT_FRAME,
        .view = view_id,
        .fd = fd,
        .page_id = view->page_id,
        .bitmap_id = bitmap_id,
        .width = min(size.width(), bitmap->width()),
        .height = min(size.height(), bitmap->height()),
        .stride = static_cast<i32>(bitmap->pitch()),
        .buffer_height = bitmap->height(),
    });
}

void HubConnection::view_clear_backing_stores(u64 view_id)
{
    auto* view = find_view(view_id);
    if (!view)
        return;
    if (view->page_id != 0)
        Bridge::post({ .kind = LB_EVENT_IMAGES_RETIRED, .view = view_id, .page_id = view->page_id, .bitmap_id = -1 });
    view->images.clear();
    view->given_to_ui.clear();
    view->front_bitmap_id = -1;
}

// ---------------------------------------------------------------------------------------------------- state

void HubConnection::report_text_input(u64 view_id, View const& view)
{
    auto const& ime = view.state.input_method_state;
    lb_event event { .kind = LB_EVENT_TEXT_INPUT, .view = view_id, .a = ime.is_enabled ? 1 : 0 };
    if (ime.caret_rect.has_value()) {
        auto rect = ime.caret_rect->to_type<int>();
        event.x = rect.x();
        event.y = rect.y();
        event.w = max(1, rect.width());
        event.h = rect.height();
    }
    Bridge::post(event);
}

void HubConnection::report_state(u64 view_id, Hub::ViewState const& old_state, Hub::ViewState const& new_state)
{
    if (old_state.title != new_state.title)
        Bridge::post_text(LB_EVENT_TITLE, view_id, new_state.title.to_utf8());
    if (old_state.displayed_url != new_state.displayed_url || old_state.url != new_state.url) {
        Bridge::post_text(LB_EVENT_URL, view_id, new_state.url.serialize());
    }
    if (old_state.is_loading != new_state.is_loading)
        Bridge::post({ .kind = LB_EVENT_LOADING, .view = view_id, .a = new_state.is_loading ? 1 : 0 });
    if (old_state.can_navigate_back != new_state.can_navigate_back || old_state.can_navigate_forward != new_state.can_navigate_forward)
        Bridge::post({ .kind = LB_EVENT_HISTORY, .view = view_id, .a = new_state.can_navigate_back ? 1 : 0, .b = new_state.can_navigate_forward ? 1 : 0 });
    if (old_state.page_background_color != new_state.page_background_color)
        Bridge::post({ .kind = LB_EVENT_PAGE_BACKGROUND, .view = view_id, .a = new_state.page_background_color.value() });
}

void HubConnection::view_state_changed(u64 view_id, Hub::ViewState state)
{
    auto* view = find_view(view_id);
    if (!view)
        return;
    report_state(view_id, view->state, state);
    auto input_changed = view->state.input_method_state.is_enabled != state.input_method_state.is_enabled
        || view->state.input_method_state.caret_rect != state.input_method_state.caret_rect;
    view->state = move(state);
    if (input_changed)
        report_text_input(view_id, *view);
}

void HubConnection::view_title_change(u64 view_id, Utf16String title)
{
    if (auto* view = find_view(view_id)) {
        view->state.title = title;
        Bridge::post_text(LB_EVENT_TITLE, view_id, title.to_utf8());
    }
}

void HubConnection::view_url_change(u64 view_id, URL::URL url)
{
    if (auto* view = find_view(view_id)) {
        view->state.url = url;
        Bridge::post_text(LB_EVENT_URL, view_id, url.serialize());
    }
}

void HubConnection::view_loading_state_change(u64 view_id, bool is_loading)
{
    if (auto* view = find_view(view_id)) {
        if (view->state.is_loading == is_loading)
            return;
        view->state.is_loading = is_loading;
        Bridge::post({ .kind = LB_EVENT_LOADING, .view = view_id, .a = is_loading ? 1 : 0 });
    }
}

// Loads report here as well as in the view state: a navigation that moves the page to another process may only say so
// here. The UI shows progress from these.
void HubConnection::view_load_start(u64 view_id)
{
    view_loading_state_change(view_id, true);
}

void HubConnection::view_load_finish(u64 view_id, URL::URL url)
{
    view_url_change(view_id, url);
    view_loading_state_change(view_id, false);
}

void HubConnection::view_navigation_load_start(u64 view_id, URL::URL)
{
    view_loading_state_change(view_id, true);
}

void HubConnection::view_navigation_load_finish(u64 view_id, URL::URL)
{
    view_loading_state_change(view_id, false);
}

void HubConnection::view_input_method_state_change(u64 view_id)
{
    if (auto* view = find_view(view_id))
        report_text_input(view_id, *view);
}

void HubConnection::view_page_background_color_change(u64 view_id, Gfx::Color color)
{
    if (auto* view = find_view(view_id)) {
        view->state.page_background_color = color;
        Bridge::post({ .kind = LB_EVENT_PAGE_BACKGROUND, .view = view_id, .a = color.value() });
    }
}

void HubConnection::view_web_content_crashed(u64 view_id, WebView::ViewImplementation::WebContentCrashReason)
{
    Bridge::post({ .kind = LB_EVENT_CRASHED, .view = view_id });
}

void HubConnection::view_cursor_change(u64 view_id, Gfx::Cursor cursor)
{
    // Pictures of the page's own (CSS url() cursors) are not shown: the arrow stands in for them.
    auto kind = cursor.visit(
        [](Gfx::StandardCursor standard) -> int {
            switch (standard) {
            case Gfx::StandardCursor::Hidden:
                return LB_CURSOR_HIDDEN;
            case Gfx::StandardCursor::Crosshair:
            case Gfx::StandardCursor::Eyedropper:
                return LB_CURSOR_CROSSHAIR;
            case Gfx::StandardCursor::IBeam:
                return LB_CURSOR_TEXT;
            case Gfx::StandardCursor::ResizeHorizontal:
            case Gfx::StandardCursor::ResizeColumn:
                return LB_CURSOR_EW_RESIZE;
            case Gfx::StandardCursor::ResizeVertical:
            case Gfx::StandardCursor::ResizeRow:
                return LB_CURSOR_NS_RESIZE;
            case Gfx::StandardCursor::ResizeDiagonalTLBR:
                return LB_CURSOR_NWSE_RESIZE;
            case Gfx::StandardCursor::ResizeDiagonalBLTR:
                return LB_CURSOR_NESW_RESIZE;
            case Gfx::StandardCursor::Hand:
            case Gfx::StandardCursor::DragLink:
                return LB_CURSOR_POINTER;
            case Gfx::StandardCursor::Help:
                return LB_CURSOR_HELP;
            case Gfx::StandardCursor::OpenHand:
                return LB_CURSOR_GRAB;
            case Gfx::StandardCursor::Drag:
            case Gfx::StandardCursor::DragCopy:
                return LB_CURSOR_GRABBING;
            case Gfx::StandardCursor::Move:
                return LB_CURSOR_MOVE;
            case Gfx::StandardCursor::Wait:
                return LB_CURSOR_WAIT;
            case Gfx::StandardCursor::Progress:
                return LB_CURSOR_PROGRESS;
            case Gfx::StandardCursor::Disallowed:
                return LB_CURSOR_NOT_ALLOWED;
            case Gfx::StandardCursor::ZoomIn:
                return LB_CURSOR_ZOOM_IN;
            case Gfx::StandardCursor::ZoomOut:
                return LB_CURSOR_ZOOM_OUT;
            default:
                return LB_CURSOR_DEFAULT;
            }
        },
        [](Gfx::ImageCursor const&) -> int { return LB_CURSOR_DEFAULT; });
    Bridge::post({ .kind = LB_EVENT_CURSOR, .view = view_id, .a = kind });
}

// ---------------------------------------------------------------------------------------------------- dialogs

// The phone UI has no dialogs yet: an alert is shown as a notice, a confirm is accepted and a prompt is cancelled, so
// that no page waits forever.
void HubConnection::view_request_alert(u64 view_id, Utf16String message)
{
    Bridge::post_text(LB_EVENT_ALERT, view_id, message.to_utf8());
    async_view_alert_closed(view_id);
}

void HubConnection::view_request_confirm(u64 view_id, Utf16String)
{
    async_view_confirm_closed(view_id, true);
}

void HubConnection::view_request_prompt(u64 view_id, Utf16String, Utf16String)
{
    async_view_prompt_closed(view_id, {});
}

// ---------------------------------------------------------------------------------------------------- app

static void open_url(URL::URL const& url)
{
    Bridge::post_text(LB_EVENT_OPEN_URL, 0, url.serialize());
}

void HubConnection::app_open_new_tab(Vector<URL::URL> urls)
{
    if (!urls.is_empty())
        open_url(urls.last());
}

void HubConnection::app_open_new_window(Vector<URL::URL> urls)
{
    if (!urls.is_empty())
        open_url(urls.last());
}

void HubConnection::app_open_urls_in_new_tabs(Vector<URL::URL> urls)
{
    if (!urls.is_empty())
        open_url(urls.last());
}

void HubConnection::app_open_url_in_new_tab(URL::URL url, Web::HTML::ActivateTab, Optional<u64>, WebView::IsPrivate)
{
    open_url(url);
}

void HubConnection::app_open_url_in_new_window(URL::URL url, WebView::IsPrivate)
{
    open_url(url);
}

void HubConnection::app_activate_or_open_tab_with_url(URL::URL url)
{
    open_url(url);
}

void HubConnection::settings_changed(ByteString settings_json, u64)
{
    Bridge::settings_changed(settings_json);
}

void HubConnection::request_page_dumps()
{
    for (auto const& it : m_views)
        async_view_request_page_dumps(it.key, 1);
}

void HubConnection::request_screenshots()
{
    for (auto const& it : m_views)
        async_view_take_and_save_screenshot(it.key, WebView::ViewImplementation::ScreenshotType::Visible);
}

void HubConnection::view_page_dumps(u64 view_id, u64, Optional<String> dumps)
{
    if (!dumps.has_value())
        return;
    auto file = Core::File::open("/tmp/kite-browser-dump.txt"sv, Core::File::OpenMode::Write | Core::File::OpenMode::Truncate);
    if (file.is_error())
        return;
    (void)file.value()->write_until_depleted(dumps->bytes());
    warnln("Bridge: wrote the page dumps of view {} to /tmp/kite-browser-dump.txt", view_id);
}

// ---------------------------------------------------------------------------------------------------- history

void HubConnection::view_visited_page(u64 view_id, URL::URL url, Optional<String> title, WebView::HistoryVisitTransition)
{
    Bridge::post_text(LB_EVENT_VISITED, view_id, ByteString::formatted("{}\n{}", url.serialize(), title.value_or({})));
}

void HubConnection::view_visited_page_title_change(u64 view_id, URL::URL url, String title)
{
    Bridge::post_text(LB_EVENT_VISIT_TITLE, view_id, ByteString::formatted("{}\n{}", url.serialize(), title));
}

// ---------------------------------------------------------------------------------------------------- downloads

static void post_download(Hub::DownloadState const& download)
{
    auto text = ByteString::formatted("{}\n{}\n{}", download.url.serialize(), download.destination, download.error.value_or({}));
    auto* copy = static_cast<char*>(malloc(text.length() + 1));
    if (!copy)
        return;
    memcpy(copy, text.characters(), text.length() + 1);
    Bridge::post({
        .kind = LB_EVENT_DOWNLOAD,
        .page_id = download.id,
        .bitmap_id = static_cast<i32>(to_underlying(download.status)),
        .text = copy,
        .a = static_cast<i64>(download.downloaded_size),
        .b = download.total_size.has_value() ? static_cast<i64>(*download.total_size) : -1,
    });
}

void HubConnection::download_added(Hub::DownloadState download)
{
    post_download(download);
}

void HubConnection::download_updated(Hub::DownloadState download)
{
    post_download(download);
}

void HubConnection::download_removed(u64 id, WebView::IsPrivate)
{
    Bridge::post({ .kind = LB_EVENT_DOWNLOAD_REMOVED, .page_id = id });
}

// Downloads go to ~/Downloads without asking (the phone has no file dialog).
void HubConnection::app_ask_user_for_download_path(u64 request_id, ByteString file)
{
    auto const* home = getenv("HOME");
    auto directory = ByteString::formatted("{}/Downloads", home ? home : "/tmp");
    (void)Core::System::mkdir(directory, 0755);
    auto name = LexicalPath::basename(file);
    auto path = LexicalPath::join(directory, name).string();
    // Never overwrite: name (1).ext, name (2).ext ...
    for (int i = 1; !Core::System::access(path, F_OK).is_error() && i < 1000; ++i) {
        LexicalPath p { name };
        auto numbered = p.extension().is_empty() ? ByteString::formatted("{} ({})", p.title(), i) : ByteString::formatted("{} ({}).{}", p.title(), i, p.extension());
        path = LexicalPath::join(directory, numbered).string();
    }
    async_answer_download_path(request_id, path);
}

void HubConnection::app_quit_for_signal()
{
    Bridge::post({ .kind = LB_EVENT_QUIT });
}

}
