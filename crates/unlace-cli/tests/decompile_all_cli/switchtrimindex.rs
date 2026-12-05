//! A computed `goto` through a table with no range check, and the one dispatch
//! gcc shares between several of them, decompile to switches over the table's
//! indices instead of a computed call or a switch over label addresses.

use super::*;

const SOURCE: &str = r#"
int c;
extern void touch(int);
__attribute__((noinline, noclone)) void pick(int x)
{
  static int b[] = { &&lab1 - &&lab0, &&lab2 - &&lab0 };
  void *a = &&lab0 + b[x];
  goto *a;
lab1:
  c += 2;
lab2:
  c++;
lab0:
  ;
}
__attribute__((noinline, noclone)) void walk(int *pc)
{
  static const void *l[] = { &&lab0, &&end };
  touch(0);
  goto *l[*pc];
lab0:
  touch(0);
  pc++;
  goto *l[*pc];
end:
  return;
}
void touch(int x) { c += x; }
int main(void)
{
  int p[] = { 0, 0, 1 };
  pick(1);
  walk(p);
  return c == 1 ? 0 : 1;
}
"#;

/// `pick`'s dispatch is `movsxd; movsxd [table + idx*4]; add base; jmp`: no
/// guard, and a loaded entry narrower than the index, which `switchtrim` took
/// for the switch variable (so it read no table). `walk` reads its index from
/// memory, and at -O0 and -O1 gcc merges its two dispatches into one `jmp rax`
/// whose input is a phi of two table loads (`loadphi`). Both were computed calls
/// (or a switch over label addresses naming an undeclared table).
#[test]
fn computed_goto_dispatch_is_a_switch_over_the_index() {
    if !cfg!(target_arch = "x86_64")
        || process::optional_output(Command::new("gcc").arg("--version")).is_none()
    {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unlace-cgoto-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("g.c");
    std::fs::write(&src, SOURCE).unwrap();
    let sp = specs();
    for opt in ["-O0", "-O1", "-O2"] {
        let exe = dir.join(format!("g{opt}"));
        let built = Command::new("gcc")
            .args([opt, "-fPIE", "-pie", "-o"])
            .arg(&exe)
            .arg(&src)
            .output()
            .expect("spawn gcc");
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let (stdout, stderr, ok) =
            run_unlace(&["decompile-all", exe.to_str().unwrap(), "--sleighpath", &sp]);
        assert!(ok, "unlace decompile-all failed: {stderr}");
        for name in ["pick", "walk"] {
            let body = callrettype_functions(&stdout, &[name]);
            assert!(body.contains("switch("), "{opt} {name}:\n{body}");
            assert!(!body.contains("jump-as-call"), "{opt} {name}:\n{body}");
            assert!(!body.contains("AddrTable"), "{opt} {name}:\n{body}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
