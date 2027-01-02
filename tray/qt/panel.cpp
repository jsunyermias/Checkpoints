#include "panel.h"

#include <KWindowSystem>
#include <KX11Extras>
#include <LayerShellQt/Window>
#include <QEvent>
#include <QFontDatabase>
#include <QGuiApplication>
#include <QKeyEvent>
#include <QLabel>
#include <QPainter>
#include <QPushButton>
#include <QScreen>
#include <QScrollArea>
#include <QScrollBar>
#include <QStyle>
#include <QTimer>
#include <QToolButton>
#include <QVBoxLayout>
#include <QWindow>

static constexpr int Width = 400;
static constexpr int Radius = 5;
/// Between the panel and the bar of the desktop, which is also the room for its shadow
static constexpr int Gap = 8;

/// The line between two parts, as thin as those of Breeze.
static QColor lineColor(const QPalette &palette)
{
    QColor color = palette.color(QPalette::WindowText);
    color.setAlphaF(0.2f);
    return color;
}

class Line : public QWidget
{
public:
    Line() { setFixedHeight(1); }

protected:
    void paintEvent(QPaintEvent *) override { QPainter(this).fillRect(rect(), lineColor(palette())); }
};

/// Something of a list that can be used, with the highlight of Plasma.
class Row : public QWidget
{
    Q_OBJECT

public:
    Row()
    {
        setFocusPolicy(Qt::TabFocus);
        setAttribute(Qt::WA_Hover);
    }

Q_SIGNALS:
    void clicked();

protected:
    void paintEvent(QPaintEvent *) override
    {
        if (!underMouse() && !hasFocus()) {
            return;
        }
        QPainter painter(this);
        painter.setRenderHint(QPainter::Antialiasing);
        QColor color = palette().color(QPalette::Highlight);
        painter.setPen(color);
        color.setAlphaF(m_pressed ? 0.5f : 0.25f);
        painter.setBrush(color);
        painter.drawRoundedRect(QRectF(rect()).adjusted(0.5, 0.5, -0.5, -0.5), Radius - 1, Radius - 1);
    }
    void mousePressEvent(QMouseEvent *event) override
    {
        m_pressed = event->button() == Qt::LeftButton;
        update();
    }
    void mouseReleaseEvent(QMouseEvent *event) override
    {
        const bool used = std::exchange(m_pressed, false) && rect().contains(event->position().toPoint());
        update();
        if (used) {
            Q_EMIT clicked();
        }
    }
    void keyPressEvent(QKeyEvent *event) override
    {
        if (event->key() == Qt::Key_Return || event->key() == Qt::Key_Enter || event->key() == Qt::Key_Space) {
            Q_EMIT clicked();
        } else {
            QWidget::keyPressEvent(event);
        }
    }

private:
    bool m_pressed = false;
};

/// A text that gives way to the others, with its end in dots.
class Elided : public QLabel
{
public:
    explicit Elided(const QString &text)
        : QLabel(text)
    {
        setTextFormat(Qt::PlainText);
        setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Preferred);
    }
    QSize minimumSizeHint() const override { return {0, QLabel::minimumSizeHint().height()}; }

protected:
    void paintEvent(QPaintEvent *) override
    {
        const QString shown = fontMetrics().elidedText(text(), Qt::ElideRight, width());
        setToolTip(shown == text() ? QString() : text().toHtmlEscaped());
        QPainter painter(this);
        style()->drawItemText(&painter, rect(), Qt::AlignVCenter | QStyle::visualAlignment(layoutDirection(), Qt::AlignLeft), palette(), true, shown, foregroundRole());
    }
};

static QLabel *label(const QString &text, bool dim = false)
{
    auto label = new QLabel(text);
    label->setTextFormat(Qt::PlainText);
    if (dim) {
        label->setForegroundRole(QPalette::PlaceholderText);
    }
    return label;
}

