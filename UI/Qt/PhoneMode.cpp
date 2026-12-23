/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <UI/Qt/Application.h>
#include <UI/Qt/BrowserWindow.h>
#include <UI/Qt/PhoneMode.h>
#include <UI/Qt/SystemAppearance.h>

#include <QApplication>
#include <QEvent>
#include <QMenu>
#include <QPointer>
#include <QTimer>
#include <QWindow>

namespace Ladybird {

static bool& on_phone()
{
    static bool on_phone = qEnvironmentVariable("LADYBIRD_MOBILE") == QStringLiteral("1");
    return on_phone;
}

bool is_on_phone()
{
    return on_phone();
}

static void set_on_phone(bool value)
{
    if (on_phone() == value)
        return;
    on_phone() = value;

    // Pages hear of it from the Hub.
    Application::the().phone_mode_changed();
    SystemAppearance::the().follow_monitor_desktop();

    for (auto* widget : QApplication::allWidgets()) {
        if (auto* window = qobject_cast<BrowserWindow*>(widget))
            window->phone_mode_changed();
        // A menu that was open before remembers the height of its rows until its style changes.
        if (qobject_cast<QMenu*>(widget)) {
            QEvent style_change { QEvent::StyleChange };
            QCoreApplication::sendEvent(widget, &style_change);
        }
    }
}

// Looks at where a window is again once it can be seen: nothing else changes about it then.
class ExposeWatcher final : public QObject {
public:
    ExposeWatcher(QWidget& window, QWindow& handle)
        : QObject(&handle)
        , m_window(&window)
    {
        handle.installEventFilter(this);
    }

    virtual bool eventFilter(QObject* object, QEvent* event) override
    {
        if (event->type() == QEvent::Expose && static_cast<QWindow*>(object)->isExposed()) {
            object->removeEventFilter(this);
            setObjectName({});
            deleteLater();
            if (m_window)
                follow_screen_of_window(*m_window);
        }
        return false;
    }

private:
    QPointer<QWidget> m_window;
};

static void follow_screen_once_exposed(QWidget& window, QWindow& handle)
{
    static auto const name = QStringLiteral("ExposeWatcher");
    if (handle.findChild<QObject*>(name, Qt::FindDirectChildrenOnly))
        return;
    (new ExposeWatcher(window, handle))->setObjectName(name);
}

void follow_screen_of_window(QWidget& window)
{
    // NB: A window that moves to another screen gets its state and its size one after the other, and a new window has
    //     neither from the compositor until it is exposed. So this looks once they have settled.
    static constexpr int SETTLES_AFTER_MS = 100;
    QTimer::singleShot(SETTLES_AFTER_MS, &window, [&window] {
        auto* handle = window.windowHandle();
        if (!handle || window.isMinimized() || window.isFullScreen())
            return;
        if (!handle->isExposed()) {
            // Out of sight, or the compositor is too busy with the new screen to ask for frames.
            follow_screen_once_exposed(window, *handle);
            return;
        }
        set_on_phone(window_is_on_phone(window.isMaximized(), window.width(), window.height()));
    });
}

}
