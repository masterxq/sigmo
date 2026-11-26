// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QtGlobal>

#include <functional>

// Exponential backoff with a random share. Attempt n waits about min * factor^n, capped at max; the random share
// spreads each delay by +-jitter/2 around that value. Results always stay within [min, max].
class Backoff
{
public:
    struct Params {
        qint64 minMs = 5'000;
        qint64 maxMs = 15 * 60'000;
        double factor = 2.0;
        double jitter = 0.5;
    };

    Backoff();
    // random returns values in [0, 1); defaults to QRandomGenerator::global().
    explicit Backoff(Params params, std::function<double()> random = {});

    // Delay before the next attempt; counts the attempt.
    qint64 next();
    void reset();
    int attempts() const;
    // Delay without random share for the next attempt.
    qint64 nominal() const;
    const Params &params() const;

private:
    Params m_params;
    std::function<double()> m_random;
    int m_attempts = 0;
};
