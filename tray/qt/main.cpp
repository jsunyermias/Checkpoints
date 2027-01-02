// The icon and the panel of Checkpoints in the system tray, for KDE Plasma.
// `snapper-gtk --tray` starts it and does what is asked for here (see core/src/tray.rs): what one says to
// the other are lines of JSON, in the standard input and output.
#include "panel.h"
#include "place.h"

#include <KStatusNotifierItem>
#include <KWindowSystem>
#include <QApplication>
#include <QCursor>
#include <QJsonDocument>
#include <QMenu>
#include <QScreen>
#include <QSocketNotifier>

#include <cerrno>
#include <cstdio>
#include <memory>
#include <unistd.h>

static void tell(const QJsonObject &what)
{
    const QByteArray line = QJsonDocument(what).toJson(QJsonDocument::Compact) + '\n';
    std::fwrite(line.constData(), 1, line.size(), stdout);
    std::fflush(stdout);
}

/// The icon and its panel, once their texts are known.
class Tray : public QObject
{
public:
    explicit Tray(const QJsonObject &texts)
    {
        const auto text = [&](const char *key) { return texts[QLatin1String(key)].toString(); };
        QGuiApplication::setApplicationDisplayName(text("name"));
        QGuiApplication::setDesktopFileName(text("id"));
        QGuiApplication::setLayoutDirection(texts[QLatin1String("rtl")].toBool() ? Qt::RightToLeft : Qt::LeftToRight);
        m_panel = std::make_unique<Panel>(texts);
        connect(m_panel.get(), &Panel::used, this, tell);

        m_icon = new KStatusNotifierItem(text("id"), this);
        m_icon->setCategory(KStatusNotifierItem::ApplicationStatus);
        m_icon->setStatus(KStatusNotifierItem::Active);
        m_icon->setTitle(text("name"));
        m_icon->setToolTipTitle(text("name"));
        // The image and not its name: the desktop may not find it where the application was installed
        m_icon->setIconByPixmap(QIcon::fromTheme(text("id")));
        m_icon->setStandardActionsEnabled(false);
        connect(m_icon, &KStatusNotifierItem::activateRequested, this, [this](bool, const QPoint &at) { open(at); });
        connect(m_icon, &KStatusNotifierItem::secondaryActivateRequested, this, [this](const QPoint &at) { open(at); });

        m_menu = std::make_unique<QMenu>();
        m_menu->addAction(QIcon::fromTheme(text("id")), text("open"), this, [] { tell({{QLatin1String("do"), QLatin1String("open")}}); });
        m_menu->addSeparator();
        auto shown = m_menu->addAction(text("shown"), this, [] { tell({{QLatin1String("do"), QLatin1String("quit")}}); });
        shown->setCheckable(true);
        shown->setChecked(true);
        m_icon->setContextMenu(m_menu.get());
    }

    void hear(const QJsonObject &what)
    {
        const auto text = [&](const char *key) { return what[QLatin1String(key)].toString(); };
        const QString is = text("is");
        if (is == QLatin1String("configs")) {
            m_panel->setConfigs(what[QLatin1String("configs")].toArray());
        } else if (is == QLatin1String("note")) {
            m_panel->setNote(text("text"));
        } else if (is == QLatin1String("question")) {
            m_panel->ask(text("title"), text("text"), text("accept"));
        }
    }

private:
    void open(const QPoint &at)
    {
        // In X11 the pointer is where the icon was used, in the units of Qt. In Wayland only the
        // desktop knows it
        if (KWindowSystem::isPlatformX11()) {
            return m_panel->toggle(QCursor::pos());
        }
        if (!qEnvironmentVariable("XDG_CURRENT_DESKTOP").split(u':').contains(QLatin1String("KDE"), Qt::CaseInsensitive)) {
            return m_panel->toggle(at);
        }
        QList<Output> outputs;
        const QHash<QString, QSize> pixels = outputPixels();
        for (const QScreen *screen : QGuiApplication::screens()) {
            const QRect all = screen->geometry();
            const QSize size = pixels.value(screen->name());
            outputs.append({all, size.isEmpty() ? screen->devicePixelRatio() : qreal(size.width()) / all.width()});
        }
        m_panel->toggle(unscaled(at, outputs));
    }

    std::unique_ptr<Panel> m_panel;
    std::unique_ptr<QMenu> m_menu;
    KStatusNotifierItem *m_icon;
};

int main(int argc, char **argv)
{
    QApplication app(argc, argv);
    QApplication::setApplicationName(QStringLiteral("checkpoints-tray-qt"));
    QApplication::setQuitOnLastWindowClosed(false);
    std::unique_ptr<Tray> tray;
    QByteArray pending;
    QSocketNotifier input(STDIN_FILENO, QSocketNotifier::Read);
    QObject::connect(&input, &QSocketNotifier::activated, &app, [&] {
        char data[65536];
        const ssize_t size = read(STDIN_FILENO, data, sizeof data);
        if (size < 0 && errno == EINTR) {
            return;
        }
        if (size <= 0) {
            // The other one ended
            input.setEnabled(false);
            return QCoreApplication::quit();
        }
        pending.append(data, size);
        for (qsizetype end; (end = pending.indexOf('\n')) >= 0; pending.remove(0, end + 1)) {
            const QJsonObject what = QJsonDocument::fromJson(pending.first(end)).object();
            if (tray) {
                tray->hear(what);
            } else if (what[QLatin1String("is")] == QLatin1String("texts")) {
                tray = std::make_unique<Tray>(what);
            }
        }
    });
    return app.exec();
}
