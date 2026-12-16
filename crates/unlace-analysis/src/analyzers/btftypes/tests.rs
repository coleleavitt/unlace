use super::*;
use unlace_base::address::Address;
use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_decomp::architecture::Architecture;
use unlace_sleigh::globalcontext::ContextInternal;
use unlace_sleigh::loadimage::LoadImage;
use unlace_sleigh::sleigh::Sleigh;

struct NoImage;

impl LoadImage for NoImage {
    fn get_file_name(&self) -> &str {
        "none"
    }

    fn load_fill(&mut self, _ptr: &mut [u8], _addr: &Address) -> UnlaceResult<()> {
        Err(UnlaceError::data_unavail("none"))
    }

    fn get_arch_type(&self) -> Vec<u8> {
        Vec::new()
    }

    fn adjust_vma(&mut self, _adjust: i64) {}
}

fn words(vals: &[u32]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A BPF object whose `.maps` holds `mymap`, a `struct btf_test_map { int a; }`.
fn bpf_object() -> Vec<u8> {
    let strings = b"\0int\0btf_test_map\0a\0mymap\0.maps\0";
    let types = words(&[
        1,
        1 << 24,
        4,
        32, // [1] int
        5,
        4 << 24 | 1,
        4,
        18,
        1,
        0, // [2] struct btf_test_map { int a; }
        20,
        14 << 24,
        2,
        1, // [3] var mymap
        26,
        15 << 24 | 1,
        4,
        3,
        0,
        4, // [4] datasec .maps
    ]);
    let mut btf = vec![0x9f, 0xeb, 1, 0];
    btf.extend(words(&[
        24,
        0,
        types.len() as u32,
        types.len() as u32,
        strings.len() as u32,
    ]));
    btf.extend(types);
    btf.extend(strings);
    let mut obj = object::write::Object::new(
        object::BinaryFormat::Elf,
        object::Architecture::Bpf,
        object::Endianness::Little,
    );
    let sec = obj.add_section(Vec::new(), b".BTF".to_vec(), object::SectionKind::Other);
    obj.append_section_data(sec, &btf, 4);
    let maps = obj.add_section(Vec::new(), b".maps".to_vec(), object::SectionKind::Data);
    obj.append_section_data(maps, &[0; 4], 4);
    obj.write().unwrap()
}

fn built_struct(enabled: bool) -> bool {
    let bytes = bpf_object();
    let file = object::File::parse(&*bytes).unwrap();
    let sleigh = Sleigh::new(Box::new(NoImage), Box::new(ContextInternal::new()));
    let mut arch = Architecture::new("test:LE:32", sleigh);
    let types = arch.types_impl();
    types.set_default_alignment_map();
    types.set_max_basetype_size(8);
    types.setup_sizes(Some(8), 8, 4);
    types.cache_core_types().unwrap();
    arch.unlace_options
        .set(unlace_decomp::analysisgates::BtfTypes(enabled));
    let ctx = AnalysisCtx {
        file: &file,
        bytes: &bytes,
        image: None,
        arch: &arch,
        listing: None,
        image_path: None,
    };
    BtfTypesPass.run(&ctx);
    arch.types()
        .find_by_name("btf_test_map")
        .ok()
        .flatten()
        .is_some()
}

#[test]
fn the_pass_leaves_the_type_factory_alone_when_its_option_is_off() {
    assert!(built_struct(true));
    assert!(!built_struct(false));
}
