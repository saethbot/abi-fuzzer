int is_two(int a, _Complex __float128 b) {
  union { __float128 f; unsigned w[4]; } u = {__real__ b};
  return u.w[3] == 0x40000000;
}
int test(void);
int main(void) { return test() != 1; }
