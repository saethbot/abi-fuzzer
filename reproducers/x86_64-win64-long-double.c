int __attribute__((vectorcall)) is_two(__float128 a, __float128 b) {
  union { __float128 f; unsigned w[4]; } u = {a};
  return u.w[3] == 0x40000000;
}
int test(void);
int main(void) { return test() != 1; }
