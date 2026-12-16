use super::*;

const SVD: &str = r#"<?xml version="1.0"?>
<device><name>MINI</name><size>32</size><peripherals>
<peripheral><name>USART1</name><baseAddress>0x40011000</baseAddress><registers>
<register><name>SR</name><addressOffset>0x0</addressOffset></register>
<register><name>DR</name><addressOffset>0x4</addressOffset></register>
<register><name>CR%s</name><addressOffset>0xC</addressOffset><dim>2</dim><dimIncrement>4</dimIncrement><dimIndex>1,2</dimIndex></register>
</registers><interrupt><name>USART1</name><value>37</value></interrupt></peripheral>
<peripheral derivedFrom="USART1"><name>USART2</name><baseAddress>0x40004400</baseAddress></peripheral>
</peripherals></device>"#;

#[test]
fn peripherals_become_structures_and_interrupts_names() {
    let d = parse(SVD.as_bytes()).unwrap();
    assert_eq!(d.peripherals.len(), 2);
    let u1 = &d.peripherals[0];
    assert_eq!(
        u1.c_struct(),
        "struct USART1_Type { unsigned int SR; unsigned int DR; unsigned char _reserved0[4]; unsigned int CR1; unsigned int CR2; };"
    );
    assert_eq!(u1.extent(), 0x14);
    assert_eq!(d.peripherals[1].type_name, "USART1_Type");
    assert_eq!(d.interrupts.get(&37).map(String::as_str), Some("USART1"));
}

const DERIVED: &str = r#"<device><name>D</name><size>32</size><peripherals>
<peripheral derivedFrom="TIM1"><name>TIM2</name><baseAddress>0x40000400</baseAddress><registers>
<register><name>CCR</name><addressOffset>0x8</addressOffset><size>16</size></register>
<register><name>EXTRA</name><addressOffset>0xC</addressOffset></register>
</registers></peripheral>
<peripheral><name>TIM1</name><baseAddress>0x40000000</baseAddress><registers>
<register><name>CR</name><addressOffset>0x0</addressOffset></register>
<register><name>SR</name><addressOffset>0x4</addressOffset><size>8</size></register>
<register derivedFrom="SR"><name>SR2</name><addressOffset>0x5</addressOffset></register>
<register><name>CCR</name><addressOffset>0x8</addressOffset></register>
<register><name>ADDR</name><addressOffset>0x10</addressOffset><size>24</size></register>
<register><name>WIDE</name><addressOffset>0x14</addressOffset><size>64</size></register>
<register><name>CH%s</name><addressOffset>0x20</addressOffset><dim>3</dim><dimIncrement>4</dimIncrement><dimIndex>A-C</dimIndex></register>
</registers></peripheral>
<peripheral derivedFrom="TIM1"><name>TIM3</name><baseAddress>0x40000800</baseAddress></peripheral>
</peripherals></device>"#;

#[test]
fn derived_peripherals_merge_their_base_in_any_order() {
    let d = parse(DERIVED.as_bytes()).unwrap();
    let names = |p: &Peripheral| -> Vec<(String, u64, u32)> {
        p.registers
            .iter()
            .map(|r| (r.name.clone(), r.offset, r.size))
            .collect()
    };
    let [tim2, tim1, tim3] = &d.peripherals[..] else {
        panic!()
    };
    let base = names(tim1);
    assert_eq!(
        base[..4],
        [
            ("CR".into(), 0, 4),
            ("SR".into(), 4, 1),
            ("SR2".into(), 5, 1),
            ("CCR".into(), 8, 4)
        ]
    );
    assert_eq!(
        base[6..].iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        ["CHA", "CHB", "CHC"]
    );
    let merged = names(tim2);
    assert!(merged.contains(&("CCR".into(), 8, 2)));
    assert!(merged.contains(&("EXTRA".into(), 0xc, 4)));
    assert!(merged.contains(&("CR".into(), 0, 4)));
    assert_eq!(tim2.type_name, "TIM2_Type");
    assert_eq!((tim3.type_name.as_str(), names(tim3)), ("TIM1_Type", base));
}

#[test]
fn odd_and_misaligned_registers_keep_their_offsets() {
    let d = parse(DERIVED.as_bytes()).unwrap();
    let s = d.peripherals[1].c_struct();
    assert!(
        s.contains(" unsigned char ADDR[3]; unsigned char _reserved"),
        "{s}"
    );
    assert!(s.contains(" unsigned char WIDE[8];"), "{s}");
}

#[test]
fn a_standalone_declaration_parses() {
    let doc = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"no\"?>\n<!-- licence -->\n{}",
        SVD.split_once("?>").unwrap().1
    );
    assert_eq!(parse(doc.as_bytes()).unwrap().peripherals.len(), 2);
}

#[test]
fn bundled_devices_resolve_by_part_number() {
    let (name, doc) = bundled("stm32f405rg").unwrap();
    assert_eq!(name, "STM32F405");
    let d = parse(&doc).unwrap();
    assert!(
        d.peripherals
            .iter()
            .any(|p| p.name == "GPIOA" && p.base == 0x4002_0000)
    );
    assert_eq!(bundled("STM32F030F4").unwrap().0, "STM32F030");
    assert_eq!(bundled("STM32F051K8").unwrap().0, "STM32F0X1");
    assert_eq!(bundled("rp2040").unwrap().0, "RP2040");
    assert!(bundled("STM32F103C8").is_none());
    assert!(bundled_names().len() > 100);
}
