#!/bin/sh
# Isolated local processing backends. Speech weights are opt-in. No provider configuration.
set -eu
runtime=${ANT3_TOOL_RUNTIME:-"$HOME/.local/share/ant3/tool-runtime"}
test -x "$runtime/bin/python" || uv venv --python 3.12 "$runtime"
set -- pywhispercpp==1.5.1 pillow==13.0.0 pypdfium2==5.15.2 reportlab==5.1.3 python-docx==1.2.0 openpyxl==3.1.5 python-pptx==1.0.2 playwright==1.66.0
if [ "$(uname)" = Darwin ]; then set -- "$@" pyobjc-framework-Vision==13.1; fi
uv pip install --python "$runtime/bin/python" "$@"
if [ ! -x "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" ]; then
    "$runtime/bin/python" -I -m playwright install chromium
fi
if [ "${ANT3_INSTALL_SPEECH:-0}" = 1 ]; then
    tmp=$(mktemp)
    trap 'rm -f "$tmp"' EXIT
    curl -fsSL 'https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin' -o "$tmp"
    echo "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21  $tmp" | shasum -a 256 -c -
    install -m 644 "$tmp" "$runtime/ggml-tiny.bin"
fi
