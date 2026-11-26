// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>

#include <functional>

// Runs the data reset when the UI asks for it (SigmoApi::dataResetRequested).
class DataReset : public QObject
{
    Q_OBJECT
public:
    DataReset(std::function<void()> action, QObject *parent = nullptr)
        : QObject(parent)
        , m_action(std::move(action))
    {
    }

public Q_SLOTS:
    void run()
    {
        m_action();
    }

private:
    std::function<void()> m_action;
};
