/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <UI/Qt/PhoneBar.h>
#include <UI/Qt/Theme.h>

#include <QAbstractButton>
#include <QPolygonF>
#include <QtMath>
#include <QAction>
#include <QHBoxLayout>
#include <QMouseEvent>
#include <QPainter>
#include <QPainterPath>
#include <QScreen>
#include <QTimer>

namespace Ladybird {

static constexpr int HOLD_TIME_MS = 450;
// A finger that moves this far along the bar slides to another tab rather than pressing a button.
static constexpr int SLIDE_DISTANCE = 56;
// A finger that moves this far no longer holds a button.
static constexpr int HOLD_SLOP = 12;

class PhoneBarButton final : public QAbstractButton {
public:
    AK_ALLOC_WITH_KMALLOC;

    enum class Glyph : u8 {
        Back,
        Bookmark,
        NewTab,
        Tabs,
        Menu,
    };

    PhoneBarButton(Glyph glyph, QString const& name, PhoneBar* bar)
        : QAbstractButton(bar)
        , m_bar(*bar)
        , m_glyph(glyph)
    {
        setAccessibleName(name);
        // NB: A tap must not take the focus, and the on-screen keyboard with it, from the page.
        setFocusPolicy(Qt::NoFocus);
        setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Expanding);
        m_hold_timer.setSingleShot(true);
        m_hold_timer.setInterval(HOLD_TIME_MS);
        QObject::connect(&m_hold_timer, &QTimer::timeout, this, [this] {
            if (!isDown() || !on_held)
                return;
            m_ignores_release = true;
            setDown(false);
            on_held();
        });
    }

    Function<void()> on_held;

    void set_is_on(bool is_on)
    {
        if (m_is_on == is_on)
            return;
        m_is_on = is_on;
        update();
    }

    void set_count(int count)
    {
        if (m_count == count)
            return;
        m_count = count;
        setAccessibleDescription(QString::number(count));
        update();
    }

    virtual QSize sizeHint() const override { return { 48, PhoneBar::HEIGHT }; }

private:
    virtual void mousePressEvent(QMouseEvent* event) override
    {
        m_press_position = event->position().toPoint();
        m_ignores_release = false;
        if (m_bar.on_press)
            m_bar.on_press();
        QAbstractButton::mousePressEvent(event);
        if (isDown())
            m_hold_timer.start();
    }

    virtual void mouseMoveEvent(QMouseEvent* event) override
    {
        auto distance = event->position().toPoint() - m_press_position;
        if (distance.manhattanLength() > HOLD_SLOP)
            m_hold_timer.stop();
        if (m_ignores_release)
            return;
        if (qAbs(distance.x()) >= SLIDE_DISTANCE && qAbs(distance.x()) > 2 * qAbs(distance.y())) {
            m_ignores_release = true;
            setDown(false);
            if (m_bar.on_slide)
                m_bar.on_slide(distance.x() < 0 ? 1 : -1);
            return;
        }
        QAbstractButton::mouseMoveEvent(event);
    }

    virtual void mouseReleaseEvent(QMouseEvent* event) override
    {
        m_hold_timer.stop();
        if (m_ignores_release) {
            setDown(false);
            return;
        }
        QAbstractButton::mouseReleaseEvent(event);
    }

    virtual void paintEvent(QPaintEvent*) override
    {
        auto const& chrome = Theme::chrome(Theme::chrome_palette(*this));
        QPainter painter(this);
        painter.setRenderHint(QPainter::Antialiasing);

        QPointF center { width() / 2.0, height() / 2.0 };
        if (isDown()) {
            painter.setPen(Qt::NoPen);
            painter.setBrush(chrome.hover);
            painter.drawRoundedRect(QRectF(center.x() - 26, center.y() - 20, 52, 40), 10, 10);
        }

        auto color = isEnabled() ? chrome.icon : chrome.disabled;
        QPen pen(color, 1.8, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin);
        painter.setPen(pen);
        painter.setBrush(Qt::NoBrush);
        painter.translate(center);

        switch (m_glyph) {
        case Glyph::Back: {
            QPainterPath path;
            path.moveTo(4, -9);
            path.lineTo(-5, 0);
            path.lineTo(4, 9);
            painter.drawPath(path);
            break;
        }
        case Glyph::Bookmark: {
            QPolygonF star;
            for (int corner = 0; corner < 10; ++corner) {
                auto radius = corner % 2 == 0 ? 11.0 : 4.9;
                auto angle = (corner * M_PI / 5) - (M_PI / 2);
                star << QPointF(radius * cos(angle), (radius * sin(angle)) + 0.8);
            }
            if (m_is_on)
                painter.setBrush(color);
            painter.drawPolygon(star);
            break;
        }
        case Glyph::NewTab:
            painter.drawLine(QPointF(0, -9), QPointF(0, 9));
            painter.drawLine(QPointF(-9, 0), QPointF(9, 0));
            break;
        case Glyph::Tabs: {
            painter.drawRoundedRect(QRectF(-10, -10, 20, 20), 4, 4);
            auto font = this->font();
            font.setPixelSize(m_count > 9 ? 11 : 13);
            font.setWeight(QFont::DemiBold);
            painter.setFont(font);
            painter.drawText(QRectF(-10, -10, 20, 20), Qt::AlignCenter, m_count > 99 ? QStringLiteral(":)") : QString::number(m_count));
            break;
        }
        case Glyph::Menu:
            painter.setPen(Qt::NoPen);
            painter.setBrush(color);
            for (auto x : { -8, 0, 8 })
                painter.drawEllipse(QPointF(x, 0), 2.2, 2.2);
            break;
        }
    }

