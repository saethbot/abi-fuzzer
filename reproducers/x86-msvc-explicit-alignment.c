struct __attribute__((aligned(4))) A { double x; };
struct S { struct A a; };
int get(struct S s) { return s.a.x; }
int test(void);
int main(void) { return test() != 1; }