Panel::Panel(const QJsonObject &texts)
    : m_texts(texts)
    , m_wayland(KWindowSystem::isPlatformWayland())
{
    // In X11, a window that the desktop does not place nor decorate and that ends with a click outside
    setWindowFlags((m_wayland ? Qt::Tool : Qt::Popup) | Qt::FramelessWindowHint | Qt::NoDropShadowWindowHint);
    setAttribute(Qt::WA_TranslucentBackground);
    setWindowTitle(text("name"));

    m_header = new QWidget;
    auto head = new QHBoxLayout(m_header);
    head->setContentsMargins(6, 6, 6, 6);
    auto app = button("", "open", {{QLatin1String("do"), QLatin1String("open")}});
    app->setIcon(QIcon::fromTheme(text("id")));
    app->setText(text("open"));
    app->setToolTip({});
    app->setToolButtonStyle(Qt::ToolButtonTextBesideIcon);
    head->addWidget(app);
    head->addStretch();
    head->addWidget(button("view-refresh", "refresh", {{QLatin1String("do"), QLatin1String("refresh")}}));

    m_scroll = new QScrollArea;
    m_scroll->setFrameShape(QFrame::NoFrame);
    m_scroll->setWidgetResizable(true);
    m_scroll->setHorizontalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
    m_scroll->viewport()->setAutoFillBackground(false);

    m_list = new QWidget;
    auto list = new QVBoxLayout(m_list);
    list->setContentsMargins({});
    list->setSpacing(0);
    list->addWidget(m_header);
    list->addWidget(new Line);
    list->addWidget(m_scroll);

    m_question = new QWidget;
    auto question = new QVBoxLayout(m_question);
    question->setContentsMargins(16, 16, 16, 12);
    question->setSpacing(10);
    auto what = new QHBoxLayout;
    what->setSpacing(12);
    auto icon = new QLabel;
    icon->setPixmap(QIcon::fromTheme(QStringLiteral("dialog-warning")).pixmap(48));
    what->addWidget(icon, 0, Qt::AlignTop);
    auto words = new QVBoxLayout;
    m_title = label({});
    QFont big = m_title->font();
    big.setPointSizeF(big.pointSizeF() * 1.2);
    m_title->setFont(big);
    m_text = label({});
    for (QLabel *l : {m_title, m_text}) {
        l->setWordWrap(true);
        words->addWidget(l);
    }
    what->addLayout(words, 1);
    question->addLayout(what);
    auto answers = new QHBoxLayout;
    answers->addStretch();
    m_accept = new QPushButton(QIcon::fromTheme(QStringLiteral("edit-delete")), {});
    m_cancel = new QPushButton(QIcon::fromTheme(QStringLiteral("dialog-cancel")), text("cancel"));
    connect(m_accept, &QPushButton::clicked, this, [this] { answer(true); });
    connect(m_cancel, &QPushButton::clicked, this, [this] { answer(false); });
    answers->addWidget(m_accept);
    answers->addWidget(m_cancel);
    question->addLayout(answers);
    m_question->hide();

    auto all = new QVBoxLayout(this);
    all->setSpacing(0);
    all->addWidget(m_list);
    all->addWidget(m_question);
}

QToolButton *Panel::button(const char *icon, const char *name, const QJsonObject &what)
{
    auto button = new QToolButton;
    button->setAutoRaise(true);
    button->setIcon(QIcon::fromTheme(QLatin1String(icon)));
    button->setToolTip(text(name));
    button->setAccessibleName(text(name));
    connect(button, &QToolButton::clicked, this, [this, what] {
        const QString action = what[QLatin1String("do")].toString();
        Q_EMIT used(what);
        // These go on in another window
        if (action == QLatin1String("open") || action == QLatin1String("new") || action == QLatin1String("explore")) {
            hide();
        }
    });
    return button;
}

void Panel::clear()
{
    m_content = new QWidget;
    auto layout = new QVBoxLayout(m_content);
    layout->setContentsMargins(6, 4, 6, 6);
    layout->setSpacing(0);
}

void Panel::addHeader(QVBoxLayout *to, const QJsonObject &config)
{
    const QString name = config[QLatin1String("name")].toString();
    auto head = new QHBoxLayout;
    head->setContentsMargins(6, 4, 4, 2);
    auto title = label(name);
    QFont bold = title->font();
    bold.setBold(true);
    title->setFont(bold);
    head->addWidget(title);
    head->addWidget(new Line, 1);
    if (!config.contains(QLatin1String("error"))) {
        head->addWidget(button("list-add", "new", {{QLatin1String("do"), QLatin1String("new")}, {QLatin1String("config"), name}}));
        auto clean = button("edit-clear-history", "clean", {{QLatin1String("do"), QLatin1String("clean")}, {QLatin1String("config"), name}});
        clean->setEnabled(config[QLatin1String("clean")].toBool());
        head->addWidget(clean);
    }
    to->addLayout(head);
}

