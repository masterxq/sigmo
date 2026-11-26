// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QColor>
#include <QString>

// Generated stand-in pictures for the mock data (no external assets).
namespace MockImages
{
enum class Avatar { Portrait, Bokeh, Mountains, Leaf, Sun };
enum class Photo { Lake, Forest, Sunset, Food, City };

// Each writes a PNG (or JPEG for photos) to path; returns false on error.
bool avatar(const QString &path, Avatar kind, const QColor &a, const QColor &b, int seed);
bool photo(const QString &path, Photo kind, int width, int height, int seed);
}
