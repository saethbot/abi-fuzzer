union U { __float128 q; struct { double x, y; } d; };
int first(union U u) { return u.d.x; }
int test(void);
int main(void) { return test() != 1; }
