/*
 * Copyright (c) 2026, the Ladybird Mobile contributors
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/HashMap.h>
#include <AK/HashTable.h>
#include <Hub/HubClientEndpoint.h>
#include <Hub/HubServerEndpoint.h>
#include <LibGfx/SharedImageBuffer.h>
#include <LibIPC/ConnectionToServer.h>

namespace Ladybird {

// The phone UI's end of the connection to the Hub. It keeps, for each view, the images the Compositor presents the
// page's frames in, and turns what the Hub reports into bridge events (see LadybirdBridge.h).
class HubConnection final
    : public IPC::ConnectionToServer<HubClientEndpoint, HubServerEndpoint>
    , public HubClientEndpoint {
    C_OBJECT_ABSTRACT(HubConnection)

public:
    explicit HubConnection(NonnullOwnPtr<IPC::Transport>);
    virtual ~HubConnection() override;

    static HubConnection* the_if_connected();

    void did_initialize();
    void did_create_view(u64 view_id, Hub::ViewState);
    // Debugging: ask each view for its page dumps (DOM, layout); they are written to /tmp/kite-browser-dump.txt.
    void request_page_dumps();
    // Debugging: save a screenshot of what each view shows (to ~/Downloads, as screenshot-<date>.png).
    void request_screenshots();

private:
    struct View {
        AK_ALLOC_WITH_KMALLOC;

        u64 page_id { 0 };
        HashMap<i32, NonnullOwnPtr<Gfx::SharedImageBuffer>> images;
        i32 front_bitmap_id { -1 };
        Gfx::IntSize presented_size;
        // The images the UI has been given a frame of, and so hands back itself.
        HashTable<i32> given_to_ui;
        Hub::ViewState state;
    };

    View* find_view(u64 view_id);
    void import_images(u64 view_id, View&, Vector<i32> const& bitmap_ids, Vector<Gfx::SharedImage>&);
    void report_state(u64 view_id, Hub::ViewState const& old_state, Hub::ViewState const& new_state);
    void report_text_input(u64 view_id, View const&);

    bool m_did_initialize { false };
    HashMap<u64, NonnullOwnPtr<View>> m_views;

    virtual void die() override;

    // ^HubClientEndpoint: every message (generated), so that the endpoint stays complete as the protocol grows.
#include <UI/Wayland/HubClientOverrides.h>
};

}
