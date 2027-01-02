#pragma once

#include <QElapsedTimer>
#include <QJsonArray>
#include <QJsonObject>
#include <QWidget>

class QHBoxLayout;
class QLabel;
class QPushButton;
class QScrollArea;
class QToolButton;
class QVBoxLayout;

/// The panel that the icon opens. It only draws what `snapper-gtk --tray` says, and tells it what is used.
class Panel : public QWidget
{
    Q_OBJECT

public:
    explicit Panel(const QJsonObject &texts);

    /// Opens it beside that point of the screen, or closes it.
    void toggle(const QPoint &at);
    void setConfigs(const QJsonArray &configs);
    void setNote(const QString &text);
    void ask(const QString &title, const QString &text, const QString &accept);

Q_SIGNALS:
    void used(const QJsonObject &what);

protected:
    bool event(QEvent *event) override;
    void hideEvent(QHideEvent *event) override;
    void keyPressEvent(QKeyEvent *event) override;
    void paintEvent(QPaintEvent *event) override;

private:
    QString text(const char *key) const { return m_texts[QLatin1String(key)].toString(); }
    QToolButton *button(const char *icon, const char *name, const QJsonObject &what);
    void addHeader(QVBoxLayout *to, const QJsonObject &config);
    void clear();
    void answer(bool yes);
    void open();
    /// Its size, and where it goes
    void arrange();
    QRect frame() const { return rect().marginsRemoved(m_shadow); }

    const QJsonObject m_texts;
    const bool m_wayland;
    QJsonArray m_configs;
    QWidget *m_list, *m_header, *m_question;
    QLabel *m_title, *m_text;
    QPushButton *m_accept, *m_cancel;
    QScrollArea *m_scroll;
    QWidget *m_content = nullptr;
    QMargins m_shadow;
    QPoint m_at;
    /// It waits for something to show
    bool m_waiting = false;
    /// Since it was closed by using something else, which may have been the icon
    QElapsedTimer m_closed;
};
