//! Snapshot of the ordering constraints at submission, not a measurement
//! of whether the GPU was blocked when the device was removed.
#[derive(Clone, Copy)]
pub(super) struct Context {
    pub submission: u64,
    pub queue: &'static str,
    pub fence: u64,
    pub peer: &'static str,
    pub title_after: u64,
    pub waited_through: u64,
}

impl Context {
    pub(super) fn describe(self, marker: &str) -> String {
        let pass = classify(marker);
        format!(
            "; pass={pass} submission={} queue={} fence={} peer={} title_after={} waited_through={}",
            self.submission, self.queue, self.fence, self.peer, self.title_after, self.waited_through
        )
    }
}

// Names established by ZERO_GS_RECT_VS in pipeline/host.rs. Keep the
// original shader marker in the report for unclassified programs.
fn classify(marker: &str) -> &'static str {
    for token in marker.split(|c: char| !c.is_ascii_hexdigit()) {
        match token {
            "1d7b30217b395cd8" | "23f70fe3863757dc" | "25ebc92075b62822" | "72c739b61097456d" => return "tiled-lighting",
            "e732a8b4bea4c0dd" => return "depth-of-field-composite",
            _ => {}
        }
    }
    if marker.contains("sharpening (ours)") {
        "sharpen"
    } else if marker.contains("[compute ") {
        "compute"
    } else if marker.contains("[mesh ") {
        "mesh"
    } else if marker.contains("[vertex ") {
        "raster"
    } else {
        "unknown"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pass_context_keeps_unknown_programs_distinct() {
        assert_eq!(classify("draw [vertex 1d7b30217b395cd8, pixel abc]"), "tiled-lighting");
        assert_eq!(classify("draw [vertex e732a8b4bea4c0dd]"), "depth-of-field-composite");
        assert_eq!(classify("dispatch [compute b4db8c3785b6fbc5]"), "compute");
        assert_eq!(classify("[mesh 123]"), "mesh");
        assert_eq!(classify("[vertex 123]"), "raster");
        assert_eq!(classify("sharpening (ours)"), "sharpen");
        assert_eq!(classify(""), "unknown");
        let context = Context {
            submission: 9, queue: "graphics", fence: 60, peer: "compute",
            title_after: 12, waited_through: 15,
        };
        assert!(context.describe("").contains("peer=compute title_after=12 waited_through=15"));
    }
}
