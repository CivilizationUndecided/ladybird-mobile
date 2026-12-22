/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Function.h>
#include <AK/kmalloc.h>

#include <QWidget>

class QAction;

namespace Ladybird {

class PhoneBarButton;

// The row of buttons at the bottom of a window on a phone, below the address field, where a thumb reaches: back, bookmark,
// new tab, the tabs, and the menu. Sliding along it goes to the next or the previous tab.
class PhoneBar final : public QWidget {
    Q_OBJECT

public:
    AK_ALLOC_WITH_KMALLOC;

    static constexpr int HEIGHT = 48;
    // The strip at the bottom of the screen with the line to swipe up from, which the phone's shell draws over the window.
    static constexpr int HOME_STRIP_HEIGHT = 20;

    PhoneBar(QAction& back_action, QWidget* parent);

    void set_tab_count(int);

    enum class BookmarkState : u8 {
        NoPage,
        NotBookmarked,
        Bookmarked,
    };
    void set_bookmark_state(BookmarkState);

    QWidget& tabs_button() const;
    QWidget& bookmark_button() const;

    // Any button is pressed.
    Function<void()> on_press;
    // Each gets the button, which its menu opens above.
    Function<void(QWidget&)> on_back_held;
    Function<void(QWidget&)> on_bookmarks;
    Function<void()> on_bookmarks_held;
    Function<void()> on_new_tab;
    Function<void(QWidget&)> on_new_tab_held;
    Function<void()> on_tabs;
    Function<void(QWidget&)> on_tabs_held;
    Function<void(QWidget&)> on_menu;
    // -1 for the previous tab, and 1 for the next.
    Function<void(int)> on_slide;

private:
    virtual void paintEvent(QPaintEvent*) override;
    virtual void showEvent(QShowEvent*) override;
    virtual bool eventFilter(QObject*, QEvent*) override;

    void fit_to_window();

    PhoneBarButton* m_bookmark_button { nullptr };
    PhoneBarButton* m_tabs_button { nullptr };
};

}
