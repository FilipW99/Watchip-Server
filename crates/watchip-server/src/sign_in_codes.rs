//! Signing in with a code, for TVs and other devices where typing a
//! password with a remote is a chore. The device asks for a code and shows
//! it; someone signed in on a phone or computer enters it on the web
//! client's `/link` page; the device, which asks every few seconds, then
//! gets a token for that person's account. See `docs/connecting.md`.
//!
//! Codes live in memory only: one that's waiting when the server restarts
//! simply expires, and the device asks for a new one.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::auth::hash_token;
use crate::util::random_id;

/// How long a code can be entered.
pub const LIFETIME: Duration = Duration::from_secs(600);
/// How often devices should ask whether their code was entered.
pub const POLL_INTERVAL_SECS: u64 = 2;
/// Anyone can ask for a code, so there's a limit on how many wait at once.
const MAX_WAITING: usize = 100;
/// Letters and digits that can't be mistaken for each other on a TV (no 0,
/// O, 1 or I). 32 of them, so every random byte maps to one evenly.
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
pub const CODE_LENGTH: usize = 6;

#[derive(Default)]
pub struct SignInCodes {
    waiting: Mutex<Vec<Waiting>>,
}

struct Waiting {
    code: String,
    /// The device proves it asked for the code with this secret; only its
    /// hash is kept.
    secret_hash: String,
    device_name: String,
    expires: Instant,
    approved_by: Option<i64>,
}

/// A new code, and the secret the device asks about it with.
pub struct NewCode {
    pub code: String,
    pub secret: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Poll {
    Waiting,
    /// Entered by this user. Answered once: the code is gone afterwards.
    Approved {
        user_id: i64,
        device_name: String,
    },
    /// Expired, already used, or never existed.
    Expired,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Approval {
    /// The device that showed the code; it's signed in on its next poll.
    Approved {
        device_name: String,
    },
    NotFound,
    /// Someone else entered it first.
    TakenByOther,
}

impl SignInCodes {
    /// A new code for `device_name`, or None while too many wait already.
    pub fn create(&self, device_name: &str) -> Option<NewCode> {
        let now = Instant::now();
        let mut waiting = self.waiting.lock().unwrap();
        waiting.retain(|w| w.expires > now);
        if waiting.len() >= MAX_WAITING {
            return None;
        }
        let code = loop {
            let code = random_code();
            if !waiting.iter().any(|w| w.code == code) {
                break code;
            }
        };
        let secret = random_id(32);
        waiting.push(Waiting {
            code: code.clone(),
            secret_hash: hash_token(&secret),
            device_name: device_name.to_string(),
            expires: now + LIFETIME,
            approved_by: None,
        });
        Some(NewCode { code, secret })
    }

    /// Someone signed in as `user_id` entered `code`.
    pub fn approve(&self, code: &str, user_id: i64) -> Approval {
        let code = normalize(code);
        let now = Instant::now();
        let mut waiting = self.waiting.lock().unwrap();
        let Some(entry) = waiting
            .iter_mut()
            .find(|w| w.code == code && w.expires > now)
        else {
            return Approval::NotFound;
        };
        match entry.approved_by {
            Some(other) if other != user_id => Approval::TakenByOther,
            _ => {
                entry.approved_by = Some(user_id);
                Approval::Approved {
                    device_name: entry.device_name.clone(),
                }
            }
        }
    }

    /// The device asks whether its code has been entered.
    pub fn poll(&self, secret: &str) -> Poll {
        let hash = hash_token(secret);
        let now = Instant::now();
        let mut waiting = self.waiting.lock().unwrap();
        waiting.retain(|w| w.expires > now);
        let Some(index) = waiting.iter().position(|w| w.secret_hash == hash) else {
            return Poll::Expired;
        };
        match waiting[index].approved_by {
            None => Poll::Waiting,
            Some(user_id) => {
                let entry = waiting.swap_remove(index);
                Poll::Approved {
                    user_id,
                    device_name: entry.device_name,
                }
            }
        }
    }
}

/// A code as typed: any case, with spaces or dashes.
pub fn normalize(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn random_code() -> String {
    let mut bytes = [0u8; CODE_LENGTH];
    rand::fill(&mut bytes[..]);
    bytes
        .iter()
        .map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_short_and_unambiguous() {
        for _ in 0..200 {
            let code = random_code();
            assert_eq!(code.len(), CODE_LENGTH);
            assert!(code.bytes().all(|b| ALPHABET.contains(&b)), "{code}");
            assert!(!code.contains(['0', 'O', '1', 'I']), "{code}");
        }
    }

    #[test]
    fn a_code_signs_in_once_after_it_is_entered() {
        let codes = SignInCodes::default();
        let new = codes.create("LG TV").unwrap();
        assert_eq!(codes.poll(&new.secret), Poll::Waiting);
        // Typed the way people do.
        let typed = format!("{}-{}", &new.code[..3], new.code[3..].to_lowercase());
        assert_eq!(
            codes.approve(&typed, 7),
            Approval::Approved {
                device_name: "LG TV".into()
            }
        );
        // Entering it twice is fine; someone else can't take it over.
        assert!(matches!(
            codes.approve(&new.code, 7),
            Approval::Approved { .. }
        ));
        assert_eq!(codes.approve(&new.code, 8), Approval::TakenByOther);
        assert_eq!(
            codes.poll(&new.secret),
            Poll::Approved {
                user_id: 7,
                device_name: "LG TV".into()
            }
        );
        // Used up.
        assert_eq!(codes.poll(&new.secret), Poll::Expired);
        assert_eq!(codes.approve(&new.code, 7), Approval::NotFound);
    }

    #[test]
    fn only_the_secret_reveals_the_result() {
        let codes = SignInCodes::default();
        let new = codes.create("Samsung TV").unwrap();
        codes.approve(&new.code, 1);
        assert_eq!(codes.poll(&new.code), Poll::Expired);
        assert_eq!(codes.poll("not the secret"), Poll::Expired);
        assert!(matches!(codes.poll(&new.secret), Poll::Approved { .. }));
    }

    #[test]
    fn expired_codes_are_gone() {
        let codes = SignInCodes::default();
        let new = codes.create("TV").unwrap();
        codes.waiting.lock().unwrap()[0].expires = Instant::now() - Duration::from_secs(1);
        assert_eq!(codes.approve(&new.code, 1), Approval::NotFound);
        assert_eq!(codes.poll(&new.secret), Poll::Expired);
        assert!(codes.waiting.lock().unwrap().is_empty());
    }

    #[test]
    fn only_so_many_codes_wait_at_once() {
        let codes = SignInCodes::default();
        let all: Vec<NewCode> = (0..MAX_WAITING)
            .map(|_| codes.create("TV").unwrap())
            .collect();
        assert!(codes.create("TV").is_none());
        let mut unique: Vec<&str> = all.iter().map(|c| c.code.as_str()).collect();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), MAX_WAITING);
        // Signing one in frees its place.
        codes.approve(&all[0].code, 1);
        codes.poll(&all[0].secret);
        assert!(codes.create("TV").is_some());
    }
}
