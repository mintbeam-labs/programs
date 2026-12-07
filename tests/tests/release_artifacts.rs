//! Deployment artifacts must use the common cluster ABI and exclude test doubles.

use mintbeam_integration_tests::fixtures::{deployed_program_path, workspace_root};

#[test]
fn both_release_programs_use_sbpf_v3() {
    for name in ["mintbeam_feeds", "mintbeam_predict"] {
        let path = deployed_program_path(name);
        let elf: Vec<u8> = std::fs::read(&path).expect("release ELF from scripts/test.sh");
        assert_eq!(&elf[..4], b"\x7fELF", "{} must be ELF", path.display());
        assert_eq!(&elf[48..52], &3u32.to_le_bytes(), "{name} must use SBPF v3");
    }
}

#[test]
fn mock_oracle_stays_out_of_anchor_and_deploy_artifacts() {
    let anchor: String = std::fs::read_to_string(workspace_root().join("Anchor.toml"))
        .expect("workspace Anchor.toml");
    let settings: String = anchor
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();
    assert!(
        !settings.contains("mock_oracle"),
        "Anchor must only build release programs"
    );
    assert!(
        !deployed_program_path("mock_oracle").exists(),
        "mock oracle is test-only"
    );
}
