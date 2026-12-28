typedef __attribute__((neon_vector_type(4))) int int32x4_t; // As in arm_neon.h
int first_lane(int n, ...) {
  __builtin_va_list ap;
  __builtin_va_start(ap, n);
  int32x4_t v = __builtin_va_arg(ap, int32x4_t);
  return v[0];
}
int test(int32x4_t *);
int main(void) {
  int32x4_t v = {7, 7, 7, 7};
  return test(&v) != 7;
}