void Panel::setConfigs(const QJsonArray &configs)
{
    if (configs != m_configs || !m_content) {
        m_configs = configs;
        clear();
        auto all = static_cast<QVBoxLayout *>(m_content->layout());
        for (const auto &value : configs) {
            const QJsonObject config = value.toObject();
            const QString name = config[QLatin1String("name")].toString();
            const auto add = [&](const QJsonObject &what, bool closes) {
                auto row = new Row;
                auto line = new QHBoxLayout(row);
                line->setContentsMargins(12, 2, 4, 2);
                connect(row, &Row::clicked, this, [this, what, closes] {
                    Q_EMIT used(what);
                    if (closes) {
                        hide();
                    }
                });
                all->addWidget(row);
                return line;
            };
            addHeader(all, config);
            if (config.contains(QLatin1String("error"))) {
                add({{QLatin1String("do"), QLatin1String("open")}, {QLatin1String("config"), name}}, true)->addWidget(new Elided(config[QLatin1String("error")].toString()));
                continue;
            }
            const QJsonArray rows = config[QLatin1String("rows")].toArray();
            if (rows.isEmpty()) {
                auto none = label(text("empty"), true);
                none->setContentsMargins(12, 4, 12, 4);
                all->addWidget(none);
            }
            for (const auto &value : rows) {
                const QJsonObject entry = value.toObject();
                const auto what = [&](const char *action) {
                    return QJsonObject{{QLatin1String("do"), QLatin1String(action)}, {QLatin1String("config"), name}, {QLatin1String("number"), entry[QLatin1String("number")]}};
                };
                auto line = add(what("open"), true);
                line->addWidget(label(entry[QLatin1String("label")].toString(), true));
                line->addWidget(new Elided(entry[QLatin1String("title")].toString()), 1);
                auto when = label(entry[QLatin1String("when")].toString(), true);
                when->setFont(QFontDatabase::systemFont(QFontDatabase::SmallestReadableFont));
                line->addWidget(when);
                line->addWidget(button("folder-open", "explore", what("explore")));
                line->addWidget(button("edit-delete", "delete", what("delete")));
            }
            if (const QString more = config[QLatin1String("more")].toString(); !more.isEmpty()) {
                auto line = add({{QLatin1String("do"), QLatin1String("more")}, {QLatin1String("config"), name}}, false);
                line->setContentsMargins(12, 5, 4, 5);
                line->addWidget(label(more, true));
            }
        }
        const int at = m_scroll->verticalScrollBar()->value();
        m_scroll->setWidget(m_content);
        m_content->setAutoFillBackground(false);
        if (isVisible()) {
            arrange();
            m_scroll->verticalScrollBar()->setValue(at);
        }
    }
    open();
}

void Panel::setNote(const QString &text)
{
    m_configs = {};
    clear();
    auto note = label(text);
    note->setWordWrap(true);
    note->setContentsMargins(6, 6, 6, 6);
    m_content->layout()->addWidget(note);
    m_scroll->setWidget(m_content);
    m_content->setAutoFillBackground(false);
    if (isVisible()) {
        arrange();
    }
    open();
}

void Panel::ask(const QString &title, const QString &text, const QString &accept)
{
    if (!isVisible()) {
        return;
    }
    m_title->setText(title);
    m_text->setText(text);
    m_accept->setText(accept);
    m_list->hide();
    m_question->show();
    m_cancel->setFocus();
    arrange();
}

void Panel::answer(bool yes)
{
    m_question->hide();
    m_list->show();
    Q_EMIT used({{QLatin1String("do"), yes ? QLatin1String("accept") : QLatin1String("cancel")}});
    arrange();
}

void Panel::toggle(const QPoint &at)
{
    if (isVisible()) {
        return hide();
    }
    if (m_closed.isValid() && m_closed.elapsed() < 300) {
        return;
    }
    m_at = at;
    m_waiting = true;
    Q_EMIT used({{QLatin1String("do"), QLatin1String("show")}});
}

/// Once it has what it shows, as its size depends on it.
void Panel::open()
{
    if (!std::exchange(m_waiting, false)) {
        return;
    }
    m_scroll->verticalScrollBar()->setValue(0);
    // Without transparency there is no shadow: a border is enough
    const bool composited = m_wayland || KX11Extras::compositingActive();
    m_shadow = composited ? QMargins(Gap, Gap, Gap, Gap) : QMargins();
    layout()->setContentsMargins(m_shadow + QMargins(1, 1, 1, 1));
    arrange();
    show();
    if (m_wayland) {
        KWindowSystem::activateWindow(windowHandle());
    } else {
        activateWindow();
    }
}

