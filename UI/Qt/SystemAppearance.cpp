/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Array.h>
#include <AK/Platform.h>
#include <AK/kmalloc.h>
#include <LibCore/Environment.h>
#include <UI/Qt/PhoneMode.h>
#include <UI/Qt/SiteApp.h>
#include <UI/Qt/SystemAppearance.h>
#include <UI/Qt/Theme.h>

#include <QAccessibilityHints>
#include <QApplication>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QFileSystemWatcher>
#include <QFont>
#include <QStandardPaths>
#include <QStyleHints>
#include <QWidget>

#if defined(AK_OS_LINUX)
#    include <LibFileSystem/FileSystem.h>
#    include <UI/Qt/StringUtils.h>

#    include <QDBusArgument>
#    include <QDBusConnection>
#    include <QDBusMessage>
#    include <QDBusPendingCallWatcher>
#    include <QDBusPendingReply>
#    include <QDBusReply>
#    include <QDBusVariant>
#    include <QDeadlineTimer>
#    include <QDir>
#    include <QIcon>
#    include <QSemaphore>
#    include <QSharedPointer>
#    include <QThreadPool>
#endif

namespace Ladybird {

SystemAppearance& SystemAppearance::the()
{
    static auto* appearance = new SystemAppearance;
    return *appearance;
}

// Widgets restyle themselves on palette changes, so a change to the chrome's colors that leaves the application palette
// as it is tells them about one.
static void notify_widgets_of_palette_change()
{
    QEvent application_event(QEvent::ApplicationPaletteChange);
    QCoreApplication::sendEvent(qApp, &application_event);
    for (auto* widget : QApplication::allWidgets()) {
        QEvent event(QEvent::PaletteChange);
        QCoreApplication::sendEvent(widget, &event);
    }
}

static bool is_on_kite();
static QColor kite_accent();

SystemAppearance::SystemAppearance()
{
#if defined(AK_OS_LINUX)
    read_cursor_settings(FileSystem::exists("/.flatpak-info"sv), QGuiApplication::platformName());
#endif
    if (is_on_kite()) {
        watch_kite_settings();
        Theme::set_desktop_accent(kite_accent());
    }
    Theme::set_monitor_desktop_is_dark(query_monitor_desktop_is_dark());
    m_prefers_dark = query_system_prefers_dark();

    QObject::connect(QGuiApplication::styleHints(), &QStyleHints::colorSchemeChanged, this, [this] {
        update();
        // While the interface theme is Light or Dark, our windows keep their appearance whatever Qt reports.
        if (m_interface_theme == WebView::ThemePreference::System) {
            // NB: Qt can deliver the palette before it reports the color scheme, so the chrome restyles again here.
            notify_widgets_of_palette_change();
            emit interface_appearance_changed();
        }
    });
    // The chrome's colors depend on the contrast preference, but changing it does not change the application palette.
    QObject::connect(QGuiApplication::styleHints()->accessibility(), &QAccessibilityHints::contrastPreferenceChanged, this, notify_widgets_of_palette_change);
    // Pages that follow the system's contrast preference learn of the change too.
    QObject::connect(QGuiApplication::styleHints()->accessibility(), &QAccessibilityHints::contrastPreferenceChanged, this, &SystemAppearance::contrast_changed);
    observe_platform_changes();
}

static QString kite_settings_path()
{
    return QStandardPaths::writableLocation(QStandardPaths::GenericConfigLocation) + QStringLiteral("/kite/settings.conf");
}

static bool is_on_kite()
{
    return qEnvironmentVariable("XDG_CURRENT_DESKTOP") == QStringLiteral("kite");
}

// The file has a "key = value" on each line. A missing key gives an empty value.
static QByteArray kite_setting(QByteArrayView key)
{
    QFile file(kite_settings_path());
    if (!file.open(QIODevice::ReadOnly))
        return {};
    QByteArray value;
    for (auto const& line : file.readAll().split('\n')) {
        auto separator = line.indexOf('=');
        if (separator >= 0 && line.left(separator).trimmed() == key)
            value = line.mid(separator + 1).trimmed();
    }
    return value;
}

struct KiteAccent {
    char const* name;
    QRgb color;
};

// kite's palette (metro-tokens, ACCENTS). A setting that is not in it is a color as "#rrggbb", and anything else is
// cobalt, as in kite.
static constexpr Array<KiteAccent, 20> KITE_ACCENTS { {
    { "lime", 0xffa4c400 },
    { "green", 0xff60a917 },
    { "emerald", 0xff008a00 },
    { "teal", 0xff00aba9 },
    { "cyan", 0xff1ba1e2 },
    { "cobalt", 0xff0050ef },
    { "indigo", 0xff6a00ff },
    { "violet", 0xffaa00ff },
    { "pink", 0xfff472d0 },
    { "magenta", 0xffd80073 },
    { "crimson", 0xffa20025 },
    { "red", 0xffe51400 },
    { "orange", 0xfffa6800 },
    { "amber", 0xfff0a30a },
    { "yellow", 0xffe3c800 },
    { "brown", 0xff825a2c },
    { "olive", 0xff6d8764 },
    { "steel", 0xff647687 },
    { "mauve", 0xff76608a },
    { "taupe", 0xff87794e },
} };

static QColor kite_accent()
{
    auto setting = kite_setting("accent").toLower();
    for (auto const& accent : KITE_ACCENTS) {
        if (setting == accent.name)
            return QColor::fromRgb(accent.color);
    }
    if (setting.startsWith('#'))
        setting.remove(0, 1);
    bool is_number = false;
    auto color = setting.toUInt(&is_number, 16);
    if (is_number && setting.size() == 6)
        return QColor::fromRgb(color);
    return QColor::fromRgb(0x0050ef);
}

void SystemAppearance::watch_kite_settings()
{
    auto path = kite_settings_path();
    if (!m_kite_settings_watcher) {
        m_kite_settings_watcher = new QFileSystemWatcher(this);
        QObject::connect(m_kite_settings_watcher, &QFileSystemWatcher::fileChanged, this, &SystemAppearance::follow_kite_settings);
        QObject::connect(m_kite_settings_watcher, &QFileSystemWatcher::directoryChanged, this, &SystemAppearance::follow_kite_settings);
    }
    // NB: The folder tells of a file that was replaced, and the file of one that was written to. A watch on a file ends
    //     when the file is replaced, so the new file needs another.
    if (auto folder = QFileInfo(path).path(); QDir(folder).exists() && !m_kite_settings_watcher->directories().contains(folder))
        m_kite_settings_watcher->addPath(folder);
    if (QFile::exists(path)) {
        m_kite_settings_watcher->removePath(path);
        m_kite_settings_watcher->addPath(path);
    }
}

Optional<bool> SystemAppearance::query_monitor_desktop_is_dark()
{
    if (!is_on_kite())
        return {};
    // An app made of sites looks like kite's own apps, which are dark on the phone.
    if (is_on_phone())
        return SiteApp::the_if_any() ? Optional<bool> { true } : Optional<bool> {};
    // Without the setting, the desktop is light.
    return kite_setting("desktop_theme") == "dark";
}

void SystemAppearance::follow_kite_settings()
{
    if (is_on_kite()) {
        // NB: Watching comes first, so that a change while the file is read is not missed.
        watch_kite_settings();
        if (auto accent = kite_accent(); accent != Theme::desktop_accent()) {
            Theme::set_desktop_accent(accent);
            notify_widgets_of_palette_change();
        }
    }

    auto is_dark_desktop = query_monitor_desktop_is_dark();
    if (is_dark_desktop == Theme::monitor_desktop_is_dark())
        return;

    auto was_dark = Theme::is_dark();
    Theme::set_monitor_desktop_is_dark(is_dark_desktop);
    update();
    update_interface_appearance(was_dark);
    // The dark desktop has colors of its own, even if the chrome was dark before.
    if (was_dark && Theme::is_dark())
        notify_widgets_of_palette_change();
}

void SystemAppearance::update()
{
    auto prefers_dark = query_system_prefers_dark();
    if (prefers_dark == m_prefers_dark)
        return;

    m_prefers_dark = prefers_dark;
    emit changed();
}

void SystemAppearance::apply_interface_theme(WebView::ThemePreference theme)
{
    if (theme == m_interface_theme)
        return;
    auto was_dark = Theme::is_dark();
    m_interface_theme = theme;
    Theme::set_interface_theme(theme);

    switch (theme) {
    case WebView::ThemePreference::System:
        QGuiApplication::styleHints()->unsetColorScheme();
        break;
    case WebView::ThemePreference::Light:
        QGuiApplication::styleHints()->setColorScheme(Qt::ColorScheme::Light);
        break;
    case WebView::ThemePreference::Dark:
        QGuiApplication::styleHints()->setColorScheme(Qt::ColorScheme::Dark);
        break;
    }

    // NB: Some platform themes, such as KDE's, ignore requests for a color scheme. Qt then neither changes its color
    //     scheme nor tells anyone, so the chrome learns of the switch from us instead.
    update_interface_appearance(was_dark);
}

void SystemAppearance::update_interface_appearance(bool was_dark)
{
    if (Theme::is_dark() == was_dark)
        return;

    // NB: Qt's color scheme can't tell whether Qt restyles the widgets: it is unchanged where the request was ignored
    //     but the system already had the requested scheme, and elsewhere it only changes once the theme change has
    //     been delivered.
    notify_widgets_of_palette_change();
    emit interface_appearance_changed();
}

void SystemAppearance::apply_color_theme(WebView::ColorTheme theme)
{
    if (theme == m_color_theme)
        return;
    m_color_theme = theme;
    Theme::set_color_theme(theme);
    notify_widgets_of_palette_change();
}

#if !defined(AK_OS_MACOS)
bool SystemAppearance::query_system_prefers_dark() const
{
    if (auto is_dark = Theme::monitor_desktop_is_dark(); is_dark.has_value())
        return *is_dark;
    // NB: Unlike Qt's color scheme, the portal's stays the system's while the interface theme overrides Qt's.
    if (auto prefers_dark = Theme::desktop_prefers_dark(); prefers_dark.has_value())
        return *prefers_dark;
    // FIXME: Ask the platform directly where there is no settings portal. While the interface theme overrides Qt's
    //        color scheme, Qt reports the override, so we keep the appearance we last saw from the system.
    if (m_interface_theme != WebView::ThemePreference::System)
        return m_prefers_dark;
    return QGuiApplication::styleHints()->colorScheme() == Qt::ColorScheme::Dark;
}

#    if defined(AK_OS_LINUX)
// https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html
static constexpr auto PORTAL_BUS_NAME = "org.freedesktop.portal.Desktop";
static constexpr auto PORTAL_OBJECT_PATH = "/org/freedesktop/portal/desktop";
static constexpr auto SETTINGS_INTERFACE = "org.freedesktop.portal.Settings";
static constexpr auto APPEARANCE_NAMESPACE = "org.freedesktop.appearance";
static constexpr auto COLOR_SCHEME_KEY = "color-scheme";
static constexpr auto ACCENT_COLOR_KEY = "accent-color";
static constexpr auto REDUCED_MOTION_KEY = "reduced-motion";
// Portals older than the reduced-motion setting serve their desktop's own settings: GNOME's serve its interface
// settings, and KDE's those of kdeglobals.
static constexpr auto GNOME_INTERFACE_NAMESPACE = "org.gnome.desktop.interface";
static constexpr auto ENABLE_ANIMATIONS_KEY = "enable-animations";
static constexpr auto KDE_GLOBALS_NAMESPACE = "org.kde.kdeglobals.KDE";
static constexpr auto ANIMATION_DURATION_FACTOR_KEY = "AnimationDurationFactor";
static constexpr auto FONT_NAME_KEY = "font-name";
static constexpr auto ICON_THEME_KEY = "icon-theme";
static constexpr auto MAX_CURSOR_SIZE = 128;

static QVariant portal_setting_value(QDBusVariant const& reply, bool use_deprecated_read)
{
    // Portals before version 2 have only Settings.Read, which wraps the value in one more variant.
    auto value = reply.variant();
    if (use_deprecated_read && value.typeId() == qMetaTypeId<QDBusVariant>())
        return value.value<QDBusVariant>().variant();
    return value;
}

void SystemAppearance::read_cursor_settings(bool is_flatpak, QString const& platform)
{
    if (!is_flatpak || !platform.startsWith("wayland"))
        return;
    auto desktops = qgetenv("XDG_CURRENT_DESKTOP").split(':');
    if (!desktops.contains("GNOME") || desktops.contains("KDE"))
        return;

    auto needs_theme = !qEnvironmentVariableIsSet("XCURSOR_THEME");
    auto needs_size = !qEnvironmentVariableIsSet("XCURSOR_SIZE");
    if (!needs_theme && !needs_size)
        return;

    struct CursorSettings {
        QVariant theme;
        QVariant size;
        QSemaphore ready;
    };
    auto settings = QSharedPointer<CursorSettings>::create();
    QDeadlineTimer deadline(500);
    QThreadPool::globalInstance()->start([settings, needs_theme, needs_size, deadline] {
        auto bus = QDBusConnection::sessionBus();
        auto read = [&](QString const& key) -> QVariant {
            for (bool legacy : { false, true }) {
                if (deadline.hasExpired())
                    break;
                auto message = QDBusMessage::createMethodCall(PORTAL_BUS_NAME, PORTAL_OBJECT_PATH, SETTINGS_INTERFACE, legacy ? "Read" : "ReadOne");
                message << QString(GNOME_INTERFACE_NAMESPACE) << key;
                QDBusReply<QDBusVariant> reply = bus.call(message, QDBus::Block, deadline.remainingTime());
                if (reply.isValid())
                    return portal_setting_value(reply.value(), legacy);
                if (reply.error().type() != QDBusError::UnknownMethod)
                    break;
            }
            return {};
        };
        if (needs_theme)
            settings->theme = read("cursor-theme");
        settings->ready.release();
        if (needs_size)
            settings->size = read("cursor-size");
        settings->ready.release();
    });

    if (!settings->ready.tryAcquire(1, deadline))
        return;
    if (settings->theme.typeId() == QMetaType::QString && !settings->theme.toString().isEmpty())
        qputenv("XCURSOR_THEME", settings->theme.toString().toUtf8());
    if (!settings->ready.tryAcquire(1, deadline))
        return;
    if (settings->size.typeId() == QMetaType::Int && settings->size.toInt() > 0)
        qputenv("XCURSOR_SIZE", QByteArray::number(qMin(settings->size.toInt(), MAX_CURSOR_SIZE)));
}

// NB: Only Qt's GTK platform theme reads GNOME's interface font, and where Qt cannot load it, such as with the Qt
//     we bundle, Qt falls back to a font of its own. The font then comes from the portal, which serves GNOME's settings
//     on GNOME and on the desktops that use its portal, such as Hyprland and niri.
static constexpr char QT_FALLBACK_FONT_FAMILY[] = "Sans Serif";
static constexpr auto QT_FALLBACK_FONT_POINT_SIZE = 9;
static bool s_qt_has_desktop_font { true };

struct PangoFontWord {
    char const* name;
    int value;
};

// https://docs.gtk.org/Pango/type_func.FontDescription.from_string.html
// The words are lowercase and without dashes, as Pango ignores case and dashes in them.
static constexpr Array<PangoFontWord, 20> PANGO_WEIGHTS { {
    { "thin", 100 },
    { "ultralight", 200 },
    { "extralight", 200 },
    { "light", 300 },
    { "semilight", 350 },
    { "demilight", 350 },
    { "book", 380 },
    { "regular", 400 },
    { "normal", 400 },
    { "medium", 500 },
    { "semibold", 600 },
    { "demibold", 600 },
    { "bold", 700 },
    { "ultrabold", 800 },
    { "extrabold", 800 },
    { "heavy", 900 },
    { "black", 900 },
    { "ultraheavy", 1000 },
    { "ultrablack", 1000 },
    { "extrablack", 1000 },
} };

static constexpr Array<PangoFontWord, 8> PANGO_STRETCHES { {
    { "ultracondensed", QFont::UltraCondensed },
    { "extracondensed", QFont::ExtraCondensed },
    { "condensed", QFont::Condensed },
    { "semicondensed", QFont::SemiCondensed },
    { "semiexpanded", QFont::SemiExpanded },
    { "expanded", QFont::Expanded },
    { "extraexpanded", QFont::ExtraExpanded },
    { "ultraexpanded", QFont::UltraExpanded },
} };

static bool apply_pango_font_word(QFont& font, QString word)
{
    word = word.remove('-').toLower();
    for (auto const& weight : PANGO_WEIGHTS) {
        if (word == QLatin1StringView(weight.name)) {
            font.setWeight(static_cast<QFont::Weight>(weight.value));
            return true;
        }
    }
    for (auto const& stretch : PANGO_STRETCHES) {
        if (word == QLatin1StringView(stretch.name)) {
            font.setStretch(stretch.value);
            return true;
        }
    }
    if (word == QLatin1StringView("italic")) {
        font.setStyle(QFont::StyleItalic);
        return true;
    }
    if (word == QLatin1StringView("oblique")) {
        font.setStyle(QFont::StyleOblique);
        return true;
    }
    return word == QLatin1StringView("roman");
}

// The font name is a Pango font description: a comma-separated list of families, then words for the style, such as
// "Bold Italic", then the size in points, and maybe variations and features, which start with "@" and "#".
static bool apply_desktop_font(QVariant const& value)
{
    if (s_qt_has_desktop_font || value.typeId() != QMetaType::QString)
        return false;
    auto words = value.toString().split(' ', Qt::SkipEmptyParts);
    while (!words.isEmpty() && (words.last().startsWith('@') || words.last().startsWith('#')))
        words.removeLast();
    if (words.size() < 2)
        return false;
    auto point_size = words.takeLast().toDouble();
    if (point_size <= 0)
        return false;

    // NB: A QFont starts out as the application font, which can have the styles of an earlier desktop font, so the
    //     styles start out as Pango's defaults.
    QFont font;
    font.setWeight(QFont::Normal);
    font.setStyle(QFont::StyleNormal);
    font.setStretch(QFont::Unstretched);

    // The style words are those at the end that Pango knows, up to a comma, which ends the list of families.
    while (words.size() > 1 && !words.last().endsWith(',') && apply_pango_font_word(font, words.last()))
        words.removeLast();

    QStringList families;
    for (auto const& family : words.join(' ').split(',')) {
        if (auto trimmed = family.trimmed(); !trimmed.isEmpty())
            families.append(trimmed);
    }
    if (families.isEmpty())
        return false;
    font.setFamilies(families);
    font.setPointSizeF(point_size);
    QApplication::setFont(font);
    return true;
}

// Like the font, only Qt's GTK platform theme reads GNOME's icon theme. Without it, Qt assumes Adwaita on GNOME, and has
// no icon theme but the fallback on most other desktops.
static bool s_qt_has_desktop_icon_theme { true };

static bool apply_desktop_icon_theme(QVariant const& value)
{
    if (s_qt_has_desktop_icon_theme || value.typeId() != QMetaType::QString)
        return false;
    auto name = value.toString();
    if (name.isEmpty() || name == QIcon::themeName())
        return false;

    // The setting can name a theme that is not installed, or that a sandbox hides from us.
    for (auto const& path : QIcon::themeSearchPaths()) {
        if (QDir(path).exists(name + "/index.theme")) {
            QIcon::setThemeName(name);
            return true;
        }
    }
    return false;
}

// The motion settings the portal reports: its own reduced-motion setting, and where a portal has none, GNOME's switch
// for animations and KDE's animation speed, where 0 is "Instant". Either of those turned all the way down asks for less
// motion.
static Optional<bool> s_portal_prefers_reduced_motion;
static Optional<bool> s_portal_enables_animations;
static Optional<double> s_portal_animation_duration_factor;

// The accent color is three sRGB components from 0 to 1. Any component out of that range means that there is none.
static Optional<QColor> accent_color_from_variant(QVariant const& value)
{
    if (value.typeId() != qMetaTypeId<QDBusArgument>())
        return {};
    auto const argument = value.value<QDBusArgument>();
    if (argument.currentSignature() != "(ddd)")
        return {};
    double red = 0;
    double green = 0;
    double blue = 0;
    argument.beginStructure();
    argument >> red >> green >> blue;
    argument.endStructure();
    for (auto component : { red, green, blue }) {
        if (component < 0 || component > 1)
            return {};
    }
    return QColor::fromRgbF(red, green, blue);
}

// The color scheme is 1 for dark and 2 for light. 0 means no preference, which portals also report on desktops that
// have no such setting, so Qt's color scheme decides then.
static Optional<bool> prefers_dark_from_variant(QVariant const& value)
{
    if (value.typeId() != QMetaType::UInt)
        return {};
    switch (value.toUInt()) {
    case 1:
        return true;
    case 2:
        return false;
    default:
        return {};
    }
}

// KDE's portal reports the settings of kdeglobals as it reads them from the file, so the factor can come as a string.
static Optional<double> animation_duration_factor_from_variant(QVariant const& value)
{
    if (value.typeId() == QMetaType::Double)
        return value.toDouble();
    if (value.typeId() == QMetaType::QString)
        return ak_byte_string_from_qstring(value.toString()).to_number<double>();
    return {};
}

void SystemAppearance::apply_portal_setting(QString const& namespace_, QString const& key, QVariant const& value)
{
    if (namespace_ == APPEARANCE_NAMESPACE && key == COLOR_SCHEME_KEY) {
        auto was_dark = Theme::is_dark();
        Theme::set_desktop_prefers_dark(prefers_dark_from_variant(value));
        update();
        update_interface_appearance(was_dark);
    } else if (namespace_ == APPEARANCE_NAMESPACE && key == ACCENT_COLOR_KEY) {
        auto accent = accent_color_from_variant(value);
        if (accent == Theme::desktop_accent())
            return;
        Theme::set_desktop_accent(move(accent));
        notify_widgets_of_palette_change();
    } else if (namespace_ == GNOME_INTERFACE_NAMESPACE && key == FONT_NAME_KEY) {
        if (apply_desktop_font(value))
            emit interface_font_changed();
    } else if (namespace_ == GNOME_INTERFACE_NAMESPACE && key == ICON_THEME_KEY) {
        // The chrome recreates its icons when the palette changes.
        if (apply_desktop_icon_theme(value))
            notify_widgets_of_palette_change();
    } else if ((namespace_ == APPEARANCE_NAMESPACE && key == REDUCED_MOTION_KEY) || (namespace_ == GNOME_INTERFACE_NAMESPACE && key == ENABLE_ANIMATIONS_KEY) || (namespace_ == KDE_GLOBALS_NAMESPACE && key == ANIMATION_DURATION_FACTOR_KEY)) {
        auto prefers_reduced_motion = SystemAppearance::prefers_reduced_motion();
        if (key == REDUCED_MOTION_KEY) {
            // The setting is 1 for reduced motion. Any other value means no preference.
            if (value.typeId() == QMetaType::UInt)
                s_portal_prefers_reduced_motion = value.toUInt() == 1;
            else
                s_portal_prefers_reduced_motion = {};
        } else if (key == ENABLE_ANIMATIONS_KEY) {
            if (value.typeId() == QMetaType::Bool)
                s_portal_enables_animations = value.toBool();
            else
                s_portal_enables_animations = {};
        } else {
            s_portal_animation_duration_factor = animation_duration_factor_from_variant(value);
        }
        if (SystemAppearance::prefers_reduced_motion() != prefers_reduced_motion)
            emit reduced_motion_changed();
    }
}

void SystemAppearance::portal_setting_changed(QString const& namespace_, QString const& key, QDBusVariant const& value)
{
    m_pending_reads.remove({ namespace_, key });
    apply_portal_setting(namespace_, key, value.variant());
}

void SystemAppearance::read_portal_setting(QString const& namespace_, QString const& key, bool use_deprecated_read)
{
    auto message = QDBusMessage::createMethodCall(PORTAL_BUS_NAME, PORTAL_OBJECT_PATH, SETTINGS_INTERFACE, use_deprecated_read ? "Read" : "ReadOne");
    message << namespace_ << key;
    auto* watcher = new QDBusPendingCallWatcher(QDBusConnection::sessionBus().asyncCall(message), this);
    m_pending_reads.insert({ namespace_, key }, watcher);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this, namespace_, key, use_deprecated_read](QDBusPendingCallWatcher* watcher) {
        watcher->deleteLater();
        // A change notification or another read of this setting can overtake the reply.
        if (m_pending_reads.value({ namespace_, key }) != watcher)
            return;
        m_pending_reads.remove({ namespace_, key });

        QDBusPendingReply<QDBusVariant> reply = *watcher;
        if (reply.isError()) {
            if (!use_deprecated_read)
                read_portal_setting(namespace_, key, true);
            return;
        }

        apply_portal_setting(namespace_, key, portal_setting_value(reply.value(), use_deprecated_read));
    });
}

