struct S { double v __attribute__((vector_size(8))); };
int get(struct S s) { return s.v[0]; }
int test(struct S *);
int main(void) {
  struct S s = {{7}};
  return test(&s) != 7;
}
