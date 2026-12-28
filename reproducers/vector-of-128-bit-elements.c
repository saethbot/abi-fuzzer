typedef __int128 V __attribute__((vector_size(16)));
int low(V v) { return v[0]; }
int test(V *);
int main(void) {
  V v = {7};
  return test(&v) != 7;
}