// NB: Qt's palette does not follow the accent color of desktops such as GNOME, and Qt's color scheme reports the
//     interface theme's override instead of the system's. The settings portal reports both. Everything here is
//     asynchronous, so a missing portal or session bus never holds up startup.
void SystemAppearance::observe_platform_changes()
{
    // NB: On KDE, Qt's KDE platform theme reads KDE's own font, and falls back to the same font where KDE's settings
    //     name none. GNOME's font is not KDE's, so it is never taken there.
    auto desktop = Core::Environment::get("XDG_CURRENT_DESKTOP"sv);
    auto is_kde = desktop.has_value() && desktop->split_view(Core::Environment::PATH_SEPARATOR).contains_slow("KDE"sv);
    auto font = QApplication::font();
    s_qt_has_desktop_font = is_kde || font.family() != QLatin1StringView(QT_FALLBACK_FONT_FAMILY) || font.pointSizeF() != QT_FALLBACK_FONT_POINT_SIZE;

    // Only Qt's own GNOME platform theme, which assumes Adwaita, has "gnome" as its fallback. An Adwaita with another
    // fallback was chosen on the desktop, and a theme in the environment variable was chosen by the user.
    auto icon_theme = QIcon::themeName();
    auto qt_assumes_icon_theme = icon_theme.isEmpty() || icon_theme == "hicolor" || (icon_theme == "Adwaita" && QIcon::fallbackThemeName() == "gnome");
    s_qt_has_desktop_icon_theme = is_kde || !qEnvironmentVariableIsEmpty("QT_QPA_SYSTEM_ICON_THEME") || !qt_assumes_icon_theme;

    // Both opening the session bus and looking up the signal sender's owner can wait for the bus daemon.
    QThreadPool::globalInstance()->start([this] {
        auto bus = QDBusConnection::sessionBus();
        if (!bus.isConnected())
            return;
        bus.connect(PORTAL_BUS_NAME, PORTAL_OBJECT_PATH, SETTINGS_INTERFACE, "SettingChanged", this, SLOT(portal_setting_changed(QString, QString, QDBusVariant)));
        QMetaObject::invokeMethod(this, [this] {
            read_portal_setting(APPEARANCE_NAMESPACE, COLOR_SCHEME_KEY);
            read_portal_setting(APPEARANCE_NAMESPACE, ACCENT_COLOR_KEY);
            read_portal_setting(APPEARANCE_NAMESPACE, REDUCED_MOTION_KEY);
            read_portal_setting(GNOME_INTERFACE_NAMESPACE, ENABLE_ANIMATIONS_KEY);
            if (!s_qt_has_desktop_font)
                read_portal_setting(GNOME_INTERFACE_NAMESPACE, FONT_NAME_KEY);
            if (!s_qt_has_desktop_icon_theme)
                read_portal_setting(GNOME_INTERFACE_NAMESPACE, ICON_THEME_KEY);
            read_portal_setting(KDE_GLOBALS_NAMESPACE, ANIMATION_DURATION_FACTOR_KEY);

            // KDE's portal doesn't report changes to the animation speed, so read it again on activation.
            connect(qGuiApp, &QGuiApplication::applicationStateChanged, this, [this](Qt::ApplicationState state) {
                if (state == Qt::ApplicationActive && !s_portal_prefers_reduced_motion.has_value())
                    read_portal_setting(KDE_GLOBALS_NAMESPACE, ANIMATION_DURATION_FACTOR_KEY);
            });
        });
    });
}
#    else
void SystemAppearance::observe_platform_changes()
{
}
#    endif

#    if defined(AK_OS_LINUX)
bool SystemAppearance::prefers_reduced_motion()
{
    if (s_portal_prefers_reduced_motion.has_value())
        return *s_portal_prefers_reduced_motion;
    if (s_portal_enables_animations == false)
        return true;
    return s_portal_animation_duration_factor.has_value() && *s_portal_animation_duration_factor <= 0;
}
#    else
bool SystemAppearance::prefers_reduced_motion()
{
    // FIXME: Ask the platform.
    return false;
}
#    endif
#endif

}
