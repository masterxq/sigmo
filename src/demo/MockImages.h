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
// Sticker: a smiling face on a transparent background, WebP if the image plugin is there, else PNG. Returns the
// written path (with the matching extension) or an empty string.
QString sticker(const QString &basePath, const QColor &color);
// A short tone sequence as 16-bit mono WAV (stands in for a voice message; players detect the format by content).
bool voice(const QString &path, int milliseconds, int seed);
}
