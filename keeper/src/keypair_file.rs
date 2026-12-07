//! Load the keeper's keypair from the path given on the command line. The user's own
//! Solana config folder is refused outright: the keeper only uses keys made for it.

use std::path::Path;

use solana_keypair::Keypair;

/// Path fragment of the Solana CLI's personal config folder.
const PERSONAL_SOLANA_CONFIG: &str = "/.config/solana/";

/// Example: `let keeper = load_keypair(Path::new(".keys/devnet-deployer.json"))?;`
pub fn load_keypair(path: &Path) -> Result<Keypair, String> {
    let shown = path.display();
    if path.to_string_lossy().contains(PERSONAL_SOLANA_CONFIG) {
        return Err(format!("keypair '{shown}' is in the personal Solana config, expected a key made for the keeper"));
    }
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("reading keypair '{shown}': {e}"))?;
    keypair_from_json(&text).map_err(|e| format!("keypair '{shown}': {e}"))
}

/// A keypair from the Solana CLI's JSON format: an array of 64 bytes.
///
/// Example: `keypair_from_json("[1,2,…]")?`.
pub fn keypair_from_json(text: &str) -> Result<Keypair, String> {
    let bytes: Vec<u8> =
        serde_json::from_str(text).map_err(|_| "expected a JSON array of 64 bytes".to_string())?;
    if bytes.len() != 64 {
        return Err(format!("{} bytes, expected 64", bytes.len()));
    }
    Keypair::try_from(&bytes[..])
        .map_err(|_| "64 bytes that are not a valid ed25519 keypair".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_signer::Signer;

    #[test]
    fn a_cli_keypair_file_round_trips() {
        let original = Keypair::new();
        let text = serde_json::to_string(&original.to_bytes().to_vec()).unwrap();
        assert_eq!(
            keypair_from_json(&text).unwrap().pubkey(),
            original.pubkey()
        );
    }

    #[test]
    fn the_personal_solana_config_is_refused_before_reading() {
        let error = load_keypair(Path::new("/home/someone/.config/solana/id.json")).unwrap_err();
        assert!(error.contains("personal Solana config"), "{error}");
    }

    #[test]
    fn malformed_files_say_what_was_expected() {
        assert!(keypair_from_json("[1,2,3]")
            .unwrap_err()
            .contains("3 bytes, expected 64"));
        assert!(keypair_from_json("{}")
            .unwrap_err()
            .contains("JSON array of 64 bytes"));
    }
}
