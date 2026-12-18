fn main() {
    let stage: u32 = std::env::args().nth(1).unwrap().parse().unwrap();
    let bytes = std::fs::read(format!("{}/.local/share/ida/9.5/til/pc/mssdk64_win10.til", std::env::var("HOME").unwrap())).unwrap();
    if stage == 0 { return; }
    let til = unlace_analysis::protos::til::Til::parse(&bytes).unwrap();
    if stage == 1 { return; }
    if stage == 2 {
        let mut m = unlace_analysis::protos::macroeval::Macros::new(&til.macros);
        let w: Vec<&str> = m.names().filter(|n| unlace_analysis::protos::macroslots::wanted(n)).collect();
        for n in &w { m.value(n); }
        return;
    }
    let text = unlace_analysis::protos::til::render(&til, "windows x86_64", 8);
    if stage == 3 { return; }
    if stage == 4 {
        let lib = unlace_console::typelib::Library::parse(&text).unwrap();
        std::hint::black_box(&lib);
        return;
    }
    let mut old = String::new();
    let mut in_enum = false;
    for l in text.lines() {
        if l.starts_with("M ") { continue; }
        if let Some(rest) = l.strip_prefix("E ") { let name = rest.split(' ').next().unwrap(); old.push_str(&format!("T {name} *\tunsigned int\n")); in_enum = true; continue; }
        if in_enum && l.starts_with(' ') { continue; }
        in_enum = false; old.push_str(l); old.push('\n');
    }
    if stage == 5 { return; }
    let lib = unlace_console::typelib::Library::parse(&old).unwrap();
    std::hint::black_box(&lib);
}
