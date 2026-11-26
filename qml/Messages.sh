#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Extracts translatable strings (KDE convention, run by scripty or manually with XGETTEXT/podir set):
#   XGETTEXT="xgettext -C --from-code=UTF-8 --kde -ci18n -ki18n:1 -ki18nc:1c,2 -ki18np:1,2 -ki18ncp:1c,2,3" podir=po sh Messages.sh
# then merge with: msgmerge -U po/de/sigmo.po po/sigmo.pot
$XGETTEXT $(find . ../src/app ../src/bridge ../src/models ../src/platform -name '*.qml' -o -name '*.cpp' | sort) -o $podir/sigmo.pot
