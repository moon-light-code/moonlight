mod tests {
    use super::*;

    #[test]
    fn preparation_and_live_translation_choose_the_same_binding_abi() {
        for actual in ["vertex", "pixel", "compute", "mesh"] {
            for replacement in [None, Some(actual), Some("compute")] {
                for stripped in [false, true] {
                    let has = |stage: &str| replacement == Some(stage);
                    let live = use_replacement_abi(Some(actual), has, || unreachable!(), || stripped);
                    let offline = use_replacement_abi(None, has, || Some(actual), || stripped);
                    assert_eq!(live, replacement == Some(actual) && !stripped);
                    assert_eq!(offline, live);
                }
            }
        }
        assert!(!use_replacement_abi(None, |_| false, || unreachable!(), || unreachable!()));
    }

    struct Fixture {
        root: PathBuf,
        cache: ShaderCache,
        path: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("larp-shader-cache-{name}-{}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let cache = ShaderCache::new();
            cache.open(root.clone());
            // Compute the original converter's key independently of cache_key().
            let mut input = vec![3; 32];
            input.extend([1, 0]);
            input.extend([7; 32]);
            input.extend(b"container");
            let key = CacheKey::for_version("shader.dxil", 2, &input);
            let path = cache.disk.get().unwrap().path_for(&key);
            Self { root, cache, path }
        }

        fn key() -> CacheKey {
            cache_key(variant_id(Variant::Base), &[3; 32], true, false, &[7; 32], b"container")
        }

        fn failures(&self) -> u64 {
            self.cache.store_failures.load(Ordering::Relaxed)
        }

        fn load(
            &self,
            translate: impl FnOnce() -> Result<HostShader, String>,
        ) -> Result<HostShader, String> {
            self.cache.cached(b"container", Self::key, |bytes| {
                assert_eq!(bytes, b"container");
                translate()
            })
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn shader() -> HostShader {
        HostShader {
            stage: HwStage::Cs,
            dxil: vec![1, 2, 3, 4],
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: vec![2],
            root_srvs: vec![3],
            root_uavs: vec![4],
            root_indexed_views: Vec::new(),
            half_views: vec![(1, 2)],
            half_accesses: 1,
            lds_meetings: [3, 1],
            constant_reads: vec![(1, 2, 3, 4)],
            slot_views: vec![(2, 1)],
            promoted_cbvs: Vec::new(),
            promoted_srvs: Vec::new(),
            promoted_table_srvs: Vec::new(),
            promoted_bundle: 0,
            promoted_samplers: Vec::new(),
            promoted_table_uavs: Vec::new(),
            raw_uav_shift_base: 0,
            packed_shifts: false,
        }
    }

    #[test]
    fn unopened_cache_skips_probes_and_counts_only_requested_open_failure_once() {
        let fixture = Fixture::new("unavailable");
        let blocked = fixture.root.join("blocked");
        std::fs::write(&blocked, b"file").unwrap();
        let cache = ShaderCache::new();
        let no_key = || -> CacheKey { panic!("unexpected cache key computation") };
        assert_eq!(cache.cached_dxil(no_key), None);
        assert_eq!(cache.store_failures.load(Ordering::Relaxed), 0);
        cache.open(blocked.clone());
        cache.open(blocked);
        let result = cache.cached(b"container", no_key, |_| Ok(shader()));
        assert_eq!(result.unwrap(), shader());
        assert_eq!(cache.cached_dxil(no_key), None);
        assert_eq!(cache.store_failures.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn disk_probe_reads_only_the_persisted_variant_without_changing_stats() {
        let fixture = Fixture::new("probe");
        let cache = &fixture.cache;
        assert_eq!(cache.cached_dxil(Fixture::key), None);
        assert!(!fixture.path.exists());
        assert_eq!(fixture.load(|| Ok(shader())).unwrap(), shader());
        assert_eq!(cache.cached_dxil(Fixture::key), Some(shader().dxil));
        let normal = variant_id(Variant::Base);
        let quad = variant_id(Variant::Quad);
        let stripped = postfx_key([7; 32], Strips { dof: true, ..Strips::default() });
        for (id, wave, diagnostics, rules) in [
            (quad, true, false, [7; 32]),
            (normal, false, false, [7; 32]),
            (normal, true, true, [7; 32]),
            (normal, true, false, [8; 32]),
            (normal, true, false, stripped),
        ] {
            let key = || cache_key(id, &[3; 32], wave, diagnostics, &rules, b"container");
            assert_eq!(cache.cached_dxil(key), None);
        }
        let quad_key = || cache_key(quad, &[3; 32], true, false, &[7; 32], b"container");
        let mut masked = shader();
        masked.dxil = vec![8, 9];
        let disk = cache.disk.get().unwrap();
        let key = quad_key();
        disk.store(&key, &encode(&key, &masked)).unwrap();
        assert_eq!(cache.cached_dxil(quad_key), Some(masked.dxil));
        assert_eq!(cache.cached_dxil(Fixture::key), Some(shader().dxil));
        // A valid DXIL prefix with truncated metadata is not a usable entry.
        let mut corrupt = encode(&Fixture::key(), &shader());
        corrupt.truncate(corrupt.len() - blake3::OUT_LEN - 1);
        let digest = entry_digest(&Fixture::key(), &corrupt);
        corrupt.extend_from_slice(digest.as_bytes());
        std::fs::write(&fixture.path, &corrupt).unwrap();
        assert_eq!(cache.cached_dxil(Fixture::key), None);
        assert_eq!(std::fs::read(&fixture.path).unwrap(), corrupt);
        assert_eq!(cache.hits.load(Ordering::Relaxed), 0);
        assert_eq!(cache.misses.load(Ordering::Relaxed), 1);
        assert_eq!(fixture.failures(), 0);
        // The gameplay path can still translate again and repair the entry.
        assert_eq!(fixture.load(|| Ok(shader())).unwrap(), shader());
        assert_eq!(cache.cached_dxil(Fixture::key), Some(shader().dxil));
        assert_eq!(cache.misses.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn refused_lane_pairs_cannot_reuse_an_older_or_wave64_translation() {
        let fixture = Fixture::new("lane-pairs");
        let cache = &fixture.cache;
        // A loop barrier can require pairing even when no rule by hash applies.
        let key = |build, wave32| {
            cache_key(variant_id(Variant::Base), &[build; 32], wave32, false, &[0; 32], b"container")
        };
        let previous = || key(1, true);
        let wave64 = || key(2, false);
        let wave32 = || key(2, true);
        for existing in [previous(), wave64()] {
            cache.cached(b"container", || existing, |_| Ok(shader())).unwrap();
        }
        assert_eq!(cache.cached_dxil(wave32), None);
        let refused = cache.cached(b"container", wave32, |_| Err("lane pairs refused".into()));
        assert_eq!(refused.unwrap_err(), "lane pairs refused");
        assert_eq!(cache.cached_dxil(wave32), None);
        assert_eq!(cache.cached_dxil(wave64), Some(shader().dxil));
        assert_eq!(cache.cached_dxil(previous), Some(shader().dxil));
    }

    #[test]
    fn damaged_entries_miss_both_reads_and_rebuild_once() {
        let fixture = Fixture::new("integrity");
        let cache = &fixture.cache;
        let key = Fixture::key();
        assert_eq!(fixture.load(|| Ok(shader())).unwrap(), shader());
        let clean = std::fs::read(&fixture.path).unwrap();
        let (body, digest) = clean.split_last_chunk::<{ blake3::OUT_LEN }>().unwrap();
        assert!(body.starts_with(b"VSH5"));
        let expected = blake3::hash(&[&key.as_bytes()[..], body].concat());
        assert_eq!(digest, expected.as_bytes());

        // All three changes preserve the stage, lengths and list structure.
        let dxil_start = MAGIC.len() + 8; // stage and DXIL length
        assert_eq!(&body[dxil_start..dxil_start + 4], &shader().dxil[..]);
        let last_slot_entry = body.len() - 4;
        for offset in [dxil_start, last_slot_entry, body.len()] {
            let mut damaged = clean.clone();
            damaged[offset] ^= 1;
            std::fs::write(&fixture.path, &damaged).unwrap();
            assert_eq!(cache.cached_dxil(Fixture::key), None);
            assert_eq!(std::fs::read(&fixture.path).unwrap(), damaged);
            assert_eq!(fixture.load(|| Ok(shader())).unwrap(), shader());
            assert_eq!(std::fs::read(&fixture.path).unwrap(), clean);
            assert_eq!(cache.cached_dxil(Fixture::key), Some(shader().dxil));
            assert_eq!(fixture.load(|| panic!("expected warm hit")).unwrap(), shader());
        }
        assert_eq!(cache.misses.load(Ordering::Relaxed), 4);
        assert_eq!(cache.hits.load(Ordering::Relaxed), 3);
        assert_eq!(fixture.failures(), 0);
    }

    #[test]
    fn valid_base_and_quad_entries_cannot_be_swapped() {
        let fixture = Fixture::new("swapped");
        let cache = &fixture.cache;
        let disk = cache.disk.get().unwrap();
        let quad = || cache_key(variant_id(Variant::Quad), &[3; 32], true, false, &[7; 32], b"container");
        let mut masked = shader();
        masked.dxil[0] ^= 1;
        let base_bytes = encode(&Fixture::key(), &shader());
        let quad_bytes = encode(&quad(), &masked);
        assert_eq!(decode(&Fixture::key(), &base_bytes), Some(shader()));
        assert_eq!(decode(&quad(), &quad_bytes), Some(masked.clone()));
        disk.store(&Fixture::key(), &quad_bytes).unwrap();
        disk.store(&quad(), &base_bytes).unwrap();
        assert_eq!(cache.cached_dxil(Fixture::key), None);
        assert_eq!(cache.cached_dxil(quad), None);
        assert_eq!(fixture.load(|| Ok(shader())).unwrap(), shader());
        let rebuilt = cache.cached(b"container", quad, |_| Ok(masked.clone())).unwrap();
        assert_eq!(rebuilt, masked);
        assert_eq!(cache.cached_dxil(Fixture::key), Some(shader().dxil));
        assert_eq!(cache.cached_dxil(quad), Some(masked.dxil));
        assert_eq!(cache.misses.load(Ordering::Relaxed), 2);
        assert_eq!(cache.hits.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn truncated_and_legacy_entries_are_rejected() {
        let key = Fixture::key();
        let mut bytes = encode(&key, &shader());
        for end in 0..bytes.len() {
            assert!(decode(&key, &bytes[..end]).is_none(), "length {end}");
        }
        bytes.truncate(bytes.len() - blake3::OUT_LEN);
        bytes[..4].copy_from_slice(b"VSH1");
        assert!(decode(&key, &bytes).is_none());
        // Even a matching digest cannot make an unsupported format valid.
        let digest = entry_digest(&key, &bytes);
        bytes.extend_from_slice(digest.as_bytes());
        assert!(decode(&key, &bytes).is_none());
    }

    #[test]
    fn failed_publication_keeps_the_shader_and_retries_after_recovery() {
        let fixture = Fixture::new("blocked");
        // A regular file blocks creation of the shard even as administrator.
        let shard = fixture.path.parent().unwrap();
        std::fs::write(shard, b"blocked").unwrap();
        assert_eq!(fixture.load(|| Ok(shader())).unwrap(), shader());
        assert_eq!(fixture.failures(), 1);
        assert_eq!(fixture.cache.cached_dxil(Fixture::key), None);
        assert_eq!(
            fixture.load(|| Err("validation failed".into())).unwrap_err(),
            "validation failed"
        );
        assert_eq!(std::fs::read(shard).unwrap(), b"blocked");
        assert_eq!(fixture.failures(), 1);
        std::fs::remove_file(shard).unwrap();
        // The temporary file can now be written, but rename cannot replace a directory.
        std::fs::create_dir_all(&fixture.path).unwrap();
        assert_eq!(fixture.load(|| Ok(shader())).unwrap(), shader());
        assert_eq!(fixture.failures(), 2);
        assert_eq!(fixture.cache.cached_dxil(Fixture::key), None);
        std::fs::remove_dir(&fixture.path).unwrap();
        assert_eq!(std::fs::read_dir(shard).unwrap().count(), 0);
        assert_eq!(fixture.load(|| Ok(shader())).unwrap(), shader());
        assert_eq!(
            std::fs::read(&fixture.path).unwrap(),
            encode(&Fixture::key(), &shader())
        );
        assert_eq!(fixture.load(|| panic!("expected a hit")).unwrap(), shader());
        assert_eq!(fixture.cache.cached_dxil(Fixture::key), Some(shader().dxil));
        assert_eq!(fixture.failures(), 2);
    }

    #[test]
    fn invalid_entries_are_replaced_only_after_translation_succeeds() {
        let fixture = Fixture::new("corrupt");
        let mut corrupt = encode(&Fixture::key(), &shader());
        corrupt.pop();
        std::fs::create_dir_all(fixture.path.parent().unwrap()).unwrap();
        std::fs::write(&fixture.path, &corrupt).unwrap();
        assert_eq!(
            fixture.load(|| Err("bad shader".into())).unwrap_err(),
            "bad shader"
        );
        assert_eq!(std::fs::read(&fixture.path).unwrap(), corrupt);
        assert_eq!(fixture.load(|| Ok(shader())).unwrap(), shader());
        assert_eq!(fixture.load(|| panic!("expected repair")).unwrap(), shader());
    }

    #[test]
    fn concurrent_misses_return_whole_shaders_and_leave_one_readable_entry() {
        let fixture = Fixture::new("writers");
        // Both callers must have missed before either can publish.
        let translated = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    let result = fixture.load(|| {
                        translated.wait();
                        Ok(shader())
                    });
                    assert_eq!(result.unwrap(), shader());
                });
            }
        });
        assert_eq!(fixture.load(|| panic!("expected a hit")).unwrap(), shader());
        let shard = fixture.path.parent().unwrap();
        assert_eq!(std::fs::read_dir(shard).unwrap().count(), 1);
    }

    #[test]
    fn only_a_stripped_program_gets_a_key_of_its_own() {
        let none = Strips::default();
        // Nothing left out: the key part is the rules' own, as before the strips existed.
        assert_eq!(postfx_key([7; 32], none), [7; 32]);
        assert_eq!(postfx_key([0; 32], none), [0; 32]);
        let keys = [
            postfx_key([7; 32], Strips { vignette: true, ..none }),
            postfx_key([7; 32], Strips { gradient: true, ..none }),
            postfx_key([7; 32], Strips { dof: true, ..none }),
            postfx_key([7; 32], Strips { heat_haze: true, ..none }),
            postfx_key([7; 32], Strips { vignette: true, gradient: true, ..none }),
            postfx_key([7; 32], Strips { vignette: true, gradient: true, dof: true, heat_haze: true }),
        ];
        for (n, key) in keys.iter().enumerate() {
            assert_ne!(*key, [7; 32]);
            assert!(keys[n + 1..].iter().all(|other| other != key));
        }
        // And of the rules too.
        assert_ne!(postfx_key([8; 32], Strips { vignette: true, ..none }), keys[0]);
    }

    #[test]
    fn each_effect_left_out_is_its_own_strip() {
        let none = Strips::default();
        // Every effect kept, as by default: nothing is left out.
        assert_eq!(strips_of(true, true, true, true), none);
        assert!(!strips_of(true, true, true, true).any());
        assert_eq!(strips_of(false, true, true, true), Strips { dof: true, ..none });
        assert_eq!(strips_of(true, false, true, true), Strips { vignette: true, ..none });
        assert_eq!(strips_of(true, true, false, true), Strips { gradient: true, ..none });
        assert_eq!(strips_of(true, true, true, false), Strips { heat_haze: true, ..none });
        assert_eq!(
            strips_of(false, false, false, false),
            Strips { vignette: true, gradient: true, dof: true, heat_haze: true }
        );
    }

    #[test]
    fn a_shader_with_promoted_bindings_round_trips() {
        let mut s = shader();
        s.promoted_cbvs = vec![(128, 0, 2), (129, 1, 5)];
        s.promoted_srvs = vec![(160, 0, 3, 256)];
        s.promoted_table_srvs = vec![(0, 0, 1, 2), (1, 0, 2, 11), (2, 1, 0, 2), (3, 1, 1, 7), (5, 1, 4, 2)];
        s.promoted_bundle = 3;
        s.promoted_samplers = vec![(0, 2, 1, 4), (4, 2, 8, 2)];
        s.promoted_table_uavs = vec![(0, 1, 10, 11), (1, 1, 11, 2)];
        s.raw_uav_shift_base = 1;
        s.packed_shifts = true;

        let key = Fixture::key();
        let bytes = encode(&key, &s);
        assert_eq!(&bytes[..4], b"VSH5");
        assert_eq!(decode(&key, &bytes).as_ref(), Some(&s));
        assert_eq!(s.table_srv_split().0.len(), 2);
        assert_eq!(s.bundle_range(), Some((2, 4)));
        assert_eq!(larp_shader::emit::promoted_tables_of(5, 3, 2, 2), 6);

        let plain = HostShader {
            promoted_cbvs: Vec::new(),
            promoted_srvs: Vec::new(),
            promoted_table_srvs: Vec::new(),
            promoted_bundle: 0,
            promoted_samplers: Vec::new(),
            promoted_table_uavs: Vec::new(),
            raw_uav_shift_base: 0,
            packed_shifts: false,
            ..s
        };
        assert_eq!(decode(&key, &encode(&key, &plain)).as_ref(), Some(&plain));
        assert!(!plain.has_promotions());
    }
}
