typedef float V __attribute__((vector_size(16)));
int __attribute__((vectorcall)) last(V a, V b, V c, V d, V e, V f, V g) { return g[0]; }
int test(V *);
int main(void) {
  V v = {7, 7, 7, 7};
  return test(&v) != 7;
}
