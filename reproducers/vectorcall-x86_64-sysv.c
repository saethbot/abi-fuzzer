struct S { long long x, y; };
int __attribute__((vectorcall)) second(struct S s) { return s.y; }
int test(void);
int main(void) { return test() != 2; }
