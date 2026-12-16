#include "case.h"
T int bsearch_i(const int *v, int n, int key) { int lo = 0, hi = n - 1; while (lo <= hi) { int mid = lo + (hi - lo) / 2; if (v[mid] == key) return mid; if (v[mid] < key) lo = mid + 1; else hi = mid - 1; } return -1; }
T void insertion_sort(int *v, int n) { for (int i = 1; i < n; i++) { int x = v[i], j = i - 1; while (j >= 0 && v[j] > x) { v[j + 1] = v[j]; j--; } v[j + 1] = x; } }
T int is_sorted(const int *v, int n) { for (int i = 1; i < n; i++) if (v[i - 1] > v[i]) return 0; return 1; }
int main(void) {
  int v[8] = {42, -7, 13, 0, 99, -50, 13, 8}; P("%d", is_sorted(v, 8)); insertion_sort(v, 8);
  P("%d %d %d %d", v[0], v[3], v[7], is_sorted(v, 8)); P("%d %d %d", bsearch_i(v, 8, 99), bsearch_i(v, 8, -50), bsearch_i(v, 8, 5));
  return 0;
}
