// `va_arg` expects `struct S` to be aligned to 16 bytes, but the caller aligns it to 8.
// target: aarch64-darwin
// clang: --target=arm64-apple-macosx11.0 -O1
// result: wrong code
struct S { int v __attribute__((vector_size(16))); };
__attribute__((noinline)) int second(int n, ...) {
  __builtin_va_list ap;
  __builtin_va_start(ap, n);
  __builtin_va_arg(ap, int);
  return __builtin_va_arg(ap, struct S).v[0];
}
int main(void) { return second(2, 1, (struct S){{1, 2, 3, 4}}) != 1; }
