use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn prepare_recorded_without_a_recorded_list_does_nothing() {
    let root = std::env::temp_dir().join(format!(
        "vodka-prepare-empty-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join("pipelines")).unwrap();
    larp_gpu::pipeline::use_pipeline_cache(root.join("pipelines"));
    let report = larp_gpu::pipeline::prepare_recorded();
    assert_eq!(report, larp_gpu::pipeline::RecordedCounts::default());
    let _ = std::fs::remove_dir_all(root);
}
