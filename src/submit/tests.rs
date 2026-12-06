use super::*;
use copy::Outcome;
use records::{File, Manifest};
use sha2::{Digest, Sha256};

#[test]
fn source_copy_document_matches_independent_vector() {
    let id = "v-20261124T153012345Z-1a2b3c4d";
    let outcome = Outcome {
        manifest: Manifest {
            stage: None,
            id: id.into(),
            problem: "local:p".into(),
            created_at: "2026-11-24T15:30:12.345Z".into(),
            language: "cpp".into(),
            files: vec![File {
                path: "main.cpp".into(),
                sha256: format!("{:x}", Sha256::digest(b"source\n")),
                bytes: 7,
            }],
        },
        path: PathBuf::from(format!("/workspace/.cpforge/submit/p/{id}/files/main.cpp")),
        current: true,
        clipboard: clipboard::Clipboard::NotRequested,
        warnings: Vec::new(),
    };
    assert_eq!(
        crate::report::wire::encode_submit("unix", &outcome, None).unwrap(),
        include_bytes!("../../tests/fixtures/submit/submit.json")
    );
}

#[test]
fn version_ids_require_calendar_ranges_and_exact_lowercase_hex_width() {
    assert!(valid_id("v-20261124T153012345Z-1a2b3c4d"));
    for id in [
        "v-20261124T153012345Z-1A2B3C4D",
        "v-20261124T153012345Z-1a2b3c4",
        "v-20261124T153012345Z-1a2b3c4d5",
        "v-20261124T153012345-1a2b3c4d",
        "v-20261324T153012345Z-1a2b3c4d",
        "v-20260230T153012345Z-1a2b3c4d",
        "v-20261124T153060345Z-1a2b3c4d",
    ] {
        assert!(!valid_id(id), "{id}");
    }
}

#[test]
fn long_portable_paths_exceed_the_manifest_cap_in_both_modes() {
    let directories = (0..9)
        .map(|k| format!("d{k}{}", "x".repeat(238)))
        .collect::<Vec<_>>()
        .join("/");
    let files: Vec<_> = (0..256)
        .map(|index| {
            let path = format!("{directories}/f{index:03}{}", "y".repeat(247));
            assert_eq!(path.len(), 2420);
            File {
                path,
                sha256: "f".repeat(64),
                bytes: 1,
            }
        })
        .collect();
    let mut manifest = Manifest {
        id: "v-20261124T153012345Z-1a2b3c4d".into(),
        problem: "local:p".into(),
        created_at: "2026-11-24T15:30:12.345Z".into(),
        language: "cpp".into(),
        files,
        stage: None,
    };
    let source_bytes = manifest.render().len();
    assert!(source_bytes > 1024 * 1024);
    assert_eq!(
        manifest.render_bounded(),
        Err("submission manifest too large")
    );
    manifest.stage = Some(Box::new(records::StageManifest {
        test: None,
        profile: None,
        job: "20261124153012345-0123456789abcdef".into(),
        judge: None,
        program: PathBuf::from("distill"),
        spec_sha256: "f".repeat(64),
        version: "unpinned".into(),
        probe_program: None,
        inputs: manifest.files.clone(),
        solutions: manifest.files.iter().map(|f| f.path.clone()).collect(),
        primary: None,
    }));
    assert!(manifest.render().len() > source_bytes);
    assert_eq!(
        manifest.render_bounded(),
        Err("submission manifest too large")
    );
}