    PhoneBar& m_bar;
    Glyph m_glyph;
    int m_count { 1 };
    bool m_is_on { false };
    QPoint m_press_position;
    bool m_ignores_release { false };
    QTimer m_hold_timer;
};

PhoneBar::PhoneBar(QAction& back_action, QWidget* parent)
    : QWidget(parent)
{
    setFixedHeight(HEIGHT);

    auto* layout = new QHBoxLayout(this);
    layout->setContentsMargins(0, 0, 0, 0);
    layout->setSpacing(0);

    auto* back = new PhoneBarButton(PhoneBarButton::Glyph::Back, "Back", this);
    auto follow_action = [back, &back_action] { back->setEnabled(back_action.isEnabled()); };
    QObject::connect(&back_action, &QAction::changed, back, follow_action);
    follow_action();
    QObject::connect(back, &QAbstractButton::clicked, &back_action, &QAction::trigger);
    back->on_held = [this, back] {
        if (on_back_held)
            on_back_held(*back);
    };

    m_bookmark_button = new PhoneBarButton(PhoneBarButton::Glyph::Bookmark, "Bookmark", this);
    m_bookmark_button->setEnabled(false);
    QObject::connect(m_bookmark_button, &QAbstractButton::clicked, this, [this] {
        if (on_bookmark)
            on_bookmark();
    });
    m_bookmark_button->on_held = [this] {
        if (on_bookmark_held)
            on_bookmark_held(*m_bookmark_button);
    };

    auto* new_tab = new PhoneBarButton(PhoneBarButton::Glyph::NewTab, "New tab", this);
    QObject::connect(new_tab, &QAbstractButton::clicked, this, [this] {
        if (on_new_tab)
            on_new_tab();
    });
    new_tab->on_held = [this, new_tab] {
        if (on_new_tab_held)
            on_new_tab_held(*new_tab);
    };

    m_tabs_button = new PhoneBarButton(PhoneBarButton::Glyph::Tabs, "Tabs", this);
    QObject::connect(m_tabs_button, &QAbstractButton::clicked, this, [this] {
        if (on_tabs)
            on_tabs();
    });
    m_tabs_button->on_held = [this] {
        if (on_tabs_held)
            on_tabs_held(*m_tabs_button);
    };

    auto* menu = new PhoneBarButton(PhoneBarButton::Glyph::Menu, "Menu", this);
    QObject::connect(menu, &QAbstractButton::clicked, this, [this, menu] {
        if (on_menu)
            on_menu(*menu);
    });

    for (auto* button : { back, m_bookmark_button, new_tab, m_tabs_button, menu })
        layout->addWidget(button, 1);
}

void PhoneBar::set_tab_count(int count)
{
    m_tabs_button->set_count(count);
}

void PhoneBar::set_bookmark_state(BookmarkState state)
{
    m_bookmark_button->setEnabled(state != BookmarkState::NoPage);
    m_bookmark_button->set_is_on(state == BookmarkState::Bookmarked);
    m_bookmark_button->setAccessibleName(state == BookmarkState::Bookmarked ? "Edit bookmark" : "Bookmark");
}

QWidget& PhoneBar::bookmark_button() const
{
    return *m_bookmark_button;
}

QWidget& PhoneBar::tabs_button() const
{
    return *m_tabs_button;
}

void PhoneBar::showEvent(QShowEvent* event)
{
    QWidget::showEvent(event);
    // NB: Installing a filter again only moves it to the front.
    window()->installEventFilter(this);
    fit_to_window();
}

bool PhoneBar::eventFilter(QObject* watched, QEvent* event)
{
    if (event->type() == QEvent::Resize && watched == window())
        fit_to_window();
    return QWidget::eventFilter(watched, event);
}

// NB: Nothing tells a window which part of it the shell draws over. A window that lacks no more of the screen's height than
//     the status bar reaches down to the edge of the screen, and is under the strip there.
void PhoneBar::fit_to_window()
{
    static constexpr int LARGEST_STATUS_BAR_HEIGHT = 44;
    auto const* screen = window()->screen();
    auto reaches_edge = screen && screen->geometry().height() - window()->height() <= LARGEST_STATUS_BAR_HEIGHT;
    auto inset = reaches_edge ? HOME_STRIP_HEIGHT : 0;
    layout()->setContentsMargins(0, 0, 0, inset);
    setFixedHeight(HEIGHT + inset);
}

void PhoneBar::paintEvent(QPaintEvent*)
{
    QPainter painter(this);
    painter.fillRect(rect(), Theme::chrome(Theme::chrome_palette(*this)).toolbar);
}

}
