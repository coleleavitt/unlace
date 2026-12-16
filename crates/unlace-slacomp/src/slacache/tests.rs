//! Tests for the `.sla` cache.

use super::*;
use unlace_sleigh::slaformat::RAW_SLA_HEADER;

fn repo_specs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../specs/Ghidra/Processors")
}

#[test]
fn sources_follow_includes_relative_to_the_including_file() {
    let spec = repo_specs().join("x86/data/languages/x86-64.slaspec");
    let files = sources(&spec);
    assert_eq!(files[0], spec);
    assert!(
        files
            .iter()
            .any(|f| f.file_name().is_some_and(|n| n == "ia.sinc")),
        "{files:?}"
    );
}

#[test]
fn a_compiled_image_is_reused_while_its_sources_are_unchanged() {
    let cache = std::env::temp_dir().join(format!("unlace-sla-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&cache);
    let spec = repo_specs().join("Toy/data/languages/toy_builder_be_align2.slaspec");
    let first = compile_cached_in(&cache, &spec).expect("compile");
    let built = fs::metadata(&first)
        .and_then(|m| m.modified())
        .expect("mtime");
    let second = compile_cached_in(&cache, &spec).expect("reuse");
    assert_eq!(first, second);
    assert_eq!(
        fs::metadata(&second)
            .and_then(|m| m.modified())
            .expect("mtime"),
        built
    );
    let mut engine = unlace_sleigh::sleigh::Sleigh::new(
        Box::new(NoImage),
        Box::new(unlace_sleigh::globalcontext::ContextInternal::new()),
    );
    engine
        .initialize_from_sla(&fs::read(&second).expect("read"))
        .expect("decode the cached image");
    let leftovers: Vec<_> = fs::read_dir(&cache)
        .expect("cache dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "temporary files left behind");
    let _ = fs::remove_dir_all(&cache);
}

fn element_ids(bytes: &[u8]) -> Vec<u32> {
    use unlace_base::marshal::Decoder;
    let manager = unlace_base::space::AddrSpaceManager::new();
    let mut decoder = unlace_sleigh::slaformat::FormatDecode::new(&manager);
    decoder.ingest_stream(bytes).expect("ingest");
    let mut ids = Vec::new();
    while let Ok(id) = decoder.peek_element()
        && id != 0
    {
        ids.push(id);
        decoder.open_element().expect("open");
        decoder.close_element_skipping(id).expect("skip");
    }
    ids
}

#[test]
fn the_first_read_of_a_cached_image_leaves_an_uncompressed_copy() {
    let spec = repo_specs().join("x86/data/languages/x86-64.slaspec");
    let sla = compile_cached(&spec).expect("compile into the cache");
    let raw = sla.with_extension("slr");
    let _ = fs::remove_file(&raw);
    let stale = raw.with_file_name("x86-64-stale.slr");
    fs::write(&stale, RAW_SLA_HEADER).expect("a copy under an earlier key");
    let compressed = fs::read(&sla).expect("read .sla");

    let image = read_image(&sla).expect("first read");
    let inflated = raw_sla_image(&compressed).expect("inflate");
    let (stream, layout) = split_raw_image(&image).expect("an slr image");
    assert_eq!(stream, &inflated[RAW_SLA_HEADER.len()..]);
    assert!(layout.is_some(), "the copy carries the stream's layout");
    assert_eq!(fs::read(&raw).expect("the copy"), image);
    assert!(!stale.exists(), "the earlier key's copy is removed");
    assert_eq!(read_image(&sla).expect("second read"), image);
    assert_eq!(element_ids(&image), element_ids(&compressed));

    // A copy from before layouts were kept gets one on its next read.
    fs::write(&raw, &inflated).expect("a copy without a layout");
    assert_eq!(read_image(&sla).expect("read"), image);
    assert_eq!(fs::read(&raw).expect("the copy"), image);

    let small = compile_cached(&repo_specs().join("Toy/data/languages/toy_builder_le.slaspec"))
        .expect("compile into the cache");
    let image = read_image(&small).expect("read");
    assert!(image.starts_with(&RAW_SLA_HEADER), "inflated all the same");
    assert!(
        !small.with_extension("slr").exists(),
        "an image under {MIN_RAW_IMAGE} bytes gets no copy"
    );
}

#[test]
fn an_image_outside_the_cache_is_read_as_it_is() {
    let cache = std::env::temp_dir().join(format!("unlace-sla-raw-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&cache);
    let spec = repo_specs().join("Toy/data/languages/toy_builder_le.slaspec");
    let sla = compile_cached_in(&cache, &spec).expect("compile");
    let compressed = fs::read(&sla).expect("read .sla");
    assert_eq!(read_image(&sla).expect("read"), compressed);
    assert!(
        !sla.with_extension("slr").exists(),
        "no copy beside a prebuilt image"
    );
    let _ = fs::remove_dir_all(&cache);
}

#[test]
fn a_symlinked_or_stale_sla_is_not_used_as_prebuilt() {
    let dir = std::env::temp_dir().join(format!("unlace-sla-prebuilt-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("dir");
    let spec = dir.join("a.slaspec");
    let sla = dir.join("a.sla");
    fs::write(&sla, b"old").expect("sla");
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&spec, b"").expect("spec");
    assert!(!prebuilt_is_current(&sla, &spec), "older than its source");
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&sla, b"new").expect("sla");
    assert!(prebuilt_is_current(&sla, &spec), "newer than its source");
    #[cfg(unix)]
    {
        let link = dir.join("b.sla");
        let link_spec = dir.join("b.slaspec");
        fs::write(&link_spec, b"").expect("spec");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::os::unix::fs::symlink(&sla, &link).expect("symlink");
        assert!(
            !prebuilt_is_current(&link, &link_spec),
            "a symlink is never prebuilt"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

struct NoImage;

impl unlace_sleigh::loadimage::LoadImage for NoImage {
    fn get_file_name(&self) -> &str {
        ""
    }
    fn load_fill(
        &mut self,
        ptr: &mut [u8],
        _addr: &unlace_base::address::Address,
    ) -> unlace_base::error::UnlaceResult<()> {
        ptr.fill(0);
        Ok(())
    }
    fn get_arch_type(&self) -> Vec<u8> {
        Vec::new()
    }
    fn adjust_vma(&mut self, _adjust: i64) {}
}

#[test]
fn the_stamp_answers_the_key_until_a_source_changes() {
    let tmp = std::env::temp_dir().join(format!("unlace-sla-stamp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let langs = tmp.join("languages");
    fs::create_dir_all(&langs).expect("mkdir");
    let from = repo_specs().join("Toy/data/languages");
    for entry in fs::read_dir(&from).expect("read Toy") {
        let path = entry.expect("entry").path();
        if path.is_file() {
            fs::copy(&path, langs.join(path.file_name().unwrap())).expect("copy");
        }
    }
    let spec = langs.join("toy_builder_be_align2.slaspec");
    let cache = tmp.join("cache");
    let key = current_key(&cache, "toy_builder_be_align2", &spec);
    assert_eq!(key, cache_key(&spec));
    let stamp = stamp_path(&cache, "toy_builder_be_align2", &spec);
    assert_eq!(stamped_key(&stamp).as_deref(), Some(key.as_str()));

    let include = sources(&spec)
        .into_iter()
        .find(|f| f != &spec)
        .expect("the Toy spec includes a file");
    let mut text = fs::read(&include).expect("read include");
    text.extend_from_slice(b"\n# changed\n");
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&include, text).expect("write include");
    assert_eq!(
        stamped_key(&stamp),
        None,
        "a changed include invalidates the stamp"
    );
    let changed = current_key(&cache, "toy_builder_be_align2", &spec);
    assert_ne!(changed, key);
    assert_eq!(changed, cache_key(&spec));
    let _ = fs::remove_dir_all(&tmp);
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("unlace-sla-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn rewrite(path: &Path, text: &[u8]) {
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(path, text).expect("write");
}

#[test]
fn editing_an_included_sinc_changes_the_key() {
    let dir = scratch("include-edit");
    let spec = dir.join("a.slaspec");
    fs::write(&spec, b"@include \"sub/b.sinc\"\n").expect("spec");
    fs::create_dir_all(dir.join("sub")).expect("mkdir");
    fs::write(dir.join("sub/b.sinc"), b"@include \"c.sinc\"\n").expect("b");
    fs::write(dir.join("sub/c.sinc"), b"define alignment=1;\n").expect("c");
    let cache = dir.join("cache");
    let key = current_key(&cache, "a", &spec);
    rewrite(&dir.join("sub/c.sinc"), b"define alignment=2;\n");
    let changed = current_key(&cache, "a", &spec);
    assert_ne!(changed, key, "a nested include is part of the key");
    assert_eq!(changed, cache_key(&spec));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_macro_named_include_is_part_of_the_key() {
    let dir = scratch("macro-include");
    let spec = dir.join("a.slaspec");
    fs::write(
        &spec,
        b"@define GEN \"gen32.sinc\"\n@include \"main.sinc\"\n",
    )
    .expect("spec");
    fs::write(
        dir.join("main.sinc"),
        b"@ifndef GEN\n@define GEN \"gen.sinc\" # default\n@endif\n  @include \"$(GEN)\"\n",
    )
    .expect("main");
    fs::write(dir.join("gen.sinc"), b"# 64\n").expect("gen");
    fs::write(dir.join("gen32.sinc"), b"# 32\n").expect("gen32");
    let files = sources(&spec);
    for name in ["main.sinc", "gen.sinc", "gen32.sinc"] {
        assert!(files.contains(&dir.join(name)), "{name} in {files:?}");
    }
    let cache = dir.join("cache");
    let key = current_key(&cache, "a", &spec);
    rewrite(&dir.join("gen32.sinc"), b"# 32, edited\n");
    let changed = current_key(&cache, "a", &spec);
    assert_ne!(changed, key, "the expanded include is part of the key");
    assert_eq!(changed, cache_key(&spec));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_undefined_macro_include_stands_for_every_sinc_beside_it() {
    let dir = scratch("undefined-macro");
    let spec = dir.join("a.slaspec");
    fs::write(&spec, b"@include \"$(NOWHERE)\"\n").expect("spec");
    fs::write(dir.join("x.sinc"), b"").expect("x");
    fs::write(dir.join("y.sinc"), b"").expect("y");
    let files = sources(&spec);
    assert!(files.contains(&dir.join("x.sinc")) && files.contains(&dir.join("y.sinc")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn creating_a_missing_include_invalidates_the_stamp() {
    let dir = scratch("missing-include");
    let spec = dir.join("a.slaspec");
    fs::write(&spec, b"@ifdef OPT\n@include \"opt.sinc\"\n@endif\n").expect("spec");
    let cache = dir.join("cache");
    current_key(&cache, "a", &spec);
    let stamp = stamp_path(&cache, "a", &spec);
    assert!(stamped_key(&stamp).is_some());
    fs::write(dir.join("opt.sinc"), b"").expect("opt");
    assert_eq!(
        stamped_key(&stamp),
        None,
        "a new include invalidates the stamp"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_stamp_from_an_older_format_is_not_trusted() {
    let dir = scratch("old-stamp");
    let spec = dir.join("a.slaspec");
    fs::write(&spec, b"").expect("spec");
    let stamp = dir.join("a.stamp");
    fs::write(&stamp, format!("{COMPILER_FINGERPRINT}\tdeadbeef\n")).expect("stamp");
    assert_eq!(stamped_key(&stamp), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ia64_counts_both_generated_tables() {
    let spec = repo_specs().join("IA64/data/languages/ia64_be32.slaspec");
    let files = sources(&spec);
    for name in [
        "ia64.sinc",
        "ia64_regs.sinc",
        "ia64_gen.sinc",
        "ia64_gen32.sinc",
    ] {
        assert!(
            files
                .iter()
                .any(|f| f.file_name().is_some_and(|n| n == name)),
            "{name} in {files:?}"
        );
    }
}

#[test]
fn a_sidecar_beside_an_image_outside_the_cache_is_ignored() {
    let dir = scratch("sidecar");
    let sla = dir.join("lang.sla");
    fs::write(&sla, b"compressed").unwrap();
    let mut unrelated = unlace_sleigh::slaformat::RAW_SLA_HEADER.to_vec();
    unrelated.extend_from_slice(b"not this image");
    fs::write(sla.with_extension("slr"), &unrelated).unwrap();
    assert_eq!(read_image(&sla).unwrap(), b"compressed");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn temporary_names_are_unique_within_a_process() {
    let path = Path::new("/cache/x86-abc.slr");
    let a = unique_temp(path);
    let b = unique_temp(path);
    assert_ne!(a, b);
    assert_eq!(a.parent(), path.parent());
}

#[cfg(unix)]
#[test]
fn symlinked_aliases_in_different_directories_keep_their_own_stamps() {
    let dir = scratch("alias");
    let (a, b) = (dir.join("a"), dir.join("b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let real = a.join("x.slaspec");
    fs::write(&real, b"@include \"x.sinc\"\n").unwrap();
    let alias = b.join("x.slaspec");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    assert_ne!(stamp_path(&dir, "x", &real), stamp_path(&dir, "x", &alias));
    let _ = fs::remove_dir_all(&dir);
}
