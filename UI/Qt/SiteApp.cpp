/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibURL/Parser.h>
#include <UI/Qt/BrowserWindow.h>
#include <UI/Qt/PhoneBar.h>
#include <UI/Qt/SiteApp.h>
#include <UI/Qt/StringUtils.h>
#include <UI/Qt/Tab.h>
#include <UI/Qt/Theme.h>

#include <QAction>
#include <QEvent>
#include <QFile>
#include <QFileInfo>
#include <QMouseEvent>
#include <QPainter>
#include <QPainterPath>

namespace Ladybird {

static constexpr int BAR_HEIGHT = 56;
static constexpr int BUTTON_WIDTH = 44;
// Of seven sites, a part of the sixth shows on a phone, which tells that there are more.
static constexpr int LEAST_SITE_WIDTH = 57;
static constexpr int ICON_SIZE = 24;
static constexpr int TILE_SIZE = 42;
// A finger that moves this far along the row moves the row.
static constexpr int SLOP = 10;
static constexpr qint64 LARGEST_FILE = 64 * KiB;
static constexpr size_t MOST_SITES = 40;

SiteApp* SiteApp::the_if_any()
{
    static SiteApp* app = [] -> SiteApp* {
        auto path = qEnvironmentVariable("LADYBIRD_SITE_APP");
        return path.isEmpty() ? nullptr : new SiteApp(path);
    }();
    return app;
}

SiteApp::SiteApp(QString path)
    : m_path(AK::move(path))
{
    read();
    // NB: The file is replaced rather than written to, which ends a watch on the file itself.
    m_watcher.addPath(QFileInfo(m_path).absolutePath());
    QObject::connect(&m_watcher, &QFileSystemWatcher::directoryChanged, this, [this] { read(); });
}

void SiteApp::read()
{
    QFile file(m_path);
    if (!file.open(QIODevice::ReadOnly))
        return;

    Vector<Site> sites;
    auto lines = QString::fromUtf8(file.read(LARGEST_FILE)).split('\n');
    for (auto const& line : lines) {
        if (line.trimmed() == QStringLiteral("[site]")) {
            sites.append({});
            continue;
        }
        auto separator = line.indexOf('=');
        if (separator < 0)
            continue;
        auto key = line.left(separator).trimmed();
        auto value = line.mid(separator + 1).trimmed();
        if (sites.is_empty()) {
            if (key == QStringLiteral("id"))
                m_desktop_id = value;
            continue;
        }
        auto& site = sites.last();
        if (key == QStringLiteral("name"))
            site.name = value;
        else if (key == QStringLiteral("url"))
            site.url = URL::Parser::basic_parse(ak_string_from_qstring(value)).value_or({});
        else if (key == QStringLiteral("hosts"))
            site.hosts = value.toLower().split(' ', Qt::SkipEmptyParts);
        else if (key == QStringLiteral("icon"))
            site.icon = QPixmap(value);
    }
    sites.remove_all_matching([](auto const& site) { return !site.url.scheme().is_one_of("http"sv, "https"sv); });
    if (sites.size() > MOST_SITES)
        sites.shrink(MOST_SITES);

    // A site keeps its tab.
    for (auto& site : sites) {
        for (auto const& old : m_sites) {
            if (old.url == site.url)
                site.tab = old.tab;
        }
    }
    m_sites = AK::move(sites);
    emit changed();
}

void SiteApp::set_window(BrowserWindow& window)
{
    if (!m_window)
        m_window = &window;
}

Optional<size_t> SiteApp::site_with(URL::URL const& url) const
{
    if (!url.scheme().is_one_of("http"sv, "https"sv))
        return {};
    auto host = qstring_from_ak_string(url.serialized_host()).toLower();
    for (size_t i = 0; i < m_sites.size(); ++i) {
        for (auto const& known : m_sites[i].hosts) {
            if (host == known || host.endsWith(QStringLiteral(".") + known))
                return i;
        }
    }
    return {};
}

bool SiteApp::is_site_tab(Tab const& tab) const
{
    return any_of(m_sites, [&](auto const& site) { return site.tab == &tab; });
}

void SiteApp::adopt(Tab& tab, URL::URL const& url)
{
    for (auto& site : m_sites) {
        if (site.url == url && !site.tab)
            site.tab = &tab;
    }
    emit changed();
}

void SiteApp::open_site(size_t index)
{
    if (index >= m_sites.size() || !m_window)
        return;
    auto& window = static_cast<BrowserWindow&>(*m_window);
    auto& site = m_sites[index];
    if (!site.tab) {
        auto& tab = window.new_tab_from_url(site.url, Web::HTML::ActivateTab::Yes, BrowserWindow::TabLocation::end());
        m_sites[index].tab = &tab;
    } else if (site.tab == window.current_tab() && window.isActiveWindow()) {
        // Tapped while it is shown: to its first page.
        site.tab->navigate(site.url);
    } else {
        window.activate_tab(window.tab_index(site.tab));
    }
    window.bring_to_front();
    emit changed();
}

void SiteApp::open_url(URL::URL const& url)
{
    for (size_t i = 0; i < m_sites.size(); ++i) {
        if (m_sites[i].url == url) {
            open_site(i);
            return;
        }
    }
    if (!m_window)
        return;
    auto& window = static_cast<BrowserWindow&>(*m_window);
    auto* opener = window.current_tab();
    auto& tab = window.new_tab_from_url(url, Web::HTML::ActivateTab::Yes, BrowserWindow::TabLocation::end());
    tab.set_tab_to_activate_on_close(opener);
    window.bring_to_front();
}

bool SiteApp::can_go_back(BrowserWindow const& window)
{
    auto* tab = window.current_tab();
    if (!tab || !tab->is_loaded())
        return false;
    return tab->view().navigate_back_action().isEnabled() || !the_if_any()->is_site_tab(*tab);
}

void SiteApp::go_back(BrowserWindow& window)
{
    auto* tab = window.current_tab();
    if (!tab || !tab->is_loaded())
        return;
    if (tab->view().navigate_back_action().isEnabled())
        tab->view().navigate_back_action().trigger();
    else if (!is_site_tab(*tab))
        window.request_to_close_tab(window.tab_index(tab));
}

bool SiteApp::shows_address_of(Tab const* tab) const
{
    if (!tab || !tab->is_loaded())
        return false;
    auto const& url = tab->view().url();
    // Nothing is there yet.
    if (url.scheme() == "about"sv)
        return false;
    return !site_with(url).has_value();
}

Optional<size_t> SiteApp::site_shown_in(BrowserWindow const& window) const
{
    auto* tab = window.current_tab();
    if (!tab)
        return {};
    for (size_t i = 0; i < m_sites.size(); ++i) {
        if (m_sites[i].tab == tab)
            return i;
    }
    return tab->is_loaded() ? site_with(tab->view().url()) : Optional<size_t> {};
}

SiteBar::SiteBar(QWidget* parent)
    : QWidget(parent)
{
    setFixedHeight(BAR_HEIGHT);
    // NB: A tap must not take the focus, and the on-screen keyboard with it, from the page.
    setFocusPolicy(Qt::NoFocus);
    QObject::connect(SiteApp::the_if_any(), &SiteApp::changed, this, [this] {
        reveal_shown_site();
        update();
    });
}

QRect SiteBar::strip() const
{
    return { 0, 0, max(0, width() - (shows_back() ? 2 : 1) * BUTTON_WIDTH), BAR_HEIGHT };
}

// The arrow is there while it leads somewhere. It comes next to the menu, so that the sites stay where they are.
bool SiteBar::shows_back() const
{
    auto* window = as_if<BrowserWindow>(this->window());
    return window && SiteApp::can_go_back(*window);
}

int SiteBar::site_width() const
{
    auto count = static_cast<int>(max<size_t>(SiteApp::the_if_any()->sites().size(), 1));
    return max(LEAST_SITE_WIDTH, (width() - (2 * BUTTON_WIDTH)) / count);
}

int SiteBar::largest_offset() const
{
    auto count = static_cast<int>(SiteApp::the_if_any()->sites().size());
    return max(0, (count * site_width()) - strip().width());
}

Optional<int> SiteBar::item_at(QPoint position) const
{
    if (!rect().contains(position))
        return {};
    if (position.x() >= width() - BUTTON_WIDTH)
        return MENU;
    if (position.x() >= strip().right() + 1)
        return BACK;
    auto index = (position.x() - strip().x() + m_offset) / site_width();
    if (index >= static_cast<int>(SiteApp::the_if_any()->sites().size()))
        return {};
    return index;
}

void SiteBar::reveal_shown_site()
{
    m_offset = clamp(m_offset, 0, largest_offset());
    auto* window = as_if<BrowserWindow>(this->window());
    // NB: A window that is not laid out yet has no room for a site.
    if (!window || strip().width() < site_width())
        return;
    auto shown = SiteApp::the_if_any()->site_shown_in(*window);
    // NB: Only as another one is shown, or the row would jump back under a finger that looks through it.
    if (shown == m_revealed)
        return;
    m_revealed = shown;
    if (!shown.has_value())
        return;
    auto start = static_cast<int>(*shown) * site_width();
    m_offset = clamp(clamp(m_offset, start + site_width() - strip().width(), start), 0, largest_offset());
}

void SiteBar::mousePressEvent(QMouseEvent* event)
{
    m_press_position = event->position().toPoint();
    m_offset_at_press = m_offset;
    m_is_scrolling = false;
    m_pressed = item_at(m_press_position);
    update();
}

void SiteBar::mouseMoveEvent(QMouseEvent* event)
{
    auto distance = event->position().toPoint() - m_press_position;
    if (!m_is_scrolling && distance.manhattanLength() > SLOP) {
        m_pressed = {};
        m_is_scrolling = strip().contains(m_press_position);
    }
    if (m_is_scrolling)
        m_offset = clamp(m_offset_at_press - distance.x(), 0, largest_offset());
    update();
}

void SiteBar::mouseReleaseEvent(QMouseEvent*)
{
    auto pressed = exchange(m_pressed, {});
    m_is_scrolling = false;
    update();
    if (!pressed.has_value())
        return;
    auto& app = *SiteApp::the_if_any();
    if (*pressed == MENU) {
        if (on_menu)
            on_menu(*this);
    } else if (*pressed == BACK) {
        app.go_back(as<BrowserWindow>(*window()));
    } else {
        app.open_site(*pressed);
    }
}

// As the bars of kite's own apps: black, with quiet icons. The site that is shown is a tile in the accent color.
void SiteBar::paintEvent(QPaintEvent*)
{
    static constexpr QRgb QUIET = 0xffb0b0b0;
    static constexpr QRgb PRESSED = 0xff2b2b2b;

    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing);
    painter.fillRect(rect(), Qt::black);

