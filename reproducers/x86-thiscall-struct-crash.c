// LLVM aborts in `X86TargetLowering::LowerCall` on a thiscall tail call that passes a struct in memory.
// The same happens with vectorcall on x86-64 Linux: llvm/llvm-project#254126.
// target: i686-linux
// clang: --target=i686-linux-gnu -O1 -fno-pic
// result: clang crashes
struct S { char a[3]; };
void __attribute__((thiscall)) g(struct S);
void f(struct S *s) { g(*s); }
