// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Backoff.h"

#include <QRandomGenerator>

#include <algorithm>
#include <cmath>

Backoff::Backoff()
    : Backoff(Params())
{
}

Backoff::Backoff(Params params, std::function<double()> random)
    : m_params(params)
    , m_random(std::move(random))
{
    if (!m_random) {
        m_random = [] {
            return QRandomGenerator::global()->generateDouble();
        };
    }
    m_params.minMs = std::max<qint64>(1, m_params.minMs);
    m_params.maxMs = std::max(m_params.minMs, m_params.maxMs);
    m_params.factor = std::max(1.0, m_params.factor);
    m_params.jitter = std::clamp(m_params.jitter, 0.0, 1.0);
}

qint64 Backoff::nominal() const
{
    const double base = double(m_params.minMs) * std::pow(m_params.factor, m_attempts);
    return qint64(std::min(base, double(m_params.maxMs)));
}

qint64 Backoff::next()
{
    const double base = double(nominal());
    const double spread = base * m_params.jitter;
    const double r = std::clamp(m_random(), 0.0, 1.0);
    const double delay = base - spread / 2 + spread * r;
    // Stop counting once the cap is reached so pow() cannot overflow.
    if (nominal() < m_params.maxMs) {
        ++m_attempts;
    }
    return std::clamp(qint64(std::llround(delay)), m_params.minMs, m_params.maxMs);
}

void Backoff::reset()
{
    m_attempts = 0;
}

int Backoff::attempts() const
{
    return m_attempts;
}

const Backoff::Params &Backoff::params() const
{
    return m_params;
}
