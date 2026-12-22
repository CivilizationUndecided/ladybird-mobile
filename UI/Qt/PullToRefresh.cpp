/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <UI/Qt/PullToRefresh.h>
#include <UI/Qt/Theme.h>
#include <UI/Qt/WebContentView.h>

#include <QPainter>
#include <QPainterPath>
#include <cmath>

namespace Ladybird {

// Distances are in logical pixels.
static constexpr double RELOAD_DISTANCE = 130;
static constexpr int DISC_SIZE = 40;
static constexpr int SHADOW_MARGIN = 6;
// Where the disc turns while the page reloads.
static constexpr double RESTING_TOP = 28;
static constexpr double ARC_RADIUS = 9;

static constexpr int FRAME_INTERVAL_IN_MS = 16;
static constexpr double DEGREES_PER_FRAME = 7;
// A reload can be over before anyone sees that it happened, and one of a page that never finishes is no news.
static constexpr int SHORTEST_RELOAD_IN_MS = 600;
static constexpr int LONGEST_RELOAD_IN_MS = 10'000;
static constexpr int GOING_AWAY_IN_MS = 160;

PullToRefresh::PullToRefresh(WebContentView& view)
    : QWidget(view.window())
    , m_view(view)
{
    setAttribute(Qt::WA_TransparentForMouseEvents);
    setFixedSize(DISC_SIZE + (2 * SHADOW_MARGIN), DISC_SIZE + (2 * SHADOW_MARGIN));
    hide();
    m_animation_timer.setInterval(FRAME_INTERVAL_IN_MS);
    m_animation_timer.setTimerType(Qt::PreciseTimer);
    connect(&m_animation_timer, &QTimer::timeout, this, [this] { advance(); });
    // NB: The disc belongs to the window, which outlives the views of its tabs.
    connect(&view, &QObject::destroyed, this, &QObject::deleteLater);
}

void PullToRefresh::pull_to(double distance)
{
    if (m_state == State::Reloading)
        return;
    m_animation_timer.stop();
    m_state = State::Pulled;
    m_opacity = 1;
    m_progress = max(0.0, distance / RELOAD_DISTANCE);
    m_turn = 0;
    if (parentWidget() != m_view.window())
        setParent(m_view.window());
    place();
    if (isHidden()) {
        m_view.add_floating_surface(*this);
        show();
        raise();
    }
    update();
}

void PullToRefresh::release(bool may_reload)
{
    if (m_state != State::Pulled)
        return;
    m_since_state_change.start();
    m_animation_timer.start();
    if (may_reload && m_progress >= 1) {
        m_state = State::Reloading;
        m_view.reload();
    } else {
        m_state = State::GoingAway;
    }
}

void PullToRefresh::advance()
{
    auto elapsed = m_since_state_change.elapsed();
    if (m_state == State::Reloading) {
        m_turn = std::fmod(m_turn + DEGREES_PER_FRAME, 360);
        m_progress += (1 - m_progress) * 0.25;
        if ((elapsed > SHORTEST_RELOAD_IN_MS && !m_view.is_loading()) || elapsed > LONGEST_RELOAD_IN_MS || !m_view.isVisible()) {
            m_state = State::GoingAway;
            m_since_state_change.start();
        }
    } else if (m_state == State::GoingAway) {
        m_opacity = 1 - (static_cast<double>(elapsed) / GOING_AWAY_IN_MS);
        if (m_opacity <= 0) {
            m_state = State::Hidden;
            m_animation_timer.stop();
            hide();
            m_view.remove_floating_surface(*this);
            return;
        }
    }
    place();
    update();
}

void PullToRefresh::place()
{
    // Past where letting go reloads, the disc follows the finger less and less.
    auto way = m_progress <= 1 ? m_progress : 1 + (0.6 * (1 - std::exp(1 - m_progress)));
    auto top = -DISC_SIZE + (way * (RESTING_TOP + DISC_SIZE));
    auto origin = m_view.mapTo(m_view.window(), QPoint((m_view.width() - width()) / 2, 0));
    move(origin.x(), origin.y() + qRound(top) - SHADOW_MARGIN);
}

void PullToRefresh::paintEvent(QPaintEvent*)
{
    auto const& chrome = Theme::chrome(Theme::chrome_palette(*this));
    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing);
    painter.setOpacity(m_opacity);

    auto disc = QRectF(rect()).adjusted(SHADOW_MARGIN, SHADOW_MARGIN, -SHADOW_MARGIN, -SHADOW_MARGIN);
    painter.setPen(Qt::NoPen);
    for (int spread = SHADOW_MARGIN; spread > 0; --spread) {
        painter.setBrush(QColor(0, 0, 0, 7));
        painter.drawEllipse(disc.adjusted(-spread, 1 - spread, spread, 1 + spread));
    }
    painter.setBrush(chrome.toolbar);
    painter.drawEllipse(disc);

    auto reloads = m_state == State::Reloading || m_progress >= 1;
    auto color = reloads ? palette().color(QPalette::Highlight) : palette().color(QPalette::WindowText);
    if (!reloads)
        color.setAlphaF(static_cast<float>(0.35 + (0.4 * m_progress)));
    painter.translate(disc.center());
    painter.rotate(m_turn + (min(m_progress, 1.3) * 180) - 90);
    painter.setPen(QPen(color, 2.4, Qt::SolidLine, Qt::RoundCap));
    painter.setBrush(Qt::NoBrush);
    auto sweep = 290 * min(m_progress, 1.0);
    QRectF circle(-ARC_RADIUS, -ARC_RADIUS, 2 * ARC_RADIUS, 2 * ARC_RADIUS);
    painter.drawArc(circle, 0, -qRound(sweep * 16));

    // The head of the arrow, at the end of the arc.
    painter.rotate(sweep);
    painter.setPen(Qt::NoPen);
    painter.setBrush(color);
    auto size = 5 * min(m_progress, 1.0);
    painter.drawPolygon(QPolygonF { QPointF(ARC_RADIUS - size, 0), QPointF(ARC_RADIUS + size, 0), QPointF(ARC_RADIUS, size * 1.2) });
}

}
