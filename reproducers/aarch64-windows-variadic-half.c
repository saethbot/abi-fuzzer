// LLVM cannot select code for a constant half-precision argument of a variadic function on Windows.
// target: aarch64-windows
// clang: --target=aarch64-pc-windows-msvc -O1
// result: clang crashes
void g(int, ...);
void f(void) { g(1, (_Float16)1.0); }
