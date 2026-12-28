struct S { int v __attribute__((vector_size(8))); };
struct S get(void) { return (struct S){{7, 7}}; }
void test(struct S *);
int main(void) {
  struct S s;
  test(&s);
  return s.v[0] != 7;
}
