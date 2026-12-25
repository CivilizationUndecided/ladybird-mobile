/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Optional.h>
#include <AK/Platform.h>
#include <LibWebView/Settings.h>

#include <QObject>

class QFileSystemWatcher;

#if defined(AK_OS_LINUX)
#    include <QHash>
class QDBusPendingCallWatcher;
class QDBusVariant;
#endif

namespace Ladybird {

// The light or dark appearance chosen in the system's settings. The interface theme setting overrides the appearance
// of our own windows, so this tracks the system separately: websites follow it while their color scheme setting is
// left on System.
class SystemAppearance final : public QObject {
    Q_OBJECT

public:
    AK_ALLOC_WITH_KMALLOC;

    static SystemAppearance& the();

    bool prefers_dark() const { return m_prefers_dark; }
    // Whether the system asks for less motion. The chrome then moves nothing, though it still fades, and pages whose
    // motion preference is Auto see prefers-reduced-motion: reduce.
    static bool prefers_reduced_motion();

    void apply_interface_theme(WebView::ThemePreference);
    void apply_color_theme(WebView::ColorTheme);

    // Takes in kite's accent color, and whether its desktop, on a monitor plugged into the phone, is light or dark.
    // Called when the browser moves between the phone and the monitor, and when kite's settings file changes.
    void follow_kite_settings();

#if defined(AK_OS_LINUX)
    static void read_cursor_settings(bool is_flatpak, QString const& platform);

    // Takes in a setting that the desktop's settings portal reported.
    void apply_portal_setting(QString const& namespace_, QString const& key, QVariant const& value);
#endif

signals:
    void changed();
    // The system started or stopped asking for less motion.
    void reduced_motion_changed();
    // The system started or stopped asking for more contrast.
    void contrast_changed();
    // Our windows switched between the light and dark appearance, whether the system or the interface theme switched
    // them.
    void interface_appearance_changed();
    // The application font changed to the desktop's interface font.
    void interface_font_changed();

#if defined(AK_OS_LINUX)
private slots:
    void portal_setting_changed(QString const&, QString const&, QDBusVariant const&);
#endif

private:
    SystemAppearance();

#if defined(AK_OS_LINUX)
    void read_portal_setting(QString const& namespace_, QString const& key, bool use_deprecated_read = false);
    QHash<QPair<QString, QString>, QDBusPendingCallWatcher*> m_pending_reads;
#endif

    void update();
    void watch_kite_settings();
    Optional<bool> query_monitor_desktop_is_dark();
    void update_interface_appearance(bool was_dark);
    bool query_system_prefers_dark() const;
    void observe_platform_changes();

    bool m_prefers_dark { false };
    QFileSystemWatcher* m_kite_settings_watcher { nullptr };
    WebView::ThemePreference m_interface_theme { WebView::ThemePreference::System };
    WebView::ColorTheme m_color_theme { WebView::ColorTheme::Neutral };
};

}
