// LLVM crashes on a "vectorcall" call that passes a struct with a vector of one `__int128`.
// target: x86_64-windows-msvc
// clang: --target=x86_64-pc-windows-msvc
// result: clang crashes
struct S { __int128 v __attribute__((vector_size(16))); };
void __attribute__((vectorcall)) g(struct S);
void f(struct S *s) { g(*s); }
