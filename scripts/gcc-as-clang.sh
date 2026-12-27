#!/bin/bash
# Call GCC with the arguments that abi-fuzz has for clang. For x86 only, since GCC needs a separate
# build for every other architecture. See scripts/gcc.sh.
args=()
for a in "$@"; do
    case $a in
        --target=x86_64-*) args+=(-m64) ;;
        --target=i?86-*) args+=(-m32 -msse2) ;;
        --target=*) echo "gcc-as-clang: unsupported: $a" >&2; exit 1 ;;
        -Wno-error | -fno-crash-diagnostics) ;;
        *) args+=("$a") ;;
    esac
done
exec "${ABIFUZZ_GCC:-gcc}" -Wno-psabi "${args[@]}"
