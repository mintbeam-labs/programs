//! Deployment artifacts must use the common cluster ABI and exclude test doubles.

use mintbeam_integration_tests::fixtures::{
    deployed_program_path, release_feeds_path, workspace_root,
};

#[test]
fn both_release_programs_use_sbpf_v3() {
    for name in ["mintbeam_feeds", "mintbeam_predict"] {
        let path = deployed_program_path(name);
        let elf: Vec<u8> = std::fs::read(&path).expect("release ELF from scripts/test.sh");
        assert_eq!(&elf[..4], b"\x7fELF", "{} must be ELF", path.display());
        assert_eq!(&elf[48..52], &3u32.to_le_bytes(), "{name} must use SBPF v3");
    }
}

/// The mainnet build (`build_mainnet_feeds` in scripts/toolchain.sh) is SBPF v3 too and,
/// like the devnet release, has no mock decoder: the mock oracle's id is nowhere in it.
#[test]
fn the_mainnet_feeds_build_is_sbpf_v3_without_the_mock_oracle() {
    let path = workspace_root().join("target/mainnet/mintbeam_feeds.so");
    let elf: Vec<u8> = std::fs::read(&path).expect("mainnet ELF from scripts/test.sh");
    assert_eq!(
        &elf[48..52],
        &3u32.to_le_bytes(),
        "mainnet feeds must use SBPF v3"
    );
    let mock = mock_oracle::ID.to_bytes();
    assert!(
        !elf.windows(32).any(|window| window == mock),
        "{} must not carry the mock oracle id {}",
        path.display(),
        mock_oracle::ID
    );
}

/// The release feeds these tests load carries the id it will answer to: devnet's, or with
/// the `mainnet` feature the mainnet id (audit F-11: checked before anything is signed).
#[test]
fn the_release_feeds_build_embeds_the_id_these_tests_load_it_at() {
    let path = release_feeds_path();
    let elf: Vec<u8> = std::fs::read(&path).expect("release ELF from scripts/test.sh");
    let id = mintbeam_feeds::ID.to_bytes();
    assert!(
        elf.windows(32).any(|window| window == id),
        "{} must carry {}",
        path.display(),
        mintbeam_feeds::ID
    );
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