void Panel::arrange()
{
    QScreen *screen = QGuiApplication::screenAt(m_at);
    if (!screen) {
        screen = QGuiApplication::primaryScreen();
    }
    const QRect all = screen->geometry();
    // As long as what it has, up to half of the screen
    if (m_content) {
        m_content->ensurePolished();
        m_content->layout()->activate();
        m_scroll->setFixedHeight(qBound(1, m_content->sizeHint().height(), qMax(200, all.height() / 2)));
    }
    const QMargins around = layout()->contentsMargins();
    const int width = Width + around.left() + around.right();
    layout()->activate();
    const int height = layout()->hasHeightForWidth() ? layout()->totalHeightForWidth(width) : layout()->totalSizeHint().height();
    setFixedSize(width, height);

    // The bar is in the closest edge: it goes from there, in the middle of the icon
    const QPoint at = QPoint(qBound(all.left(), m_at.x(), all.right()), qBound(all.top(), m_at.y(), all.bottom())) - all.topLeft();
    const int left = at.x(), top = at.y(), right = all.width() - at.x(), bottom = all.height() - at.y();
    const int closest = std::min({left, top, right, bottom});
    const auto within = [](int wanted, int size, int room) { return qMax(0, qMin(wanted, room - size)); };
    const int x = within(at.x() - width / 2, width, all.width());
    const int y = within(at.y() - height / 2, height, all.height());

    if (m_wayland) {
        using LayerShellQt::Window;
        winId();
        QWindow *handle = windowHandle();
        if (!isVisible()) {
            handle->setScreen(screen);
        }
        Window *layer = Window::get(handle);
        layer->setScope(QStringLiteral("checkpoints-tray"));
        layer->setLayer(Window::LayerTop);
        layer->setKeyboardInteractivity(Window::KeyboardInteractivityOnDemand);
        // Zero: outside the bars, whatever their size is
        layer->setExclusiveZone(0);
        if (closest == bottom || closest == top) {
            layer->setAnchors({closest == bottom ? Window::AnchorBottom : Window::AnchorTop, Window::AnchorLeft});
            layer->setMargins({x, 0, 0, 0});
        } else {
            layer->setAnchors({closest == left ? Window::AnchorLeft : Window::AnchorRight, Window::AnchorTop});
            layer->setMargins({0, y, 0, 0});
        }
        handle->requestUpdate();
        return;
    }
    // Outside the bars, and never over the icon where the desktop does not say how big they are
    const QRect room = screen->availableGeometry();
    const int near = 16;
    QPoint to(x, y);
    if (closest == bottom) {
        to.setY(at.y() - near - height);
    } else if (closest == top) {
        to.setY(at.y() + near);
    } else {
        to.setX(closest == left ? at.x() + near : at.x() - near - width);
    }
    to += all.topLeft();
    to.setX(qMax(room.left(), qMin(to.x(), room.right() + 1 - width)));
    to.setY(qMax(room.top(), qMin(to.y(), room.bottom() + 1 - height)));
    move(to);
}

bool Panel::event(QEvent *event)
{
    if (event->type() == QEvent::WindowDeactivate && m_wayland && isVisible()) {
        m_closed.start();
        hide();
    }
    return QWidget::event(event);
}

void Panel::hideEvent(QHideEvent *event)
{
    if (!m_wayland) {
        m_closed.start();
    }
    m_question->hide();
    m_list->show();
    Q_EMIT used({{QLatin1String("do"), QLatin1String("hide")}});
    QWidget::hideEvent(event);
}

void Panel::keyPressEvent(QKeyEvent *event)
{
    switch (event->key()) {
    case Qt::Key_Escape:
        return m_question->isVisible() ? answer(false) : hide();
    case Qt::Key_Down:
        focusNextChild();
        return;
    case Qt::Key_Up:
        focusPreviousChild();
        return;
    default:
        QWidget::keyPressEvent(event);
    }
}

void Panel::paintEvent(QPaintEvent *)
{
    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing);
    const QRectF box = QRectF(frame()).adjusted(0.5, 0.5, -0.5, -0.5);
    const qreal radius = m_shadow.isNull() ? 0 : Radius;
    painter.setPen(Qt::NoPen);
    for (int i = m_shadow.left(); i > 0; --i) {
        painter.setBrush(QColor(0, 0, 0, 7));
        painter.drawRoundedRect(box.adjusted(-i, -i + 1, i, i), radius + i, radius + i);
    }
    painter.setBrush(palette().color(QPalette::Window));
    // The border over the background, not over the shadow
    painter.drawRoundedRect(box, radius, radius);
    painter.setBrush(Qt::NoBrush);
    painter.setPen(lineColor(palette()));
    painter.drawRoundedRect(box, radius, radius);
}

#include "panel.moc"
