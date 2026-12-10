//! The release feeds binary carries its security.txt (`src/security_txt.rs`), found the
//! way explorers and `query-security-txt` find it: between its begin and end markers.
//! Predict links Feeds for CPI only (`no-entrypoint`), so it must not carry a copy.

use mintbeam_integration_tests::fixtures::deployed_program_path;

const BEGIN: &str = "=======BEGIN SECURITY.TXT V1=======\0";
const END: &str = "=======END SECURITY.TXT V1=======\0";

#[test]
fn the_release_feeds_binary_carries_its_security_txt() {
    let elf: Vec<u8> = release_elf("mintbeam_feeds");
    let text: String = security_txt_of(&elf).expect("security.txt markers in mintbeam_feeds.so");
    let fields: Vec<&str> = text.split('\0').collect();
    let expected: Vec<&str> = vec![
        "name",
        "Mintbeam Feeds",
        "project_url",
        "https://mintbeam.io",
        "contacts",
        "link:https://github.com/mintbeam-labs/programs/security/advisories/new",
        "policy",
        "https://github.com/mintbeam-labs/programs/blob/main/SECURITY.md",
        "source_code",
        "https://github.com/mintbeam-labs/programs",
        "",
    ];
    assert_eq!(fields, expected);
}

#[test]
fn the_predict_binary_carries_no_copy_of_the_feeds_security_txt() {
    let elf: Vec<u8> = release_elf("mintbeam_predict");
    let found: Option<String> = security_txt_of(&elf);
    assert!(
        found.is_none(),
        "mintbeam_predict.so carries {found:?}, expected none"
    );
}

/// The fields between the markers, `\0`-separated, or `None` when the ELF has none.
fn security_txt_of(elf: &[u8]) -> Option<String> {
    let start: usize = position(elf, BEGIN.as_bytes())? + BEGIN.len();
    let length: usize = position(&elf[start..], END.as_bytes())?;
    Some(String::from_utf8_lossy(&elf[start..start + length]).into_owned())
}

fn position(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn release_elf(name: &str) -> Vec<u8> {
    let path = deployed_program_path(name);
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{}: {e}, expected the anchor build output", path.display()))
}
