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

fn translator_input(source: &str) -> Vec<u8> {
    normalized(source)
}

// The cache feeds its own source into the key. Only undo the machinery
// above, leaving the full encoding, translation and key code in the stream.
fn cache_input(source: &str) -> Vec<u8> {
    let text = String::from_utf8(normalized(source)).expect("normalized Rust source");
    let text = storage_input(text);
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

// Only the three blocks moved by #2102 need their historical bytes.
// Keep hashing the live code around them. In particular a change to
// cache_key(), the format or encode/decode must never reuse the old key.
fn storage_input(text: String) -> String {
    const STORE: &str = r#"include!("shader_cache_store.rs");"#;
    const TESTS: &str = r#"include!("shader_cache_tests.rs");"#;
    const FORMAT: &str = "const MAGIC:";
    if !text.contains(STORE) || !text.contains(TESTS) || !text.contains(FORMAT) {
        return text;
    }
    let old = |source| String::from_utf8(normalized(source)).expect("v0.7.3 Rust source");
    let state = old(include_str!("v073/state.txt"));
    let io = old(include_str!("v073/io.txt"));
    let tests = old(include_str!("v073/tests.txt"));
    text.replacen(STORE, &state, 1)
        .replacen(FORMAT, &format!("{io} {FORMAT}"), 1)
        .replacen(TESTS, &tests, 1)
}

#[test]
fn storage_split_keeps_surrounding_code_in_the_key() {
    let source = r#"include!("shader_cache_store.rs"); fn key() { host(); } const MAGIC: u32 = 1; #[cfg(test)] include!("shader_cache_tests.rs");"#;
    let before = cache_input(source);
    assert_eq!(
        before,
        cache_input(&source.replace("fn key", "/* note */ fn    key"))
    );
    assert_ne!(before, cache_input(&source.replace("host()", "other()")));
    assert_ne!(before, cache_input(&source.replace("u32 = 1", "u32 = 2")));
    assert_ne!(
        before,
        cache_input(&source.replace("shader_cache_store", "other_store"))
    );
}
