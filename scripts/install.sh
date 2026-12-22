#!/bin/sh
set -eu

CC="${CC:-cc}"
PREFIX="${PREFIX:-$HOME/.local}"

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
if [ ! -f "$ROOT_DIR/bootstrap/faroc.c" ] && [ -f "./bootstrap/faroc.c" ]; then
    ROOT_DIR="$(pwd)"
fi

if [ ! -f "$ROOT_DIR/bootstrap/faroc.c" ] || [ ! -f "$ROOT_DIR/runtime/faro_rt.c" ]; then
    echo "error: could not locate bootstrap/faroc.c and runtime/faro_rt.c under $ROOT_DIR" >&2
    exit 1
fi

mkdir -p "$PREFIX/bin" "$PREFIX/share/faro"

echo "Building faroc with $CC..."
"$CC" -std=c11 -Wall -Wextra -Werror -O2 \
    -I"$ROOT_DIR/runtime" \
    "$ROOT_DIR/bootstrap/faroc.c" \
    "$ROOT_DIR/runtime/faro_rt.c" \
    -pthread -o "$PREFIX/bin/faroc"

chmod 755 "$PREFIX/bin/faroc"

rm -rf "$PREFIX/share/faro/runtime" "$PREFIX/share/faro/std"
cp -R "$ROOT_DIR/runtime" "$PREFIX/share/faro/runtime"
cp -R "$ROOT_DIR/std" "$PREFIX/share/faro/std"

INSTALLED_VERSION="$("$PREFIX/bin/faroc" --version)"
echo "Installed $INSTALLED_VERSION to $PREFIX/bin/faroc"
echo "Installed runtime and std to $PREFIX/share/faro"
case ":$PATH:" in
    *":$PREFIX/bin:"*) ;;
    *)
        echo "Hint: add $PREFIX/bin to your PATH:"
        echo "  export PATH=\"$PREFIX/bin:\$PATH\""
        ;;
esac