    auto tile_in = [](QRect cell) {
        return QRect(cell.center().x() - (TILE_SIZE / 2) + 1, cell.center().y() - (TILE_SIZE / 2) + 1, TILE_SIZE, TILE_SIZE);
    };

    auto& app = *SiteApp::the_if_any();
    auto* window = as_if<BrowserWindow>(this->window());
    auto shown = window ? app.site_shown_in(*window) : Optional<size_t> {};
    auto accent = Theme::desktop_accent().value_or(Theme::accent());
    auto on_accent = qGray(accent.rgb()) > 170 ? QColor(Qt::black) : QColor(Qt::white);

    painter.save();
    painter.setClipRect(strip());
    for (size_t i = 0; i < app.sites().size(); ++i) {
        auto const& site = app.sites()[i];
        QRect cell { strip().x() + (static_cast<int>(i) * site_width()) - m_offset, 0, site_width(), BAR_HEIGHT };
        if (!cell.intersects(strip()))
            continue;
        auto is_shown = shown == i;
        auto tile = tile_in(cell);
        if (is_shown)
            painter.fillRect(tile, accent);
        else if (m_pressed == static_cast<int>(i))
            painter.fillRect(tile, QColor(PRESSED));
        auto color = is_shown ? on_accent : QColor(QUIET);
        if (site.icon.isNull()) {
            // A site without a picture has its letter.
            auto font = this->font();
            font.setPixelSize(22);
            painter.setFont(font);
            painter.setPen(color);
            painter.drawText(tile, Qt::AlignCenter, site.name.left(1).toUpper());
            continue;
        }
        auto tinted = site.icon.scaled(QSize(ICON_SIZE, ICON_SIZE) * devicePixelRatioF(), Qt::KeepAspectRatio, Qt::SmoothTransformation);
        QPainter tint(&tinted);
        tint.setCompositionMode(QPainter::CompositionMode_SourceIn);
        tint.fillRect(tinted.rect(), color);
        tint.end();
        auto margin = (TILE_SIZE - ICON_SIZE) / 2;
        painter.drawPixmap(tile.adjusted(margin, margin, -margin, -margin), tinted);
    }
    painter.restore();

