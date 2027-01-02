#pragma once

#include <QHash>
#include <QList>
#include <QPoint>
#include <QRect>
#include <QString>

struct Output {
    QRect geometry;
    qreal scale = 1;
};

/// Where the icon is, in the units of the windows. Plasma multiplies the distance to the corner of its
/// screen by the scale of that screen, and it does not say which one it is: of those where it may be,
/// that where it is closest to an edge, as the bars are.
QPoint unscaled(const QPoint &at, const QList<Output> &outputs);

/// The size in pixels of each screen of Wayland, by its name. Qt only has their scale without decimals.
QHash<QString, QSize> outputPixels();
