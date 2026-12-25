/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Function.h>
#include <AK/OwnPtr.h>
#include <AK/Vector.h>
#include <AK/kmalloc.h>
#include <LibURL/URL.h>

#include <QFileSystemWatcher>
#include <QPixmap>
#include <QPointer>
#include <QStringList>
#include <QWidget>

namespace Ladybird {

class BrowserWindow;
class Tab;

// The browser as an app made of a few sites, such as kite's Social Hub. The file that LADYBIRD_SITE_APP names says which:
//
//     id = kite-social                    the desktop file that the window belongs to
//     [site]
//     name = Mastodon
//     url = https://mastodon.social/
//     hosts = mastodon.social             separated by spaces; subdomains count
//     icon = /path/of/a.png               only its alpha is used
//
// On a phone's screen, a row with the sites takes the place of the address field and of the browser's buttons. Each site
// has a tab that stays where it was left. A page of another host shows the address field, so that one can tell where one
// is. The file is read again when it changes. On a monitor the browser looks as it always does.
class SiteApp final : public QObject {
    Q_OBJECT

public:
    AK_ALLOC_WITH_KMALLOC;

    struct Site {
        QString name;
        URL::URL url;
        QStringList hosts;
        QPixmap icon;
        QPointer<Tab> tab;
    };

    // Null for the browser as it always is.
    static SiteApp* the_if_any();

    QString const& desktop_id() const { return m_desktop_id; }
    Vector<Site> const& sites() const { return m_sites; }

    // The window that opened first. Popups come and go.
    void set_window(BrowserWindow&);
    // The tab, with this address, is that of its site from now on.
    void adopt(Tab&, URL::URL const&);
    void open_site(size_t index);
    void open_url(URL::URL const&);
    // Back in the page's history. Without any, a tab that a link opened closes.
    void go_back(BrowserWindow&);
    static bool can_go_back(BrowserWindow const&);

    bool shows_address_of(Tab const*) const;
    Optional<size_t> site_shown_in(BrowserWindow const&) const;

    void for_each_window_changed() { emit changed(); }

signals:
    // The sites, or what the windows show.
    void changed();

private:
    explicit SiteApp(QString path);

    void read();
    bool is_site_tab(Tab const&) const;
    Optional<size_t> site_with(URL::URL const&) const;

    QString m_path;
    QString m_desktop_id;
    Vector<Site> m_sites;
    QPointer<QWidget> m_window;
    QFileSystemWatcher m_watcher;
};

// The row of sites.
class SiteBar final : public QWidget {
    Q_OBJECT

public:
    AK_ALLOC_WITH_KMALLOC;

    explicit SiteBar(QWidget* parent);

    // Gets the bar, which the menu opens above.
    Function<void(QWidget&)> on_menu;

private:
    virtual void paintEvent(QPaintEvent*) override;
    virtual void mousePressEvent(QMouseEvent*) override;
    virtual void mouseMoveEvent(QMouseEvent*) override;
    virtual void mouseReleaseEvent(QMouseEvent*) override;
    virtual void showEvent(QShowEvent*) override;
    virtual bool eventFilter(QObject*, QEvent*) override;

    static constexpr int BACK = -1;
    static constexpr int MENU = -2;

    bool shows_back() const;
    int site_width() const;
    int largest_offset() const;
    QRect strip() const;
    Optional<int> item_at(QPoint) const;
    void reveal_shown_site();
    void fit_to_window();

    int m_offset { 0 };
    int m_offset_at_press { 0 };
    QPoint m_press_position;
    Optional<int> m_pressed;
    bool m_is_scrolling { false };
    Optional<size_t> m_revealed;
};

}