    QRect menu_cell { width() - BUTTON_WIDTH, 0, BUTTON_WIDTH, BAR_HEIGHT };
    if (m_pressed == MENU)
        painter.fillRect(tile_in(menu_cell), QColor(PRESSED));
    if (shows_back()) {
        auto back_cell = menu_cell.translated(-BUTTON_WIDTH, 0);
        if (m_pressed == BACK)
            painter.fillRect(tile_in(back_cell), QColor(PRESSED));
        painter.setPen(QPen(Qt::white, 1.8, Qt::SolidLine, Qt::FlatCap, Qt::MiterJoin));
        painter.setBrush(Qt::NoBrush);
        QPainterPath arrow;
        auto center = QPointF(back_cell.center()) + QPointF(1, 1);
        arrow.moveTo(center + QPointF(1, -8));
        arrow.lineTo(center + QPointF(-8, 0));
        arrow.lineTo(center + QPointF(1, 8));
        arrow.moveTo(center + QPointF(-8, 0));
        arrow.lineTo(center + QPointF(9, 0));
        painter.drawPath(arrow);
    }

    painter.setPen(Qt::NoPen);
    painter.setBrush(QColor(QUIET));
    for (auto x : { -6, 0, 6 })
        painter.drawEllipse(QPointF(menu_cell.center()) + QPointF(x + 1, 1), 1.6, 1.6);
}

void SiteBar::showEvent(QShowEvent* event)
{
    QWidget::showEvent(event);
    window()->installEventFilter(this);
    fit_to_window();
}

bool SiteBar::eventFilter(QObject* watched, QEvent* event)
{
    if (event->type() == QEvent::Resize && watched == window())
        fit_to_window();
    return QWidget::eventFilter(watched, event);
}

void SiteBar::fit_to_window()
{
    setFixedHeight(BAR_HEIGHT + PhoneBar::inset_of(*window()));
    reveal_shown_site();
}

}
