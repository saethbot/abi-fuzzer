// 32-bit x86: LLVM crashes on "vectorcall" functions with a struct that contains a `__float128`.
// target: i686-linux
// clang: --target=i686-linux-gnu -msse2
// result: clang crashes
struct S { __float128 x; };
void __attribute__((vectorcall)) g(struct S);
void f(struct S *s) { g(*s); }
