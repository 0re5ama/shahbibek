use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::Sha256;
use sqlx::PgPool;
use std::{fs::OpenOptions, io::Write, time::UNIX_EPOCH};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub type Token = [u8; 32];
const SEED_BYTES: usize = 20;
const NONCE_BYTES: usize = 24;
const SEED_DOMAIN: &[u8] = b"shahbibek/totp-seed/v1";

#[derive(sqlx::FromRow)]
pub struct Credential {
    pub encrypted_seed: Vec<u8>,
    pub last_used_step: i64,
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("operating system randomness unavailable");
    bytes
}

pub fn random_token() -> Token {
    random_bytes()
}

pub fn mac(key: &Token, domain: &[u8], payload: &[u8]) -> Token {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC accepts this key length");
    mac.update(domain);
    mac.update(&[0]);
    mac.update(payload);
    mac.finalize().into_bytes().into()
}

fn cipher(key: &Token) -> XChaCha20Poly1305 {
    let key = Zeroizing::new(mac(key, SEED_DOMAIN, b""));
    XChaCha20Poly1305::new((&*key).into())
}

fn encrypt(seed: &[u8; SEED_BYTES], key: &Token) -> Result<Vec<u8>, &'static str> {
    let nonce: [u8; NONCE_BYTES] = random_bytes();
    let ciphertext = cipher(key)
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: seed,
                aad: SEED_DOMAIN,
            },
        )
        .map_err(|_| "Could not encrypt the TOTP seed")?;
    Ok([nonce.as_slice(), &ciphertext].concat())
}

pub fn decrypt(encrypted: &[u8], key: &Token) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let (nonce, ciphertext) = encrypted
        .split_at_checked(NONCE_BYTES)
        .ok_or("Invalid encrypted TOTP seed")?;
    let seed = Zeroizing::new(
        cipher(key)
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: SEED_DOMAIN,
                },
            )
            .map_err(|_| "Could not decrypt the TOTP seed")?,
    );
    if seed.len() != SEED_BYTES {
        return Err("Invalid encrypted TOTP seed");
    }
    Ok(seed)
}

pub fn valid_code(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn current_step() -> Result<i64, &'static str> {
    let seconds = UNIX_EPOCH
        .elapsed()
        .map_err(|_| "System clock precedes the Unix epoch")?
        .as_secs();
    Ok((seconds / 30) as i64)
}

fn code_at(seed: &[u8], step: i64) -> Zeroizing<[u8; 6]> {
    let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(seed).expect("HMAC accepts any seed length");
    mac.update(&step.to_be_bytes());
    let bytes = mac.finalize().into_bytes();
    let offset = usize::from(bytes[19] & 0x0f);
    let mut number =
        u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
    let mut code = Zeroizing::new([b'0'; 6]);
    for digit in code.iter_mut().rev() {
        *digit += (number % 10) as u8;
        number /= 10;
    }
    code
}

pub fn matching_step(seed: &[u8], code: &str, current: i64) -> Option<i64> {
    let mut matched = None;
    for step in current.saturating_sub(1).max(0)..=current + 1 {
        if bool::from(code_at(seed, step).as_slice().ct_eq(code.as_bytes())) {
            matched = Some(step);
        }
    }
    matched
}

pub async fn setup(pool: &PgPool, key: &Token) -> Result<(), &'static str> {
    let previous: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT encrypted_seed FROM auth_totp_credential WHERE singleton")
            .fetch_optional(pool)
            .await
            .map_err(|_| "TOTP credential unavailable; run migrations first")?;
    let seed = Zeroizing::new(random_bytes::<SEED_BYTES>());
    let encoded = Zeroizing::new(BASE32_NOPAD.encode(seed.as_slice()));
    // Write the provisioning secret only to the controlling terminal.
    let mut terminal = OpenOptions::new()
        .write(true)
        .open("/dev/tty")
        .map_err(|_| "TOTP setup requires an interactive terminal")?;
    writeln!(
        terminal,
        "Add a time-based account named shahbibek in your authenticator (SHA-1, six digits, 30 seconds).\nSetup key: {}",
        encoded.as_str(),
    )
    .map_err(|_| "Could not write to the terminal")?;
    drop(encoded);
    let code = Zeroizing::new(
        rpassword::prompt_password("Enter the current six-digit authenticator code: ")
            .map_err(|_| "Could not read from the terminal")?,
    );
    confirm_and_rotate(pool, key, &seed, &code, previous.as_deref()).await
}

pub async fn confirm_and_rotate(
    pool: &PgPool,
    key: &Token,
    seed: &[u8; SEED_BYTES],
    code: &str,
    previous: Option<&[u8]>,
) -> Result<(), &'static str> {
    if !valid_code(code) {
        return Err("Confirmation requires six ASCII digits");
    }
    let step =
        matching_step(seed, code, current_step()?).ok_or("Confirmation code did not match")?;
    let encrypted = encrypt(seed, key)?;
    let failure = "TOTP credential update failed";
    let mut tx = pool.begin().await.map_err(|_| failure)?;
    let updated = sqlx::query(
        "INSERT INTO auth_totp_credential (encrypted_seed, last_used_step)
         SELECT $1, $2
         WHERE $3::bytea IS NULL OR EXISTS (SELECT 1 FROM auth_totp_credential WHERE singleton)
         ON CONFLICT (singleton) DO UPDATE
         SET encrypted_seed = EXCLUDED.encrypted_seed, last_used_step = EXCLUDED.last_used_step
         WHERE auth_totp_credential.encrypted_seed = $3",
    )
    .bind(encrypted)
    .bind(step)
    .bind(previous)
    .execute(&mut *tx)
    .await
    .map_err(|_| failure)?
    .rows_affected();
    if updated != 1 {
        return Err("The TOTP credential changed during setup; start again");
    }
    sqlx::query("DELETE FROM auth_totp_session")
        .execute(&mut *tx)
        .await
        .map_err(|_| "Session revocation failed")?;
    tx.commit().await.map_err(|_| failure)
}

#[cfg(test)]
pub fn test_code(seed: &[u8], step: i64) -> String {
    std::str::from_utf8(code_at(seed, step).as_slice())
        .unwrap()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_vectors_truncated_to_six_digits() {
        let seed = b"12345678901234567890";
        for (unix_time, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            let step = unix_time / 30;
            assert_eq!(matching_step(seed, code, step), Some(step));
            assert_eq!(matching_step(seed, code, step + 1), Some(step));
            assert_eq!(matching_step(seed, code, step - 1), Some(step));
            assert_eq!(matching_step(seed, code, step + 2), None);
        }
    }

    #[test]
    fn encryption_authenticates_and_uses_fresh_nonces() {
        let seed = [42; SEED_BYTES];
        let key = [7; 32];
        let mut encrypted = encrypt(&seed, &key).unwrap();
        assert_ne!(encrypted, encrypt(&seed, &key).unwrap());
        assert_eq!(decrypt(&encrypted, &key).unwrap().as_slice(), seed);
        assert!(decrypt(&encrypted, &[8; 32]).is_err());
        encrypted[NONCE_BYTES] ^= 1;
        assert!(decrypt(&encrypted, &key).is_err());
    }
}
