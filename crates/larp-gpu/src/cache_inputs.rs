// Included by shader_cache.rs. Changes to the compatibility code itself
// must not recursively change the source being fingerprinted.
#[doc(hidden)]
pub fn source_prefix() -> blake3::Hasher {
    let mut hash = blake3::Hasher::new();
    for source in larp_shader::sources() {
        feed_source(&mut hash, &translator_input(source));
    }
    feed_source(&mut hash, &cache_input(include_str!("shader_cache.rs")));
    hash
}

fn feed_source(hash: &mut blake3::Hasher, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

// The v0.7.3 release embedded LF sources. Even inside continued
// string literals a CR from a Windows checkout must not enter the key.
fn normalized(source: &str) -> Vec<u8> {
    if source.contains("\r\n") {
        normalize_lf(&source.replace("\r\n", "\n"))
    } else {
        normalize_lf(source)
    }
}

const GLASS_POLICY: [&str; 4] = [
    "GlassExclusions, ",
    r#"if word == "glass-exclusions" { return (KillsGoOn::GlassExclusions, Vec::new()); } "#,
    "KillsGoOn::GlassExclusions => default && !matches!(hash, 0xb375_6505_5f2f_7d3b | 0xc5d4_ff74_b695_d1f2), ",
    r#"KillsGoOn::GlassExclusions => default.then(|| "glass-exclusions".to_owned()), "#,
];

fn translator_input(source: &str) -> Vec<u8> {
    let bytes = normalized(source);
    if !source.contains("GlassExclusions") || !source.contains("enum KillsGoOn") {
        return bytes;
    }
    // #2198 already gives the active AMD policy its own settings suffix.
    // Match just its four additions, never a digest of the entire emitter.
    // On partial matches keep the complete input, including unknown policies.
    let mut text = String::from_utf8(bytes).expect("normalized Rust source");
    for addition in GLASS_POLICY {
        let Some(at) = text.find(addition) else {
            return normalized(source);
        };
        text.replace_range(at..at + addition.len(), "");
    }
    // Ignore only the added unit test within the existing test-only module.
    const MODULE: &str = "#[cfg(test)] mod kills_go_on_tests {";
    const TEST: &str = "#[test] fn glass_exclusions_are_scoped_and_have_a_distinct_cache_key() {";
    if let Some(module) = text.find(MODULE)
        && let Some(offset) = text[module..].find(TEST)
    {
        let start = module + offset;
        if let Some(end) = text[start..].find("} #[test] fn rdna_exclusions_") {
            text.replace_range(start..start + end + 2, "");
        }
    }
    text.into_bytes()
}

#[test]
fn unknown_glass_policy_changes_remain_in_the_key() {
    let source = include_str!("../../larp-shader/src/emit/mod.rs");
    let changed = source.replace("0xb375_6505_5f2f_7d3b", "0xb375_6505_5f2f_7d3c");
    assert_ne!(translator_input(source), translator_input(&changed));
    assert_eq!(
        translator_input(source),
        translator_input(&format!("// note\n{source}"))
    );
    assert_eq!(
        translator_input(source),
        translator_input(&source.replace("\r\n", "\n"))
    );
}

#[test]
fn glass_policy_is_all_or_nothing_and_unrelated_edits_stay_visible() {
    // Exercise the compatibility path even before #2198 lands.
    let base = "enum KillsGoOn { ByHost }";
    let with = format!("enum KillsGoOn {{ {}ByHost }}", GLASS_POLICY.concat());
    assert_eq!(translator_input(&with), normalized(base));
    let unknown = with.replace("0xc5d4_ff74_b695_d1f2", "0xc5d4_ff74_b695_d1f3");
    assert_eq!(translator_input(&unknown), normalized(&unknown));
    assert_ne!(translator_input(&unknown), normalized(base));
    assert_ne!(
        translator_input(&with.replace("ByHost", "Changed")),
        normalized(base)
    );
}

// The cache feeds its own source into the key. Only undo the machinery
// above, leaving the full encoding, translation and key code in the stream.
fn cache_input(source: &str) -> Vec<u8> {
    let text = String::from_utf8(normalized(source)).expect("normalized Rust source");
    text.replacen(
        "fn normalize_lf(source: &str) -> Vec<u8> {",
        "fn hash_source_normalized(hash: &mut blake3::Hasher, source: &str) {",
        1,
    ).replacen(
        r#"norm } include!("cache_inputs.rs");"#,
        "hash.update(&(norm.len() as u64).to_le_bytes()); hash.update(&norm); }",
        1,
    ).replacen(
        "let mut hash = source_prefix();",
        r#"let mut hash = blake3::Hasher::new(); for source in larp_shader::sources().iter().copied().chain([include_str!("shader_cache.rs")]) { hash_source_normalized(&mut hash, source); }"#,
        1,
    ).into_bytes()
}

#[cfg(test)]
mod release_cache_tests {
    use super::*;

    #[test]
    fn comments_are_inert_but_key_edits_are_not() {
        let src = include_str!("shader_cache.rs");
        let before = cache_input(src);
        assert_eq!(before, cache_input(&format!("// note\n{src}")));
        assert_eq!(
            before,
            cache_input(&src.replace("\r\n", "\n").replace('\n', "\r\n"))
        );
        assert_ne!(
            before,
            cache_input(&src.replace("for_version(id, 2", "for_version(id, 3"))
        );
    }

    #[test]
    fn reads_v073_entry_without_translation() {
        // Generated on 8ae22b02 with tests::shader(), the original source
        // prefix and a fixed suffix in place of hardware-dependent settings.
        const ENTRY: &[u8] = &[
            86, 83, 72, 53, 7, 0, 0, 0, 4, 0, 0, 0, 1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            1, 0, 0, 0, 2, 1, 0, 0, 0, 3, 1, 0, 0, 0, 4, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0,
            0, 0, 1, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0,
            0, 4, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 213, 224, 134, 183, 175,
            35, 253, 244, 109, 76, 23, 16, 23, 190, 224, 235, 125, 215, 137, 233, 96, 246, 131,
            126, 178, 86, 206, 168, 246, 115, 177, 121,
        ];
        let old = blake3::Hash::from_hex(
            "b2ce24b86357f42813cc37e8f9200af86f6b57bf590e9841d613900e8881340c",
        )
        .unwrap();
        let key = |build: &blake3::Hash| {
            cache_key(
                "shader.dxil",
                build.as_bytes(),
                true,
                false,
                &[7; 32],
                b"container",
            )
        };
        let dir = std::env::temp_dir().join(format!(
            "vodka-release-entry-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let disk = Cache::open(dir.clone()).unwrap();
        disk.store(&key(&old), ENTRY).unwrap();
        drop(disk);
        let reopened = ShaderCache::new();
        reopened.open(dir.clone());
        let mut current = source_prefix();
        current.update(b"fixed test host");
        let hit = reopened
            .cached(
                b"container",
                || key(&current.finalize()),
                |_| panic!("unexpected retranslation"),
            )
            .unwrap();
        assert_eq!(hit.dxil, [1, 2, 3, 4]);
        assert_eq!(reopened.hits.load(Ordering::Relaxed), 1);
        assert_eq!(reopened.misses.load(Ordering::Relaxed), 0);
        current.update(b"changed setting");
        assert_eq!(reopened.cached_dxil(|| key(&current.finalize())), None);
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
