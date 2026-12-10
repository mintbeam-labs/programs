//! The program's security.txt (`solana-security-txt`): who to tell about a vulnerability,
//! read from the deployed binary by explorers and `query-security-txt`. Only the program's
//! own build embeds it; a crate that links Feeds for CPI (`no-entrypoint`, as
//! `mintbeam_predict` does) must not carry a second copy. No person or address of anyone
//! is named here: reports go through the repository's private vulnerability reporting.

#[cfg(not(feature = "no-entrypoint"))]
solana_security_txt::security_txt! {
    name: "Mintbeam Feeds",
    project_url: "https://mintbeam.io",
    contacts: "link:https://github.com/mintbeam-labs/programs/security/advisories/new",
    policy: "https://github.com/mintbeam-labs/programs/blob/main/SECURITY.md",
    source_code: "https://github.com/mintbeam-labs/programs"
}
