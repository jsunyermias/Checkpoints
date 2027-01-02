#include "style.h"

#include <QApplication>
#include <QIcon>
#include <QPalette>
#include <QStyleFactory>
#include <QStyleHints>

/// The colors of Breeze (Light and Dark), which only Plasma gives to the applications.
static QPalette breeze(bool dark)
{
    const QColor window(dark ? 0x202326 : 0xeff0f1), text(dark ? 0xfcfcfc : 0x232629), base(dark ? 0x141618 : 0xffffff);
    const QColor button(dark ? 0x292c30 : 0xfcfcfc), off(dark ? 0xa1a9b1 : 0x707d8a), blue(0x3daee9), link(dark ? 0x1d99f3 : 0x2980b9);
    QPalette p(text, button, button.lighter(120), window.darker(160), window.darker(120), text, Qt::white, base, window);
    p.setColor(QPalette::AlternateBase, dark ? QColor(0x1d1f22) : QColor(0xf7f7f7));
    p.setColor(QPalette::Highlight, blue);
    p.setColor(QPalette::Accent, blue);
    p.setColor(QPalette::HighlightedText, Qt::white);
    p.setColor(QPalette::Link, link);
    p.setColor(QPalette::PlaceholderText, off);
    p.setColor(QPalette::ToolTipBase, window);
    p.setColor(QPalette::ToolTipText, text);
    for (auto role : {QPalette::Text, QPalette::WindowText, QPalette::ButtonText}) {
        p.setColor(QPalette::Disabled, role, off);
    }
    return p;
}

bool isPlasma()
{
    return qEnvironmentVariable("XDG_CURRENT_DESKTOP").split(u':').contains(QLatin1String("KDE"), Qt::CaseInsensitive);
}

void applyStyle(const QString &appearance)
{
    if (isPlasma()) {
        return;
    }
    const auto apply = [appearance] {
        const bool dark = appearance == QLatin1String("dark")
            || (appearance != QLatin1String("light") && QGuiApplication::styleHints()->colorScheme() == Qt::ColorScheme::Dark);
        const QPalette palette = breeze(dark);
        if (QApplication::palette() != palette) {
            QIcon::setThemeName(dark ? QStringLiteral("breeze-dark") : QStringLiteral("breeze"));
            QApplication::setPalette(palette);
        }
    };
    const QStringList styles = QStyleFactory::keys();
    QApplication::setStyle(styles.contains(QLatin1String("Breeze"), Qt::CaseInsensitive) ? QStringLiteral("breeze") : QStringLiteral("fusion"));
    apply();
    QObject::connect(QGuiApplication::styleHints(), &QStyleHints::colorSchemeChanged, qApp, apply);
}
