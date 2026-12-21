#!/bin/bash
# MinGW linker wrapper: the toolchain lives in ~/mingw instead of /usr,
# so inject the target include/lib search paths.
M="$HOME/mingw/usr/x86_64-w64-mingw32"
exec "$HOME/mingw/usr/bin/x86_64-w64-mingw32-gcc" -isystem "$M/include" -L"$M/lib" "$@"
