typedef int V __attribute__((vector_size(16)));
int first_lane(V v, ...) { return v[0]; }
int test(V *);
int main(void) {
  V v = {7, 7, 7, 7};
  return test(&v) != 7;
}
