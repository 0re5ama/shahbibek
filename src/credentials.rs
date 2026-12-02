use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::SaltString,
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use sqlx::PgPool;
use subtle::ConstantTimeEq;
use unicode_general_category::{GeneralCategory, get_general_category};
use zeroize::Zeroizing;

pub const MIN_LENGTH: usize = 12;
pub const MAX_LENGTH: usize = 30;
pub type Token = [u8; 32];

#[derive(sqlx::FromRow)]
pub struct Credential {
    pub password_hash: String,
    verifier_tag: Vec<u8>,
    sequence_length: i16,
}

impl Credential {
    pub fn candidate<'a>(&self, suffix: &'a str, key: &Token) -> Option<&'a str> {
        let (index, _) = suffix
            .char_indices()
            .rev()
            .nth(self.sequence_length as usize - 1)?;
        let candidate = &suffix[index..];
        // Argon2 is reserved for candidates which pass this keyed comparison.
        let tag = mac(key, b"sequence/v1", candidate.as_bytes());
        bool::from(tag.ct_eq(self.verifier_tag.as_slice())).then_some(candidate)
    }

    pub fn verify(&self, candidate: &str) -> bool {
        PasswordHash::new(&self.password_hash)
            .is_ok_and(|hash| argon().verify_password(candidate.as_bytes(), &hash).is_ok())
    }

    #[cfg(test)]
    pub fn for_test(input: &str, key: &Token) -> Self {
        Self {
            password_hash: String::new(),
            verifier_tag: mac(key, b"sequence/v1", input.as_bytes()).to_vec(),
            sequence_length: input.chars().count() as i16,
        }
    }
}

pub fn random_token() -> Token {
    let mut token = [0; 32];
    // CSPRNG failure is unrecoverable. Never fall back to predictable identifiers.
    getrandom::fill(&mut token).expect("operating system randomness unavailable");
    token
}

pub fn mac(key: &Token, domain: &[u8], payload: &[u8]) -> Token {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts this key length");
    mac.update(domain);
    mac.update(&[0]);
    mac.update(payload);
    mac.finalize().into_bytes().into()
}

pub fn printable(character: char) -> bool {
    use GeneralCategory::*;
    !matches!(
        get_general_category(character),
        Control | Format | Unassigned | PrivateUse | Surrogate | LineSeparator | ParagraphSeparator
    )
}

fn argon() -> Argon2<'static> {
    Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        Params::new(65_536, 3, 1, Some(32)).expect("valid Argon2 parameters"),
    )
}

pub async fn rotate(
    pool: &PgPool,
    key: &Token,
    input: Zeroizing<String>,
) -> Result<(), &'static str> {
    let length = input.chars().count();
    if !(MIN_LENGTH..=MAX_LENGTH).contains(&length) || !input.chars().all(printable) {
        return Err("Sequence must contain 12 to 30 printable characters");
    }
    let tag = mac(key, b"sequence/v1", input.as_bytes());
    let hash = tokio::task::spawn_blocking(move || {
        let salt = SaltString::encode_b64(&random_token()).expect("valid salt");
        argon()
            .hash_password(input.as_bytes(), &salt)
            .map(|hash| hash.to_string())
    })
    .await
    .map_err(|_| "Hashing unavailable")?
    .map_err(|_| "Hashing failed")?;

    let mut tx = pool.begin().await.map_err(|_| "Credential update failed")?;
    sqlx::query(
        "INSERT INTO auth_credential (password_hash, verifier_tag, sequence_length)
         VALUES ($1, $2, $3)
         ON CONFLICT (singleton) DO UPDATE SET
           password_hash = EXCLUDED.password_hash, verifier_tag = EXCLUDED.verifier_tag,
           sequence_length = EXCLUDED.sequence_length",
    )
    .bind(hash)
    .bind(tag)
    .bind(length as i16)
    .execute(&mut *tx)
    .await
    .map_err(|_| "Credential update failed")?;
    sqlx::query("DELETE FROM auth_session")
        .execute(&mut *tx)
        .await
        .map_err(|_| "Session revocation failed")?;
    sqlx::query("DELETE FROM auth_attempt WHERE outcome = 'authenticated'")
        .execute(&mut *tx)
        .await
        .map_err(|_| "Attempt reset failed")?;
    tx.commit().await.map_err(|_| "Credential update failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_contiguous_suffix_with_noise_and_unicode() {
        let key = [9; 32];
        let secret = "some Sequenceπ";
        let credential = Credential::for_test(secret, &key);
        assert_eq!(
            credential.candidate("pre some Sequenceπ", &key),
            Some(secret)
        );
        assert_eq!(credential.candidate("pre someXSequenceπ", &key), None);
        assert_eq!(credential.candidate("some Sequenceπ!", &key), None);
        assert_eq!(credential.candidate("some Sequenceπ", &[1; 32]), None);
        assert!(!printable('\u{200d}'));
        assert!(!printable('\n'));
        assert!(printable(' '));
        assert!(printable('π'));
    }
}
