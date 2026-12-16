use super::*;

fn find<'a>(blocks: &'a [Block], name: &str) -> &'a Block {
    blocks
        .iter()
        .find(|b| b.name == name)
        .unwrap_or_else(|| panic!("no block {name}"))
}

fn offset(block: &Block, field: &str) -> u32 {
    block
        .fields
        .iter()
        .find(|f| f.0 == field)
        .unwrap_or_else(|| panic!("no field {field}"))
        .1
}

#[test]
fn only_cortex_m_languages_have_a_layout() {
    assert!(layout("ARM:LE:32:Cortex:default").is_some());
    assert!(layout("ARM:BE:32:v8-m:default").is_some());
    assert!(layout("ARM:LE:32:v8:default").is_none());
    assert!(layout("AARCH64:LE:64:v8A:default").is_none());
    assert!(layout("").is_none());
}

#[test]
fn registers_sit_at_their_architectural_addresses() {
    for blocks in [tables::V7M, tables::V8M] {
        let scb = find(blocks, "SCB");
        assert_eq!(scb.base + u64::from(offset(scb, "VTOR")), 0xe000_ed08);
        assert_eq!(scb.base + u64::from(offset(scb, "CPACR")), 0xe000_ed88);
        assert_eq!(find(blocks, "NVIC").base, 0xe000_e100);
        assert_eq!(find(blocks, "SysTick").base, 0xe000_e010);
        assert_eq!(find(blocks, "SCB_STIR").base, 0xe000_ef00);
        let fpu = find(blocks, "FPU");
        assert_eq!(fpu.base + u64::from(offset(fpu, "FPCCR")), 0xe000_ef34);
    }
    let dcb = find(tables::V8M, "DCB");
    assert_eq!(dcb.base + u64::from(offset(dcb, "DEMCR")), 0xe000_edfc);
}

#[test]
fn structure_names_are_recognized() {
    assert!(names_a_type("SCB_Type") && names_a_type("SAU_Type"));
    assert!(!names_a_type("") && !names_a_type("USART1_Type"));
}

#[test]
fn globals_do_not_overlap() {
    for blocks in [tables::V7M, tables::V8M] {
        for pair in blocks.windows(2) {
            assert!(
                pair[0].base + pair[0].extent() <= pair[1].base,
                "{} overlaps {}",
                pair[0].name,
                pair[1].name
            );
        }
    }
}

fn factory() -> unlace_decomp::dtype::TypeFactoryImpl {
    let f = unlace_decomp::dtype::TypeFactoryImpl::new();
    f.set_default_alignment_map();
    f.set_max_basetype_size(8);
    f.setup_sizes(Some(4), 4, 4);
    let _ = f.cache_core_types();
    f
}

/// A held `SCB_Type` of the right size but another layout is not reused; the
/// one the table builds is.
#[test]
fn a_same_sized_struct_of_another_layout_is_not_reused() {
    let scb = find(tables::V7M, "SCB");
    let f = factory();
    let size = scb.extent() as i32;
    let shell = f.get_type_struct(scb.type_name).unwrap();
    let word = f.get_base(4, type_metatype::TYPE_UINT).unwrap();
    let field = unlace_decomp::dtype::TypeField::new(0, 0, "only".to_string(), word);
    f.set_fields_struct_raw(&shell, vec![field], Vec::new(), size, 4, 0)
        .unwrap();
    assert!(block_type(&f, scb).is_none());
    let g = factory();
    let built = block_type(&g, scb).unwrap();
    assert!(std::rc::Rc::ptr_eq(&block_type(&g, scb).unwrap(), &built));
}
