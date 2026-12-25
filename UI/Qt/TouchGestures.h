/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Optional.h>
#include <AK/kmalloc.h>
#include <LibWebCommon/Page/EventResult.h>
#include <LibWebCommon/Page/InputEvent.h>
#include <LibWebView/ContextMenuRequest.h>

#include <QPointer>
#include <QHash>
#include <QList>
#include <QObject>
#include <QPointF>
#include <QTimer>

class QTouchEvent;

namespace Ladybird {

class PullToRefresh;
class WebContentView;

// What fingers on a touch screen do to a page: A tap clicks, a drag scrolls, two fingers zoom, and a finger held still
// opens a context menu, or selects text. A page that handles the touches itself, such as a map, keeps them.
class TouchGestures final : public QObject {
public:
    AK_ALLOC_WITH_KMALLOC;

    explicit TouchGestures(WebContentView&);

    void handle_touch_event(QTouchEvent&);
    // A drag that starts at the top of the page and goes on down reloads it.
    void page_is_pulled_past_its_top();
    // A finger that stops a page in motion is not there to hold anything, however long it rests.
    void landed_on_gliding_page();
    void did_finish_handling_mouse_event(Web::MouseEvent const&, Web::EventResult);

    // Whether the event lifts the finger of a tap, and not of a drag that the page kept for itself.
    bool is_release_of_tap(Web::MouseEvent const&) const;

    // Whether the request only told what is under a held finger, so that no menu opens for it yet.
    bool take_context_menu_request(WebView::ContextMenuRequest const&);
    // Where the menu opens, if not where it was asked for.
    Optional<QPointF> take_context_menu_position();

private:
    enum class State : u8 {
        Idle,
        // One finger is down, and has not moved.
        Pressing,
        // The finger moved, and the page has yet to say whether it keeps the drag.
        AskingPage,
        PageKeepsTouches,
        Scrolling,
        SwipingThroughHistory,
        Pinching,
        // The finger was held still. The context menu request tells what it is on.
        AskingWhatIsHeld,
        SelectingText,
        // Nothing more happens until all fingers are lifted.
        WaitingForLift,
    };

    struct Finger {
        QPointF position;
        i32 pointer_id { 0 };
    };

    void finger_pressed(int id, QPointF);
    void fingers_moved();
    void finger_lifted(int id);
    void cancel();

    void begin_scrolling();
    void end_history_swipe(QPointF);
    void scroll_to(QPointF);
    void end_scrolling(bool may_fling);
    void note_position_of_first_finger();
    QPointF velocity_of_first_finger() const;
    void begin_pinch();
    void update_pinch();
    void send_pinch_step();
    void finger_was_held();
    void cancel_touches_of_page();

    void send_touch(Web::MouseEvent::Type, Finger const&);
    void send_mouse(Web::MouseEvent::Type, QPointF, Web::UIEvents::MouseButton button, Web::UIEvents::MouseButton buttons, int click_count);
    void send_secondary_click(QPointF);
    void send_wheel(QPointF position, QPointF delta, Web::ScrollGesturePhase, QPointF lift_velocity = {});
    double distance_between_fingers() const;
    QPointF middle_of_fingers() const;

    WebContentView& m_view;
    State m_state { State::Idle };
    QHash<int, Finger> m_fingers;
    struct Sample {
        QPointF position;
        u64 time_in_ms { 0 };
    };
    // Where the first finger was lately, also while the page has yet to say whether it keeps the drag.
    QList<Sample> m_samples;
    u64 m_event_time_in_ms { 0 };
    Optional<u64> m_scroll_end_time_in_ms;
    int m_first_finger { 0 };
    // The other finger of a pinch.
    int m_second_finger { 0 };
    i32 m_next_pointer_id { 2 };
    i32 m_first_pointer_id { 0 };
    i32 m_last_tap_pointer_id { 0 };
    bool m_page_kept_press { false };
    // The finger landed as the page moved, or just after, so holding it still does nothing.
    bool m_finger_only_rests { false };
    // It rested for so long that lifting it is no tap either.
    bool m_finger_has_rested { false };
    QPointF m_press_position;
    QPointF m_scroll_position;
    Qt::Orientations m_scroll_axes;
    double m_pinch_distance { 0 };
    QPointF m_pinch_middle;
    bool m_pinch_has_zoomed { false };
    QPointF m_last_selection_position;
    Optional<QPointF> m_context_menu_position;
    enum class Pull : u8 {
        NotYet,
        Refused,
        Active,
    };
    Pull m_pull { Pull::NotYet };
    QPointer<PullToRefresh> m_pull_to_refresh;
    QTimer m_hold_timer;
    QTimer m_page_answer_timer;
    QTimer m_pinch_timer;
};

}
