/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <UI/Qt/PhoneMode.h>
#include <UI/Qt/PullToRefresh.h>
#include <UI/Qt/TouchGestures.h>
#include <UI/Qt/WebContentView.h>

#include <QTouchEvent>
#include <cmath>

namespace Ladybird {

// Distances are in logical pixels.
static constexpr double DRAG_START_DISTANCE = 9;
// A drag this much longer one way than the other scrolls that way only.
static constexpr double AXIS_LOCK_RATIO = 1.7;
static constexpr int HOLD_TIME_IN_MS = 450;
// A finger back on the page this soon after it scrolled still belongs to the scrolling, and holds nothing.
static constexpr u64 SCROLL_IS_RECENT_FOR_MS = 300;
// A page that is too busy to say whether it keeps a drag scrolls after this long.
static constexpr int PAGE_ANSWER_TIMEOUT_IN_MS = 120;
// A drag from the left or right edge of the page goes back or forward.
static constexpr double HISTORY_SWIPE_EDGE_WIDTH = 18;
static constexpr double HISTORY_SWIPE_DISTANCE = 90;

// A drag that scrolled the page to its top first does not go on to reload it.
static constexpr double PULL_STARTS_WITHIN = 80;

static constexpr int PINCH_STEP_INTERVAL_IN_MS = 6;

// How fast a finger was as it lifted is told from where it was this long before.
static constexpr u64 VELOCITY_WINDOW_IN_MS = 60;
// A finger at rest is not reported, so one that was not heard of for this long had stopped.
static constexpr u64 FINGER_STOPPED_AFTER_MS = 50;

static double length(QPointF point)
{
    return std::hypot(point.x(), point.y());
}

TouchGestures::TouchGestures(WebContentView& view)
    : QObject(&view)
    , m_view(view)
{
    m_hold_timer.setSingleShot(true);
    m_hold_timer.setInterval(HOLD_TIME_IN_MS);
    connect(&m_hold_timer, &QTimer::timeout, this, [this] { finger_was_held(); });
    m_pinch_timer.setSingleShot(true);
    m_pinch_timer.setTimerType(Qt::PreciseTimer);
    m_pinch_timer.setInterval(PINCH_STEP_INTERVAL_IN_MS);
    connect(&m_pinch_timer, &QTimer::timeout, this, [this] { send_pinch_step(); });
    m_page_answer_timer.setSingleShot(true);
    m_page_answer_timer.setInterval(PAGE_ANSWER_TIMEOUT_IN_MS);
    connect(&m_page_answer_timer, &QTimer::timeout, this, [this] {
        if (m_state == State::AskingPage)
            begin_scrolling();
    });
}

void TouchGestures::handle_touch_event(QTouchEvent& event)
{
    if (event.type() == QEvent::TouchCancel) {
        cancel();
        return;
    }
    // NB: A sequence whose end never arrived must not leave fingers behind.
    if (event.type() == QEvent::TouchBegin && !m_fingers.isEmpty())
        cancel();

    m_event_time_in_ms = event.timestamp();
    bool moved = false;
    for (auto const& point : event.points()) {
        if (point.state() == QEventPoint::State::Pressed) {
            finger_pressed(point.id(), point.position());
        } else if (point.state() == QEventPoint::State::Updated) {
            if (auto finger = m_fingers.find(point.id()); finger != m_fingers.end()) {
                finger->position = point.position();
                moved = true;
            }
        }
    }
    if (moved) {
        note_position_of_first_finger();
        fingers_moved();
    }
    for (auto const& point : event.points()) {
        if (point.state() == QEventPoint::State::Released) {
            if (auto finger = m_fingers.find(point.id()); finger != m_fingers.end()) {
                // NB: A finger lifts where it was last. Only one that moved up to the end says anything new.
                if (finger->position != point.position()) {
                    finger->position = point.position();
                    note_position_of_first_finger();
                }
            }
            finger_lifted(point.id());
        }
    }
    if (event.type() == QEvent::TouchEnd) {
        m_fingers.clear();
        m_state = State::Idle;
    }
}

void TouchGestures::finger_pressed(int id, QPointF position)
{
    // NB: Every touch has a pointer id of its own, as in other browsers, which also tells which touch an answer of the
    //     page is about. 1 is the mouse.
    Finger finger { position, m_next_pointer_id++ };
    if (m_next_pointer_id < 0)
        m_next_pointer_id = 2;
    m_fingers.insert(id, finger);

    if (m_fingers.size() == 1) {
        m_first_finger = id;
        m_first_pointer_id = finger.pointer_id;
        m_press_position = position;
        m_page_kept_press = false;
        m_samples.clear();
        note_position_of_first_finger();
        m_context_menu_position = {};
        m_state = State::Pressing;
        m_finger_only_rests = m_scroll_end_time_in_ms.has_value() && m_event_time_in_ms - *m_scroll_end_time_in_ms <= SCROLL_IS_RECENT_FOR_MS;
        m_finger_has_rested = false;
        m_hold_timer.start();
        send_touch(Web::MouseEvent::Type::MouseDown, finger);
        return;
    }

    if (m_state == State::PageKeepsTouches || ((m_state == State::Pressing || m_state == State::AskingPage) && m_page_kept_press)) {
        m_hold_timer.stop();
        m_page_answer_timer.stop();
        m_state = State::PageKeepsTouches;
        send_touch(Web::MouseEvent::Type::MouseDown, finger);
        return;
    }

    if (m_fingers.size() != 2)
        return;
    if (m_state == State::Scrolling)
        end_scrolling(false);
    else if (m_state == State::Pressing || m_state == State::AskingPage)
        cancel_touches_of_page();
    else
        return;
    m_second_finger = id;
    begin_pinch();
}

void TouchGestures::fingers_moved()
{
    auto const finger = m_fingers.value(m_first_finger);
    switch (m_state) {
    case State::Pressing:
        if (length(finger.position - m_press_position) < DRAG_START_DISTANCE)
            return;
        m_hold_timer.stop();
        m_scroll_position = finger.position;
        send_touch(Web::MouseEvent::Type::MouseMove, finger);
        if (m_page_kept_press) {
            m_state = State::PageKeepsTouches;
            return;
        }
        m_state = State::AskingPage;
        m_page_answer_timer.start();
        return;
    case State::PageKeepsTouches:
        for (auto const& each : std::as_const(m_fingers))
            send_touch(Web::MouseEvent::Type::MouseMove, each);
        return;
    case State::Scrolling:
        scroll_to(finger.position);
        return;
    case State::Pinching:
        update_pinch();
        return;
    case State::SelectingText:
        if (finger.position != m_last_selection_position) {
            m_last_selection_position = finger.position;
            send_mouse(Web::MouseEvent::Type::MouseMove, finger.position, Web::UIEvents::MouseButton::None, Web::UIEvents::MouseButton::Primary, 0);
        }
        return;
    case State::Idle:
    case State::AskingPage:
    case State::SwipingThroughHistory:
    case State::AskingWhatIsHeld:
    case State::WaitingForLift:
        return;
    }
}

void TouchGestures::finger_lifted(int id)
{
    auto iterator = m_fingers.find(id);
    if (iterator == m_fingers.end())
        return;
    auto finger = *iterator;
    if (m_state == State::Pinching)
        send_pinch_step();
    m_fingers.erase(iterator);
    // These are up to the first finger alone.
    if (id != m_first_finger && (m_state == State::SwipingThroughHistory || m_state == State::SelectingText))
        return;

    switch (m_state) {
    case State::Pressing:
        m_hold_timer.stop();
        if (m_finger_has_rested)
            break;
        m_last_tap_pointer_id = finger.pointer_id;
        send_touch(Web::MouseEvent::Type::MouseUp, finger);
        m_view.setFocus(Qt::MouseFocusReason);
        break;
    case State::PageKeepsTouches:
        send_touch(Web::MouseEvent::Type::MouseUp, finger);
        if (!m_fingers.isEmpty())
            return;
        break;
    case State::AskingPage:
        // A flick can be over before the page answers.
        m_fingers.insert(id, finger);
        begin_scrolling();
        m_fingers.remove(id);
        if (m_state == State::Scrolling)
            end_scrolling(true);
        else
            end_history_swipe(finger.position);
        break;
    case State::Scrolling:
        end_scrolling(true);
        break;
    case State::SwipingThroughHistory:
        end_history_swipe(finger.position);
        break;
    case State::SelectingText:
        // NB: The release of a press is a click to the page, which the user did not ask for, so the press is canceled.
        send_mouse(Web::MouseEvent::Type::MouseCancel, finger.position, Web::UIEvents::MouseButton::None, Web::UIEvents::MouseButton::None, 0);
        m_context_menu_position = finger.position;
        // The word first held is selected for sure, so the menu there is about the selection.
        send_secondary_click(m_press_position);
        break;
    case State::Pinching:
    case State::Idle:
    case State::AskingWhatIsHeld:
    case State::WaitingForLift:
        break;
    }
    m_state = m_fingers.isEmpty() ? State::Idle : State::WaitingForLift;
}

void TouchGestures::cancel()
{
    m_hold_timer.stop();
    if (m_state == State::Pressing || m_state == State::AskingPage || m_state == State::PageKeepsTouches)
        cancel_touches_of_page();
    else if (m_state == State::Scrolling)
        end_scrolling(false);
    else if (m_state == State::SelectingText)
        send_mouse(Web::MouseEvent::Type::MouseCancel, m_last_selection_position, Web::UIEvents::MouseButton::None, Web::UIEvents::MouseButton::None, 0);
    m_fingers.clear();
    m_state = State::Idle;
}

void TouchGestures::cancel_touches_of_page()
{
    m_hold_timer.stop();
    m_page_answer_timer.stop();
    for (auto const& finger : std::as_const(m_fingers)) {
        if (m_state == State::PageKeepsTouches || finger.pointer_id == m_first_pointer_id)
            send_touch(Web::MouseEvent::Type::MouseCancel, finger);
    }
}

void TouchGestures::did_finish_handling_mouse_event(Web::MouseEvent const& event, Web::EventResult result)
{
    auto const* pointer = event.pointer_data.ptr();
    if (!pointer || pointer->pointer_id != m_first_pointer_id)
        return;
    if (event.type == Web::MouseEvent::Type::MouseDown) {
        m_page_kept_press = result == Web::EventResult::Cancelled;
        return;
    }
    if (event.type != Web::MouseEvent::Type::MouseMove || m_state != State::AskingPage)
        return;
    if (result == Web::EventResult::Cancelled || m_page_kept_press) {
        m_page_answer_timer.stop();
        m_state = State::PageKeepsTouches;
        fingers_moved();
        return;
    }
    begin_scrolling();
}

void TouchGestures::begin_scrolling()
{
    cancel_touches_of_page();
    auto position = m_fingers.value(m_first_finger).position;
    auto moved = position - m_press_position;
    auto horizontal = std::abs(moved.x());
    auto vertical = std::abs(moved.y());

    auto starts_at_edge = m_press_position.x() < HISTORY_SWIPE_EDGE_WIDTH || m_press_position.x() > m_view.width() - HISTORY_SWIPE_EDGE_WIDTH;
    if (starts_at_edge && horizontal > vertical * AXIS_LOCK_RATIO) {
        m_state = State::SwipingThroughHistory;
        return;
    }

    m_scroll_axes = Qt::Horizontal | Qt::Vertical;
    if (vertical > horizontal * AXIS_LOCK_RATIO)
        m_scroll_axes = Qt::Vertical;
    else if (horizontal > vertical * AXIS_LOCK_RATIO)
        m_scroll_axes = Qt::Horizontal;
    m_state = State::Scrolling;
    m_pull = m_scroll_axes == Qt::Vertical && moved.y() > 0 && is_on_phone() ? Pull::NotYet : Pull::Refused;
    scroll_to(position);
}

void TouchGestures::end_history_swipe(QPointF position)
{
    auto distance = position.x() - m_press_position.x();
    if (std::abs(distance) >= HISTORY_SWIPE_DISTANCE && (distance > 0) == (m_press_position.x() < m_view.width() / 2.0))
        m_view.traverse_the_history_by_delta(distance > 0 ? -1 : 1);
}

void TouchGestures::scroll_to(QPointF position)
{
    auto delta = m_scroll_position - position;
    if (!m_scroll_axes.testFlag(Qt::Horizontal))
        delta.setX(0);
    if (!m_scroll_axes.testFlag(Qt::Vertical))
        delta.setY(0);
    m_scroll_position = position;
    if (m_pull == Pull::Active && m_pull_to_refresh)
        m_pull_to_refresh->pull_to(position.y() - m_press_position.y());
    if (!delta.isNull())
        send_wheel(position, delta, Web::ScrollGesturePhase::Ongoing);
}

void TouchGestures::page_is_pulled_past_its_top()
{
    if (m_state != State::Scrolling || m_pull != Pull::NotYet)
        return;
    auto distance = m_scroll_position.y() - m_press_position.y();
    if (distance > PULL_STARTS_WITHIN) {
        m_pull = Pull::Refused;
        return;
    }
    m_pull = Pull::Active;
    if (!m_pull_to_refresh)
        m_pull_to_refresh = new PullToRefresh(m_view);
    m_pull_to_refresh->pull_to(distance);
}

void TouchGestures::landed_on_gliding_page()
{
    m_finger_only_rests = true;
}

void TouchGestures::end_scrolling(bool may_fling)
{
    m_scroll_end_time_in_ms = m_event_time_in_ms;
    if (exchange(m_pull, Pull::Refused) == Pull::Active && m_pull_to_refresh)
        m_pull_to_refresh->release(may_fling);
    QPointF velocity;
    if (may_fling) {
        velocity = -velocity_of_first_finger();
        if (!m_scroll_axes.testFlag(Qt::Horizontal))
            velocity.setX(0);
        if (!m_scroll_axes.testFlag(Qt::Vertical))
            velocity.setY(0);
    }
    send_wheel(m_scroll_position, {}, Web::ScrollGesturePhase::Ended, velocity);
}

void TouchGestures::note_position_of_first_finger()
{
    auto finger = m_fingers.constFind(m_first_finger);
    if (finger == m_fingers.constEnd())
        return;
    while (m_samples.size() > 1 && m_event_time_in_ms - m_samples[1].time_in_ms > VELOCITY_WINDOW_IN_MS)
        m_samples.removeFirst();
    m_samples.append({ finger->position, m_event_time_in_ms });
}

// In logical pixels per second, from a straight line fitted to where the finger was, so that one late report of the
// touch screen does not change it much.
QPointF TouchGestures::velocity_of_first_finger() const
{
    if (m_samples.size() < 2 || m_event_time_in_ms - m_samples.last().time_in_ms > FINGER_STOPPED_AFTER_MS)
        return {};
    auto const& last = m_samples.last();
    double count = 0;
    double sum_t = 0;
    double sum_tt = 0;
    QPointF sum_p;
    QPointF sum_tp;
    for (auto const& sample : m_samples) {
        // NB: The oldest sample can be from before a pause.
        if (last.time_in_ms - sample.time_in_ms > VELOCITY_WINDOW_IN_MS)
            continue;
        auto t = -static_cast<double>(last.time_in_ms - sample.time_in_ms) / 1000;
        auto p = sample.position - last.position;
        count += 1;
        sum_t += t;
        sum_tt += t * t;
        sum_p += p;
        sum_tp += p * t;
    }
    auto determinant = count * sum_tt - sum_t * sum_t;
    if (count < 2 || determinant <= 0)
        return {};
    return (sum_tp * count - sum_p * sum_t) / determinant;
}

double TouchGestures::distance_between_fingers() const
{
    return length(m_fingers.value(m_first_finger).position - m_fingers.value(m_second_finger).position);
}

QPointF TouchGestures::middle_of_fingers() const
{
    return (m_fingers.value(m_first_finger).position + m_fingers.value(m_second_finger).position) / 2;
}

void TouchGestures::begin_pinch()
{
    m_state = State::Pinching;
    m_pinch_distance = distance_between_fingers();
    m_pinch_middle = middle_of_fingers();
    m_pinch_has_zoomed = false;
}

// A touch screen reports each finger by itself and more often than the screen shows frames, so the steps of a pinch are
// gathered for about a frame.
void TouchGestures::update_pinch()
{
    if (!m_pinch_timer.isActive())
        m_pinch_timer.start();
}

void TouchGestures::send_pinch_step()
{
    m_pinch_timer.stop();
    if (m_state != State::Pinching || m_fingers.size() < 2)
        return;
    auto distance = distance_between_fingers();
    auto middle = middle_of_fingers();
    if (distance < 1 || m_pinch_distance < 1 || (distance == m_pinch_distance && middle == m_pinch_middle))
        return;

    auto position = m_pinch_middle * m_view.device_pixel_ratio();
    auto pan = (middle - m_pinch_middle) * m_view.device_pixel_ratio();
    Web::PinchEvent event;
    event.position = { position.x(), position.y() };
    event.scale_delta = distance / m_pinch_distance - 1;
    event.pan_x = pan.x();
    event.pan_y = pan.y();
    event.continues_gesture = exchange(m_pinch_has_zoomed, true);
    m_pinch_distance = distance;
    m_pinch_middle = middle;
    m_view.enqueue_input_event(AK::move(event));
}

bool TouchGestures::is_release_of_tap(Web::MouseEvent const& event) const
{
    auto const* pointer = event.pointer_data.ptr();
    return pointer && event.type == Web::MouseEvent::Type::MouseUp && pointer->pointer_id == m_last_tap_pointer_id;
}

void TouchGestures::finger_was_held()
{
    if (m_state != State::Pressing)
        return;
    if (m_page_kept_press) {
        m_state = State::PageKeepsTouches;
        return;
    }
    cancel_touches_of_page();
    // NB: It can still go on to drag the page.
    if (m_finger_only_rests) {
        m_finger_has_rested = true;
        return;
    }
    m_view.setFocus(Qt::MouseFocusReason);
    m_state = State::AskingWhatIsHeld;
    send_secondary_click(m_press_position);
}

bool TouchGestures::take_context_menu_request(WebView::ContextMenuRequest const& request)
{
    if (m_state != State::AskingWhatIsHeld)
        return false;

    // A link, an image or a video has a menu of its own, as does text that is already selected.
    if (request.kind != WebView::ContextMenuKind::Page || request.selected_text.has_value()) {
        m_state = State::WaitingForLift;
        return false;
    }

    // Anything else is text to select, if there is any there: the press of a double click selects the word, and the
    // finger extends the selection by words for as long as it stays down. The menu opens when it is lifted.
    m_state = State::SelectingText;
    m_last_selection_position = m_press_position;
    send_mouse(Web::MouseEvent::Type::MouseDown, m_press_position, Web::UIEvents::MouseButton::Primary, Web::UIEvents::MouseButton::Primary, 2);
    return true;
}

Optional<QPointF> TouchGestures::take_context_menu_position()
{
    return exchange(m_context_menu_position, {});
}

void TouchGestures::send_touch(Web::MouseEvent::Type type, Finger const& finger)
{
    auto position = finger.position * m_view.device_pixel_ratio();
    auto screen_position = m_view.mapToGlobal(finger.position) * m_view.device_pixel_ratio();
    Web::MouseEvent event;
    event.type = type;
    event.position = { position.x(), position.y() };
    event.screen_position = { screen_position.x(), screen_position.y() };
    if (first_is_one_of(type, Web::MouseEvent::Type::MouseDown, Web::MouseEvent::Type::MouseUp)) {
        event.button = Web::UIEvents::MouseButton::Primary;
        event.click_count = 1;
    }
    if (first_is_one_of(type, Web::MouseEvent::Type::MouseDown, Web::MouseEvent::Type::MouseMove))
        event.buttons = Web::UIEvents::MouseButton::Primary;

    Web::PointerProperties properties;
    properties.pointer_id = finger.pointer_id;
    properties.pointer_type = Web::PointerType::Touch;
    properties.width = 20;
    properties.height = 20;
    properties.pressure = type == Web::MouseEvent::Type::MouseUp ? 0 : 0.5;
    event.pointer_data = Web::PointerInputData(properties);
    m_view.enqueue_input_event(AK::move(event));
}

void TouchGestures::send_mouse(Web::MouseEvent::Type type, QPointF position, Web::UIEvents::MouseButton button, Web::UIEvents::MouseButton buttons, int click_count)
{
    auto screen_position = m_view.mapToGlobal(position) * m_view.device_pixel_ratio();
    position *= m_view.device_pixel_ratio();
    Web::MouseEvent event;
    event.type = type;
    event.position = { position.x(), position.y() };
    event.screen_position = { screen_position.x(), screen_position.y() };
    event.button = button;
    event.buttons = buttons;
    event.click_count = click_count;
    m_view.enqueue_input_event(AK::move(event));
}

void TouchGestures::send_secondary_click(QPointF position)
{
    send_mouse(Web::MouseEvent::Type::MouseMove, position, Web::UIEvents::MouseButton::None, Web::UIEvents::MouseButton::None, 0);
    send_mouse(Web::MouseEvent::Type::MouseDown, position, Web::UIEvents::MouseButton::Secondary, Web::UIEvents::MouseButton::Secondary, 1);
    send_mouse(Web::MouseEvent::Type::MouseUp, position, Web::UIEvents::MouseButton::Secondary, Web::UIEvents::MouseButton::None, 1);
}

void TouchGestures::send_wheel(QPointF position, QPointF delta, Web::ScrollGesturePhase phase, QPointF lift_velocity)
{
    auto screen_position = m_view.mapToGlobal(position) * m_view.device_pixel_ratio();
    position *= m_view.device_pixel_ratio();
    Web::MouseEvent event;
    event.type = Web::MouseEvent::Type::MouseWheel;
    event.position = { position.x(), position.y() };
    event.screen_position = { screen_position.x(), screen_position.y() };
    event.wheel_delta_x = delta.x();
    event.wheel_delta_y = delta.y();
    event.wheel_tick_120ths_x = Web::wheel_tick_120ths_from_pixel_delta(delta.x(), Web::WheelDeltaPrecision::Precise);
    event.wheel_tick_120ths_y = Web::wheel_tick_120ths_from_pixel_delta(delta.y(), Web::WheelDeltaPrecision::Precise);
    event.wheel_delta_precision = Web::WheelDeltaPrecision::Precise;
    event.scroll_gesture_phase = phase;
    event.touch_scroll_velocity = Gfx::FloatPoint { static_cast<float>(lift_velocity.x()), static_cast<float>(lift_velocity.y()) };
    m_view.enqueue_input_event(AK::move(event));
}

}
