#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""absl_shims.py SRC: replace every abseil BUILD.gn under SRC/third_party/abseil-cpp/absl by a shim that forwards
to the system abseil (Debian's libabsl-dev, pkg-config modules absl_*). Chromium's own unbundle shims lack targets
that this WebRTC revision uses. Target and config names stay; nothing of abseil is compiled. Targets without a
pkg-config module of their own are header-only and get the include path of absl_config."""
import os
import re
import subprocess
import sys

src = sys.argv[1]
root = os.path.join(src, 'third_party/abseil-cpp/absl')
names = subprocess.run(['pkg-config', '--list-package-names'], check=True, capture_output=True, text=True).stdout
modules = {n for n in names.split() if n.startswith('absl_')}
if 'absl_config' not in modules:
    sys.exit('absl_shims.py: pkg-config does not know absl_config (libabsl-dev missing?)')

for dirpath, _, files in os.walk(root):
    if 'BUILD.gn' not in files:
        continue
    path = os.path.join(dirpath, 'BUILD.gn')
    text = open(path).read()
    rel = os.path.relpath(dirpath, root).replace('/', '_')  # e.g. log_internal
    out = ['# Shim for the system abseil (core/webrtc/absl_shims.py)',
           'import("//build/config/linux/pkg_config.gni")']
    for kind, name in re.findall(r'^(\w+)\("([^"]+)"\)', text, re.M):
        if kind == 'config':
            out.append(f'config("{name}") {{}}')
            continue
        if kind in ('absl_test', 'test', 'import', 'absl_fuzztest'):
            continue
        candidates = [f'absl_{name}', f'absl_{rel}_{name}', f'absl_{rel.split("_")[0]}_{name}']
        module = next((c for c in candidates if c in modules), None)
        if module:
            out.append(f'pkg_config("system_{name}") {{\n  packages = [ "{module}" ]\n}}')
            out.append(f'group("{name}") {{\n  public_configs = [ ":system_{name}" ]\n}}')
        else:
            out.append(f'group("{name}") {{\n'
                       '  public_configs = [ "//third_party/abseil-cpp/absl/base:system_absl_headers" ]\n}')
    if rel == 'base':
        out.append('pkg_config("system_absl_headers") {\n  packages = [ "absl_config" ]\n}')
    open(path, 'w').write('\n'.join(out) + '\n')
