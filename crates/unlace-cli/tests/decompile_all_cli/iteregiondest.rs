//! Two source variables assigned through one register are not one `?:` destination.

use super::*;

/// The fixture's source, built at -O0 (x86-64 gcc): the loop-bound update of a
/// binary search, `if (...) r = mid - 1; else l = mid + 1;`.
const SOURCE: &str = r#"#include <stdio.h>

__attribute__((noinline)) int find_missing(int *a, int n) {
    int l = 0, r = n - 1;
    while (l <= r) {
        int mid = (l + r) / 2;
        if (a[mid] != mid + 1 && a[mid - 1] == mid) {
            return mid + 1;
        } else if (a[mid] != mid + 1) {
            r = mid - 1;
        } else {
            l = mid + 1;
        }
    }
    return -1;
}

int main(void) {
    int a[] = {1, 2, 3, 4, 6, 7, 8};
    printf("%d\n", find_missing(a, 7));
    return 0;
}
"#;

/// At -O0 both arms compute into `eax` and store to their own stack slot, so the
/// two arm outputs share a register while they are two variables (`l` and `r`).
/// `iteregion` compared the registers only and printed `r = c ? mid - 1 : mid + 1;`,
/// which never updates `l`: the search loop then ran with `l` stuck at 0. A real
/// diamond (both arms one variable) is still rewritten, see `ghangr-iteregion.toml`.
#[test]
fn an_if_else_that_assigns_two_variables_is_not_a_ternary() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        eprintln!("iteregiondest: no x86-64 gcc, skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-iteregiondest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("iteregiondest.c");
    std::fs::write(&src, SOURCE).unwrap();
    let exe = dir.join("iteregiondest");
    let built = Command::new("gcc")
        .arg("-O0")
        .arg("-o")
        .arg(&exe)
        .arg(&src)
        .output()
        .expect("spawn gcc");
    assert!(
        built.status.success(),
        "gcc rejected the fixture:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let sp = specs();
    let (stdout, stderr, ok) =
        run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "unlace decompile-all failed: {stderr}");
    let text = callrettype_functions(&stdout, &["find_missing"]);
    assert!(!text.is_empty(), "`find_missing` is missing:\n{stdout}");
    assert!(
        !text.contains('?'),
        "the two assignments became one ternary:\n{text}"
    );
    // Both bounds are assigned in the loop: `r = mid - 1` and `l = mid + 1`.
    let assigned: std::collections::BTreeSet<&str> = text
        .lines()
        .filter(|l| l.contains(" = ") && (l.contains("+ -1") || l.contains("+ 1")))
        .filter_map(|l| l.trim().split(' ').next())
        .collect();
    assert!(
        assigned.len() >= 2,
        "the loop updates one variable only ({assigned:?}):\n{text}"
    );
}
