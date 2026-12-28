struct P { float x, y; };
int __attribute__((vectorcall)) y(struct P p) { return p.y; }
int test(void);
int main(void) { return test() != 2; }
