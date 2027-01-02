#include "place.h"

#include <algorithm>
#include <cstring>
#include <limits>
#include <memory>
#include <vector>
#include <wayland-client.h>

QPoint unscaled(const QPoint &at, const QList<Output> &outputs)
{
    QPoint best = at;
    int closest = std::numeric_limits<int>::max();
    for (const Output &output : outputs) {
        const QRect &all = output.geometry;
        const QPoint point = all.topLeft() + (QPointF(at - all.topLeft()) / output.scale).toPoint();
        if (!all.contains(point)) {
            continue;
        }
        const int edge = std::min({point.x() - all.left(), point.y() - all.top(), all.right() - point.x(), all.bottom() - point.y()});
        if (edge < closest) {
            closest = edge;
            best = point;
        }
    }
    return best;
}

namespace
{
struct Screen {
    wl_output *output = nullptr;
    QString name;
    QSize pixels;
    bool turned = false;
};
using Screens = std::vector<std::unique_ptr<Screen>>;

const wl_output_listener outputListener = {
    [](void *data, wl_output *, int32_t, int32_t, int32_t, int32_t, int32_t, const char *, const char *, int32_t transform) {
        // 90 or 270 degrees, also mirrored
        static_cast<Screen *>(data)->turned = transform % 2 == 1;
    },
    [](void *data, wl_output *, uint32_t flags, int32_t width, int32_t height, int32_t) {
        if (flags & WL_OUTPUT_MODE_CURRENT) {
            static_cast<Screen *>(data)->pixels = QSize(width, height);
        }
    },
    [](void *, wl_output *) {},
    [](void *, wl_output *, int32_t) {},
    [](void *data, wl_output *, const char *name) { static_cast<Screen *>(data)->name = QString::fromUtf8(name); },
    [](void *, wl_output *, const char *) {},
};

const wl_registry_listener registryListener = {
    [](void *data, wl_registry *registry, uint32_t id, const char *interface, uint32_t version) {
        // From this version on they have a name
        if (std::strcmp(interface, wl_output_interface.name) == 0 && version >= 4) {
            auto &screen = static_cast<Screens *>(data)->emplace_back(std::make_unique<Screen>());
            screen->output = static_cast<wl_output *>(wl_registry_bind(registry, id, &wl_output_interface, 4));
            wl_output_add_listener(screen->output, &outputListener, screen.get());
        }
    },
    [](void *, wl_registry *, uint32_t) {},
};
}

QHash<QString, QSize> outputPixels()
{
    QHash<QString, QSize> found;
    // Apart from that of Qt, whose events are its own
    wl_display *display = wl_display_connect(nullptr);
    if (!display) {
        return found;
    }
    wl_registry *registry = wl_display_get_registry(display);
    Screens screens;
    wl_registry_add_listener(registry, &registryListener, &screens);
    // What there is, and then what each one is like
    if (wl_display_roundtrip(display) >= 0) {
        wl_display_roundtrip(display);
    }
    for (const auto &screen : screens) {
        found.insert(screen->name, screen->turned ? screen->pixels.transposed() : screen->pixels);
        wl_output_release(screen->output);
    }
    wl_registry_destroy(registry);
    wl_display_disconnect(display);
    return found;
}
