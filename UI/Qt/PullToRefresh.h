/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/kmalloc.h>
#include <QElapsedTimer>
#include <QTimer>
#include <QWidget>

namespace Ladybird {

class WebContentView;

// The disc that comes down from the top of a page on a phone as a finger pulls the page past its top. Letting go of it far
// enough down reloads the page, and the disc turns until that is done.
class PullToRefresh final : public QWidget {
public:
    AK_ALLOC_WITH_KMALLOC;

    explicit PullToRefresh(WebContentView&);

    // How far the finger is below where it went down, in logical pixels.
    void pull_to(double distance);
    void release(bool may_reload);

private:
    enum class State : u8 {
        Hidden,
        Pulled,
        Reloading,
        GoingAway,
    };

    void advance();
    void place();

    virtual void paintEvent(QPaintEvent*) override;

    WebContentView& m_view;
    State m_state { State::Hidden };
    // Of the way to where letting go reloads the page.
    double m_progress { 0 };
    double m_opacity { 1 };
    double m_turn { 0 };
    QElapsedTimer m_since_state_change;
    QTimer m_animation_timer;
};

}
