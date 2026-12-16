/* PDB fixture whose procedures are S_GPROC32_ID records (type index in IPI). */
int __declspec(noinline) add3(int a, short b, long long c) { return a + b + (int)c; }
int mainCRTStartup(void) { return add3(1, 2, 3); }
